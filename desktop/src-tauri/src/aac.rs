//! El sonido de lo que se graba. Del celular llega en Opus, y un MP4 que abra cualquiera lo lleva en AAC: lo comprime
//! Windows, con Media Foundation.

use anyhow::{Context, Result};
use mirror_proto::ipc::AudioPacket;
use mirror_sound::{CHANNELS, RATE};
use parking_lot::Mutex;
use std::mem::ManuallyDrop;
use windows::core::{w, GUID};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoIncrementMTAUsage, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// 192 kb/s, lo más que da: del celular llega ya comprimido a 128, y otra vuelta no debe notarse.
const BYTES_PER_SECOND: u32 = 24_000;
/// Muestras por canal que toma cada vez.
const FRAME: usize = 1024;
/// Media Foundation cuenta el tiempo en décimas de microsegundo.
const SECOND: u64 = 10_000_000;
/// La trama más larga que admite Opus: 120 ms.
const MAX_OPUS: usize = RATE * 120 / 1000;
/// Tramas perdidas seguidas que se disimulan; más allá, Opus solo produce zumbido.
const MAX_CONCEALED: u32 = 5;
/// Dos tramas que se llevan menos que esto van seguidas.
const TOGETHER_US: u64 = 5_000;
/// Con el sonido así de corrido se acerca poco a poco a su sitio: 2 ms.
const SLACK: i64 = RATE as i64 / 500;
/// Y así de corrido, de golpe: 40 ms.
const JUMP: i64 = RATE as i64 / 25;

/// Carga Media Foundation, una vez por proceso. El programa arranca sin ella (ver `build.rs`): si faltara y se
/// llamase a algo suyo sin comprobarlo antes, Windows lo cerraría.
pub fn start_up() -> Result<()> {
    static STARTED: Mutex<bool> = Mutex::new(false);
    let mut started = STARTED.lock();
    if !*started {
        unsafe {
            LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .context("a este Windows le falta Media Foundation")?;
            // Así la puede usar cualquier hilo, aunque el que la estrenó ya haya terminado.
            CoIncrementMTAUsage()?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE).context("Media Foundation no arranca")?;
        }
        *started = true;
    }
    Ok(())
}

/// El codificador de AAC de Windows. No retrasa nada: lo que sale, descomprimido, empieza donde empezó lo que entró.
pub struct Encoder {
    transform: IMFTransform,
    config: Vec<u8>,
    /// Lo que aún no llena una trama, con los canales intercalados.
    pending: Vec<i16>,
    /// Tramas que ya se le dieron.
    given: u64,
}

impl Encoder {
    pub fn new() -> Result<Self> {
        start_up()?;
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)
                .context("Windows no trae su codificador de sonido")?;
            let input = stereo(&MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * CHANNELS as u32)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, (2 * CHANNELS * RATE) as u32)?;
            let output = stereo(&MFAudioFormat_AAC)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, BYTES_PER_SECOND)?;
            transform.SetInputType(0, &input, 0).context("no acepta el sonido")?;
            transform.SetOutputType(0, &output, 0).context("no da AAC")?;
            let about = transform.GetOutputCurrentType(0)?;
            let mut data = vec![0; about.GetBlobSize(&MF_MT_USER_DATA)? as usize];
            about.GetBlob(&MF_MT_USER_DATA, &mut data, None)?;
            // Delante van doce bytes que son solo de Windows.
            let config =
                data.get(12..).filter(|rest| rest.len() >= 2).context("no describe su AAC")?.to_vec();
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { transform, config, pending: Vec::new(), given: 0 })
        }
    }

    /// El `AudioSpecificConfig`: con lo que se abre un decodificador.
    pub fn config(&self) -> &[u8] {
        &self.config
    }

    /// Cada trozo de AAC que salga va a `sink`.
    fn push(&mut self, samples: &[f32], sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        // Un paquete dañado puede decodificarse como un estruendo.
        let level = |sample: f32| if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
        self.pending.extend(samples.iter().map(|sample| (level(*sample) * 32767.0).round() as i16));
        let whole = self.pending.len() / (FRAME * CHANNELS) * (FRAME * CHANNELS);
        let ready: Vec<i16> = self.pending.drain(..whole).collect();
        for frame in ready.as_chunks::<{ FRAME * CHANNELS }>().0 {
            self.give(frame)?;
            while let Some(data) = self.take()? {
                sink(&data);
            }
        }
        Ok(())
    }

    /// No hay más: completa la última trama con silencio y saca lo que quede dentro.
    fn finish(mut self, sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        let missing = self.pending.len().next_multiple_of(FRAME * CHANNELS) - self.pending.len();
        self.push(&vec![0.0; missing], sink)?;
        unsafe {
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        while let Some(data) = self.take()? {
            sink(&data);
        }
        Ok(())
    }

    fn give(&mut self, frame: &[i16]) -> Result<()> {
        let at = |frames: u64| (frames * FRAME as u64 * SECOND / RATE as u64) as i64;
        let size = size_of_val(frame);
        unsafe {
            let buffer = MFCreateMemoryBuffer(size as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(frame.as_ptr().cast::<u8>(), data, size);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at(self.given))?;
            // Sin duración, este codificador divide entre cero.
            sample.SetSampleDuration(at(self.given + 1) - at(self.given))?;
            self.given += 1;
            self.transform.ProcessInput(0, &sample, 0).context("no acepta más sonido")
        }
    }

    /// Lo que tenga listo, si hay algo.
    fn take(&mut self) -> Result<Option<Vec<u8>>> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.transform.GetOutputStreamInfo(0)?.cbSize.max(4096))?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let mut buffers =
                [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample)), ..Default::default() }];
            let mut status = 0;
            let done = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            drop(ManuallyDrop::take(&mut buffers[0].pSample));
            drop(ManuallyDrop::take(&mut buffers[0].pEvents));
            match done {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) => return Err(error).context("no se pudo comprimir el sonido"),
            }
            let (mut data, mut size) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut size))?;
            let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
            buffer.Unlock()?;
            Ok(Some(bytes))
        }
    }
}

