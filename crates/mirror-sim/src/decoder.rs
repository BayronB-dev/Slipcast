//! Decodifica en su propio hilo lo que llega, para comprobar que la imagen está íntegra
//! sin estorbar a las mediciones.

use crossbeam_channel::{unbounded, Receiver, Sender};
use mirror_core::Endpoint;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::{Codec, StreamKind};
use mirror_proto::DeviceId;
use openh264::formats::YUVSource;
use std::borrow::Cow;
use std::fs::File;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Lo decodificado hasta ahora.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Progress {
    pub pictures: u32,
    pub errors: u32,
    pub size: (usize, usize),
    pub first_at: Option<Instant>,
    /// Suma de lo que tardó cada una.
    pub busy: Duration,
    pub last_frame: u32,
}

pub(crate) struct DecoderThread {
    frames: Option<Sender<VideoPacket>>,
    progress: Arc<Mutex<Progress>>,
    thread: Option<JoinHandle<()>>,
}

impl DecoderThread {
    /// `save` recibe el video tal como llega, listo para cualquier reproductor.
    pub fn spawn(endpoint: Endpoint, pc: DeviceId, save: Option<File>) -> Self {
        let (frames, inbox) = unbounded();
        let progress = Arc::new(Mutex::new(Progress::default()));
        let shared = progress.clone();
        let thread = std::thread::spawn(move || run(&inbox, &shared, &endpoint, pc, save));
        Self { frames: Some(frames), progress, thread: Some(thread) }
    }

    pub fn push(&self, packet: VideoPacket) {
        if let Some(frames) = &self.frames {
            // Solo falla si el hilo murió, y eso se ve al terminar.
            let _ = frames.send(packet);
        }
    }

    pub fn progress(&self) -> Progress {
        *self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Espera a que termine con todo lo recibido.
    pub fn finish(mut self) -> Progress {
        self.frames = None;
        if self.thread.take().is_some_and(|thread| thread.join().is_err()) {
            log::error!("el decodificador falló");
        }
        self.progress()
    }
}

fn run(
    inbox: &Receiver<VideoPacket>,
    progress: &Mutex<Progress>,
    endpoint: &Endpoint,
    pc: DeviceId,
    mut save: Option<File>,
) {
    let mut decoder = openh264::decoder::Decoder::new().ok();
    if decoder.is_none() {
        log::error!("no se pudo crear el decodificador");
    }
    // Tras un error nada sirve hasta la próxima clave.
    let mut lost = true;
    for packet in inbox {
        if let Some(file) = &mut save {
            if let Err(e) = file.write_all(&packet.data) {
                log::error!("no se pudo guardar el video: {e}");
                save = None;
            }
        }
        if packet.codec != Codec::H264 || (lost && !packet.keyframe) {
            continue;
        }
        let Some(decoder) = &mut decoder else { continue };
        let started = Instant::now();
        let picture =
            decoder.decode(&allow_gaps(&packet.data)).map(|picture| picture.map(|p| p.dimensions()));
        let mut progress = progress.lock().unwrap_or_else(|e| e.into_inner());
        progress.busy += started.elapsed();
        lost = false;
        match picture {
            Ok(Some(size)) => {
                progress.pictures += 1;
                progress.size = size;
                progress.last_frame = packet.frame_id;
                progress.first_at.get_or_insert_with(Instant::now);
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("el cuadro {} no se puede decodificar: {e}", packet.frame_id);
                progress.errors += 1;
                lost = true;
                let stream = StreamKind::PcScreen;
                endpoint.send(mirror_core::Command::RequestKeyframe { peer: pc, stream });
            }
        }
    }
}

/// Activa `gaps_in_frame_num_value_allowed_flag`: sin él, openh264 rechaza los cuadros de
/// recuperación, que siguen a una pérdida sin depender de ella. A los decodificadores de
/// los celulares no les hace falta.
fn allow_gaps(data: &[u8]) -> Cow<'_, [u8]> {
    let start = data.windows(4).position(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7);
    let bit = start.and_then(|start| gaps_bit(&data[start + 4..]).map(|bit| (start + 4) * 8 + bit));
    let Some(bit) = bit else { return Cow::Borrowed(data) };
    let mut data = data.to_vec();
    data[bit / 8] |= 0x80 >> (bit % 8);
    Cow::Owned(data)
}

/// Posición de ese bit en un SPS sin su primer byte, o `None` si no es uno corriente.
fn gaps_bit(sps: &[u8]) -> Option<usize> {
    let mut bits = Bits { bytes: sps, at: 0 };
    let profile = bits.take(8)?;
    bits.take(16)?;
    bits.golomb()?;
    if matches!(profile, 100 | 110 | 122 | 244) {
        // Formato de color, 8 bits en luma y en croma, y sin matrices de escala.
        if [bits.golomb()?, bits.golomb()?, bits.golomb()?, bits.take(2)?] != [1, 0, 0, 0] {
            return None;
        }
    }
    bits.golomb()?;
    match bits.golomb()? {
        0 => _ = bits.golomb()?,
        2 => {}
        _ => return None,
    }
    bits.golomb()?;
    // Con bytes de relleno por medio, la cuenta de bits no valdría.
    let plain = !sps.get(..=bits.at / 8)?.windows(3).any(|w| w == [0, 0, 3]);
    plain.then_some(bits.at)
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<u32> {
        (0..count).try_fold(0, |value, _| {
            let bit = self.bytes.get(self.at / 8)? >> (7 - self.at % 8) & 1;
            self.at += 1;
            Some(value << 1 | bit as u32)
        })
    }

    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.take(1)? == 0 {
            zeros += 1;
        }
        (zeros < 31).then_some(())?;
        Some((1 << zeros) - 1 + self.take(zeros)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;

    /// Ocho cuadros de un degradado que se mueve; solo el primero es clave.
    fn stream() -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new().unwrap();
        let picture = |shift: usize| {
            let luma = (0..64 * 64).map(|i| ((i % 64) * 3 + shift * 8) as u8);
            YUVBuffer::from_vec(luma.chain(std::iter::repeat_n(128, 64 * 32)).collect(), 64, 64)
        };
        (0..8).map(|i| encoder.encode(&picture(i)).unwrap().to_vec()).collect()
    }

    #[test]
    fn autorizar_saltos_no_estropea_el_video() {
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        for (i, data) in stream().iter().enumerate() {
            let changed = allow_gaps(data);
            assert_eq!(changed.len(), data.len());
            assert_eq!(changed[..] != data[..], i == 0, "solo cambia el que trae el SPS");
            let size = decoder.decode(&changed).unwrap().map(|p| p.dimensions());
            assert_eq!(size, Some((64, 64)));
        }
    }

    #[test]
    fn la_basura_se_deja_como_esta() {
        for len in 0..60 {
            let junk: Vec<u8> = [0, 0, 1, 7].into_iter().chain((0..len).map(|i| (i * 91) as u8)).collect();
            allow_gaps(&junk);
            assert!(gaps_bit(&vec![0; len as usize]).is_none());
        }
        assert!(matches!(allow_gaps(b"nada"), Cow::Borrowed(_)));
    }
}