/// Sonido de 16 bits, estéreo y a 48 kHz.
fn stereo(subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
        Ok(media)
    }
}

/// Descomprime lo que llega, en orden.
pub struct Unpacker {
    decoder: opus::Decoder,
    /// Número y hora, del reloj del celular, del paquete que toca.
    next: Option<(u32, u64)>,
    /// Muestras por canal del último.
    frame: usize,
    samples: Vec<f32>,
}

/// Lo que sonaba, con los canales intercalados.
pub struct Heard<'a> {
    pub samples: &'a [f32],
    /// Va justo detrás de lo anterior. Si no, hubo un silencio, que no se manda.
    pub follows: bool,
    /// Lo que va delante para tapar lo que se perdió, en microsegundos.
    pub early_us: u64,
}

impl Unpacker {
    pub fn new() -> opus::Result<Self> {
        let decoder = opus::Decoder::new(RATE as u32, opus::Channels::Stereo)?;
        Ok(Self { decoder, next: None, frame: RATE / 100, samples: Vec::new() })
    }

    /// `None` si no hay quien lo entienda.
    pub fn open(&mut self, packet: &AudioPacket) -> Option<Heard<'_>> {
        self.samples.clear();
        let frame_us = duration_us(self.frame);
        let lost = self.next.map_or(u32::MAX, |(seq, _)| packet.seq.wrapping_sub(seq));
        let expected = self.next.map_or(0, |(_, at)| at + lost.min(MAX_CONCEALED) as u64 * frame_us);
        let follows = lost <= MAX_CONCEALED && packet.capture_us.abs_diff(expected) < TOGETHER_US;
        for _ in 0..if follows { lost } else { 0 } {
            // Opus continúa el sonido anterior, cada vez más bajo.
            self.decode(&[], self.frame);
        }
        let concealed = self.samples.len() / CHANNELS;
        let frame = if packet.data.is_empty() { 0 } else { self.decode(&packet.data, MAX_OPUS) };
        if frame == 0 {
            return None;
        }
        self.frame = frame;
        self.next = Some((packet.seq.wrapping_add(1), packet.capture_us + duration_us(frame)));
        Some(Heard { samples: &self.samples, follows, early_us: duration_us(concealed) })
    }

    /// Añade lo descomprimido. Devuelve cuántas muestras por canal son.
    fn decode(&mut self, data: &[u8], most: usize) -> usize {
        let from = self.samples.len();
        self.samples.resize(from + most * CHANNELS, 0.0);
        let decoded = self.decoder.decode_float(data, &mut self.samples[from..], false).unwrap_or(0);
        self.samples.truncate(from + decoded * CHANNELS);
        decoded
    }
}

fn duration_us(frames: usize) -> u64 {
    (frames * 1_000_000 / RATE) as u64
}

/// El sonido de un archivo, seguido desde su primer instante: donde no sonaba nada, lleva silencio.
pub struct Track {
    encoder: Encoder,
    /// Muestras por canal que ya tiene.
    filled: u64,
}

impl Track {
    pub fn new(encoder: Encoder) -> Self {
        Self { encoder, filled: 0 }
    }

    pub fn config(&self) -> &[u8] {
        self.encoder.config()
    }

    /// `at_us` es cuándo sonó, desde el principio del archivo: negativo si empezó antes.
    pub fn put(&mut self, at_us: i64, heard: &Heard, sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        let at = (at_us - heard.early_us as i64) * RATE as i64 / 1_000_000;
        let ahead = at - self.filled as i64;
        let mut samples = heard.samples;
        if !heard.follows || ahead.abs() > JUMP {
            self.silence_to(at.max(0) as u64, sink)?;
            // Lo que ya se llenó con silencio, o es de antes de empezar.
            samples = &samples[((-ahead).max(0) as usize * CHANNELS).min(samples.len())..];
        } else if ahead.abs() > SLACK {
            // El reloj del celular y el de este PC no van igual. Una muestra de más o de menos en cada trama no se oye.
            let frames = (samples.len() / CHANNELS).saturating_add_signed(ahead.signum() as isize);
            return self.fill(&stretch(samples, frames), sink);
        }
        self.fill(samples, sink)
    }

    /// Silencio hasta ahí, si no llegaba.
    pub fn silence_us(&mut self, until_us: u64, sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        self.silence_to(until_us * RATE as u64 / 1_000_000, sink)
    }

    fn silence_to(&mut self, until: u64, sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        // A trozos: puede ser un rato largo.
        while self.filled < until {
            let frames = (until - self.filled).min(RATE as u64) as usize;
            self.fill(&vec![0.0; frames * CHANNELS], sink)?;
        }
        Ok(())
    }

    fn fill(&mut self, samples: &[f32], sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        self.filled += (samples.len() / CHANNELS) as u64;
        self.encoder.push(samples, sink)
    }

    /// Lo completa hasta `end_us` y lo cierra. Puede pasarse un poco.
    pub fn finish(mut self, end_us: u64, sink: &mut dyn FnMut(&[u8])) -> Result<()> {
        self.silence_us(end_us, sink)?;
        self.encoder.finish(sink)
    }
}

/// Lo mismo en `frames` muestras por canal.
fn stretch(samples: &[f32], frames: usize) -> Vec<f32> {
    let last = (samples.len() / CHANNELS).saturating_sub(1);
    let step = last as f32 / frames.saturating_sub(1).max(1) as f32;
    let mut out = Vec::with_capacity(frames * CHANNELS);
    for i in 0..frames {
        let at = i as f32 * step;
        let from = (at as usize).min(last);
        let part = at - from as f32;
        for channel in 0..CHANNELS {
            let get =
                |frame: usize| samples.get(frame.min(last) * CHANNELS + channel).copied().unwrap_or(0.0);
            out.push(get(from) * (1.0 - part) + get(from + 1) * part);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_sound::packer::Packer;
    use std::f32::consts::TAU;

    /// 440 Hz, en los dos canales.
    fn tone(frames: std::ops::Range<usize>) -> Vec<f32> {
        frames.flat_map(|i| [(TAU * 440.0 * i as f32 / RATE as f32).sin() * 0.5; CHANNELS]).collect()
    }

    fn packets(samples: &[f32], start_us: u64) -> Vec<AudioPacket> {
        let mut packets = Vec::new();
        let end_us = start_us + duration_us(samples.len() / CHANNELS);
        Packer::new().unwrap().push(samples, end_us, &mut |packet| packets.push(packet));
        packets
    }

    /// Cuánto se parecen, en decibelios.
    fn snr_db(original: &[f32], other: &[f32]) -> f32 {
        let power = |values: &mut dyn Iterator<Item = f32>| values.map(|v| v * v).sum::<f32>();
        let error = power(&mut original.iter().zip(other).map(|(a, b)| a - b));
        10.0 * (power(&mut original.iter().copied()) / error).log10()
    }

    fn left(samples: &[f32]) -> Vec<f32> {
        samples.iter().step_by(CHANNELS).copied().collect()
    }

    #[test]
    fn se_describe_como_aac_corriente() {
        // AAC-LC, 48 kHz y dos canales. Lo que sigue, si lo hay, se puede no entender.
        assert_eq!(Encoder::new().unwrap().config()[..2], [0x11, 0x90]);
    }

    #[test]
    fn el_sonido_vuelve_igual_y_en_su_sitio() {
        let original = tone(0..RATE);
        let mut track = Track::new(Encoder::new().unwrap());
        let mut aac = Vec::new();
        let mut sink = |data: &[u8]| aac.push(data.to_vec());
        let config = track.config().to_vec();
        track.put(0, &Heard { samples: &original, follows: false, early_us: 0 }, &mut sink).unwrap();
        track.finish(1_000_000, &mut sink).unwrap();
        let decoded = crate::recorder::tests::listen(config, &aac, 1_000_000);
        assert!(decoded.len().abs_diff(RATE) <= FRAME, "{} muestras", decoded.len());
        // El codificador entra poco a poco: los primeros 10 ms no se oyen.
        let (from, to) = (FRAME, RATE - FRAME);
        let snr = snr_db(&left(&original)[from..to], &decoded[from..to]);
        assert!(snr > 25.0, "{snr} dB");
    }

    #[test]
    fn lo_que_se_pierde_por_el_camino_no_descoloca_lo_demas() {
        let original = tone(0..RATE);
        let sent = packets(&original, 700_000_000);
        let mut unpacker = Unpacker::new().unwrap();
        let mut heard = Vec::new();
        for packet in sent.iter().filter(|packet| packet.seq % 20 != 10) {
            let one = unpacker.open(packet).unwrap();
            assert_eq!(one.follows, packet.seq > 0);
            assert_eq!(one.early_us, if packet.seq % 20 == 11 { 10_000 } else { 0 });
            heard.extend_from_slice(one.samples);
        }
        assert_eq!(heard.len(), original.len());
        // Opus retrasa 2,5 ms.
        let snr = snr_db(&left(&original)[2400..RATE - 120], &left(&heard)[2520..]);
        assert!(snr > 9.0, "{snr} dB");
    }

    #[test]
    fn un_silencio_no_es_una_perdida() {
        let (first, mut second) = (packets(&tone(0..960), 0), packets(&tone(0..960), 5_000_000));
        second.iter_mut().for_each(|packet| packet.seq += first.len() as u32);
        let mut unpacker = Unpacker::new().unwrap();
        let follows: Vec<_> =
            first.iter().chain(&second).map(|p| unpacker.open(p).unwrap().follows).collect();
        assert_eq!(follows, [false, true, false, true]);
        // Un hueco largo tampoco se inventa, y lo que no se entiende no cuenta.
        let far = AudioPacket { seq: 40, ..second[1].clone() };
        assert!(!unpacker.open(&far).unwrap().follows);
        for data in [vec![], vec![0xFF; 3]] {
            assert!(unpacker.open(&AudioPacket { data, ..far.clone() }).is_none());
        }
    }

    #[test]
    fn cada_cosa_cae_en_su_momento() {
        let mut track = Track::new(Encoder::new().unwrap());
        let sound = [0.1; 480 * CHANNELS];
        let mut put = |at_us, follows, expected| {
            track.put(at_us, &Heard { samples: &sound, follows, early_us: 0 }, &mut |_| {}).unwrap();
            assert_eq!(track.filled, expected, "a los {at_us}");
        };
        // Empezó antes que el video: solo cuenta lo de después.
        put(-4_000, false, 288);
        put(6_000, true, 768);
        // Tras un silencio.
        put(100_000, false, 5_280);
        // Llega tarde, y ese rato ya se llenó en parte.
        put(105_000, false, 5_520);
        // Cinco milisegundos de más, de corrido: se acerca de muestra en muestra.
        put(120_000, true, 6_001);
        put(120_000, true, 6_480);
        put(200_000, true, 10_080);
    }

    #[test]
    fn estirar_una_trama_no_se_nota() {
        let original = tone(0..480);
        for frames in [479, 481] {
            let stretched = stretch(&original, frames);
            assert_eq!(stretched.len(), frames * CHANNELS);
            assert_eq!(stretched[..2], original[..2]);
            assert!((stretched[frames * 2 - 1] - original[original.len() - 1]).abs() < 1e-3);
        }
        assert!(stretch(&[], 1).iter().all(|sample| *sample == 0.0));
    }
}
