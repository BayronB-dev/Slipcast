//! Comprimir lo que suena con Opus, en tramas de 10 ms.
//!
//! Mientras no suena nada no se envía nada. `AudioPacket::seq` solo avanza con
//! lo enviado: un salto es siempre una pérdida, nunca un silencio.

use crate::{CHANNELS, RATE as SAMPLE_RATE};
use mirror_proto::ipc::AudioPacket;

const BITRATE: i32 = 128_000;
/// Valores por trama: 10 ms de los dos canales intercalados.
pub const FRAME: usize = SAMPLE_RATE / 100 * CHANNELS;
/// El último bit de un sonido de 16 bits: por debajo no se oye nada.
const INAUDIBLE: f32 = 1.0 / 32768.0;
/// Tramas en silencio que aún se envían antes de callar: 200 ms.
const QUIET_FRAMES: u32 = 20;

fn duration_us(values: usize) -> u64 {
    (values / CHANNELS * 1_000_000 / SAMPLE_RATE) as u64
}

/// Agrupa las muestras en tramas de 10 ms y las codifica, salvo el silencio.
pub struct Packer {
    encoder: opus::Encoder,
    /// Muestras que aún no llenan una trama.
    pending: Vec<f32>,
    /// Momento en que terminan las pendientes. Es el de la entrega: Windows fecha
    /// cada muestra cuando va a sonar, y eso queda unos 20 ms en el futuro.
    end_us: u64,
    /// Tramas seguidas en silencio; al llegar a [`QUIET_FRAMES`] se deja de enviar.
    quiet: u32,
    seq: u32,
}

impl Packer {
    pub fn new() -> opus::Result<Self> {
        let (stereo, low_delay) = (opus::Channels::Stereo, opus::Application::LowDelay);
        let mut encoder = opus::Encoder::new(SAMPLE_RATE as u32, stereo, low_delay)?;
        encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
        encoder.set_vbr(false)?;
        // Predice menos de una trama a otra: con un 5 % de pérdida el error baja
        // unos 4 dB, y sin pérdidas no se nota.
        encoder.set_packet_loss_perc(5)?;
        Ok(Self { encoder, pending: Vec::new(), end_us: 0, quiet: QUIET_FRAMES, seq: 0 })
    }

    pub fn is_sending(&self) -> bool {
        self.quiet < QUIET_FRAMES
    }

    /// `end_us`: cuándo terminan de sonar `samples`.
    pub fn push(&mut self, samples: &[f32], end_us: u64, sink: &mut impl FnMut(AudioPacket)) {
        self.pending.extend_from_slice(samples);
        self.end_us = end_us;
        let whole = self.pending.len() / FRAME * FRAME;
        for start in (0..whole).step_by(FRAME) {
            self.send_frame(start, sink);
        }
        self.pending.drain(..whole);
    }

    /// No llega más sonido: completa la última trama con silencio y añade otra,
    /// porque el codificador retiene los últimos 2,5 ms.
    pub fn finish(&mut self, sink: &mut impl FnMut(AudioPacket)) {
        if self.is_sending() {
            let missing = self.pending.len().next_multiple_of(FRAME) - self.pending.len();
            let silence = &[0.0; FRAME * 2][..missing + FRAME];
            self.push(silence, self.end_us + duration_us(silence.len()), sink);
        }
        self.discard();
    }

    /// Lo que venga después no será continuación de lo anterior.
    pub fn discard(&mut self) {
        self.pending.clear();
        self.quiet = QUIET_FRAMES;
    }

    fn send_frame(&mut self, start: usize, sink: &mut impl FnMut(AudioPacket)) {
        let frame = &self.pending[start..start + FRAME];
        if frame.iter().any(|sample| sample.abs() > INAUDIBLE) {
            self.quiet = 0;
        } else if self.is_sending() {
            self.quiet += 1;
        } else {
            return;
        }
        let capture_us = self.end_us.saturating_sub(duration_us(self.pending.len() - start));
        match self.encoder.encode_vec_float(frame, 512) {
            Ok(data) => {
                sink(AudioPacket { seq: self.seq, capture_us, data });
                self.seq = self.seq.wrapping_add(1);
            }
            Err(error) => log::warn!("no se pudo codificar el sonido: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// Un tono distinto en cada canal, intercalados.
    fn tone(samples: std::ops::Range<usize>) -> Vec<f32> {
        let wave = |i: usize, hz: f32, volume: f32| (TAU * hz * i as f32 / SAMPLE_RATE as f32).sin() * volume;
        samples.flat_map(|i| [wave(i, 440.0, 0.5), wave(i, 1000.0, 0.25)]).collect()
    }

    /// Los paquetes que `lost` señala no llegan y el decodificador los disimula.
    fn decode(packets: &[AudioPacket], lost: impl Fn(usize) -> bool) -> Vec<f32> {
        let mut decoder = opus::Decoder::new(SAMPLE_RATE as u32, opus::Channels::Stereo).unwrap();
        let mut sound = Vec::new();
        for (i, packet) in packets.iter().enumerate() {
            let mut frame = [0.0; FRAME];
            let data: &[u8] = if lost(i) { &[] } else { &packet.data };
            assert_eq!(decoder.decode_float(data, &mut frame, false).unwrap(), FRAME / CHANNELS);
            sound.extend(frame);
        }
        sound
    }

    /// Relación entre la señal y el error, en decibelios.
    fn snr_db(original: &[f32], decoded: &[f32]) -> f32 {
        let power = |values: &mut dyn Iterator<Item = f32>| values.map(|v| v * v).sum::<f32>();
        let error = power(&mut original.iter().zip(decoded).map(|(a, b)| a - b));
        10.0 * (power(&mut original.iter().copied()) / error).log10()
    }

    #[test]
    fn tono_sintetico_sobrevive_a_opus() {
        let original = tone(0..SAMPLE_RATE);
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        // Windows entrega trozos de cualquier tamaño.
        let (mut start, mut sizes) = (0, [441, 480, 37, 1024].iter().cycle());
        while start < SAMPLE_RATE {
            let end = (start + sizes.next().unwrap()).min(SAMPLE_RATE);
            let end_us = 5_000_000 + (end * 1_000_000 / SAMPLE_RATE) as u64;
            packer.push(&original[start * CHANNELS..end * CHANNELS], end_us, &mut |packet| {
                packets.push(packet)
            });
            start = end;
        }

        assert_eq!(packets.len(), 100);
        for (i, packet) in packets.iter().enumerate() {
            assert_eq!(packet.seq, i as u32);
            assert_eq!(packet.data.len(), 160, "10 ms a 128 kbps constantes");
            let expected = 5_000_000 + i as u64 * 10_000;
            assert!(packet.capture_us.abs_diff(expected) <= 1, "{} en vez de {expected}", packet.capture_us);
        }
        // Opus retrasa 2,5 ms; los primeros 50 ms aún se está adaptando.
        let (delay, warmup) = (120 * CHANNELS, 2400 * CHANNELS);
        let decoded = decode(&packets, |_| false);
        let snr = snr_db(&original[warmup..original.len() - delay], &decoded[warmup + delay..]);
        assert!(snr > 25.0, "{snr} dB");
    }

    /// Opus predice cada trama a partir de la anterior: si una se pierde, el
    /// error debe apagarse enseguida.
    #[test]
    fn una_perdida_no_arrastra_su_error() {
        // Cuatro golpes de tono y ruido por segundo: la energía cambia en cada trama.
        let mut seed = 1u32;
        let mut original = tone(0..SAMPLE_RATE * 4);
        for (i, sample) in original.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 16) as f32 / 65536.0 - 0.5;
            let beat = 1.0 - (i % (SAMPLE_RATE / 2)) as f32 / (SAMPLE_RATE / 2) as f32;
            *sample = (*sample * 0.5 + noise * 0.1) * beat * beat;
        }
        let mut packets = Vec::new();
        Packer::new().unwrap().push(&original, 0, &mut |packet| packets.push(packet));

        let decoded = decode(&packets, |i| i % 20 == 10);
        let delay = 120 * CHANNELS;
        let snr = snr_db(&original[..original.len() - delay], &decoded[delay..]);
        assert!(snr > 9.0, "{snr} dB");
    }

    #[test]
    fn silencio_no_genera_paquetes() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        let mut push = |samples: &[f32], start_ms: u64| {
            let before = packets.len();
            let end_us = start_ms * 1000 + duration_us(samples.len());
            packer.push(samples, end_us, &mut |packet| packets.push(packet));
            packets.len() - before
        };
        let silence = vec![0.0; FRAME * 100];
        let sound = tone(0..SAMPLE_RATE / 10);

        assert_eq!(push(&silence, 0), 0, "no ha sonado nada");
        assert_eq!(push(&sound, 1000), 10);
        assert_eq!(push(&silence, 1100), 20, "se calla a los 200 ms");
        assert_eq!(push(&silence, 2100), 0);
        // El ruido de cuantificación de 16 bits no se oye.
        let dither: Vec<_> = (0..FRAME * 50).map(|i| [-1.0, 0.0, 1.0][i * 7 % 3] / 32768.0).collect();
        assert_eq!(push(&dither, 3100), 0);
        assert_eq!(push(&sound, 3600), 10, "vuelve en cuanto suena algo");

        // Un salto en `seq` significa pérdida; el silencio no lo produce.
        assert!(packets.iter().enumerate().all(|(i, packet)| packet.seq == i as u32));
        assert_eq!(packets.last().unwrap().capture_us, 3_690_000);
    }

    #[test]
    fn el_final_del_sonido_no_se_pierde() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        // 105 ms: la última trama queda a medias.
        let original = tone(0..5040);
        packer.push(&original, 0, &mut |packet| packets.push(packet));
        assert_eq!(packets.len(), 10);
        packer.finish(&mut |packet| packets.push(packet));

        let decoded = decode(&packets, |_| false);
        let (delay, last_5_ms) = (120 * CHANNELS, 4800 * CHANNELS..5040 * CHANNELS);
        let heard = &decoded[last_5_ms.start + delay..last_5_ms.end + delay];
        let snr = snr_db(&original[last_5_ms], heard);
        assert!(snr > 10.0, "{snr} dB");
        let end = decoded.iter().rev().take(FRAME / 4).fold(0.0f32, |peak, v| peak.max(v.abs()));
        assert!(end < 0.01, "debe acabar en silencio y no con un chasquido: {end}");

        let sent = packets.len();
        packer.finish(&mut |packet| packets.push(packet));
        assert_eq!(packets.len(), sent, "terminar dos veces no envía nada más");
    }

    #[test]
    fn lo_pendiente_no_se_mezcla_con_otra_captura() {
        let mut packer = Packer::new().unwrap();
        let mut packets = Vec::new();
        packer.push(&tone(0..720), 15_000, &mut |packet| packets.push(packet));
        packer.discard();
        packer.push(&tone(0..480), 910_000, &mut |packet| packets.push(packet));
        assert_eq!(packets.iter().map(|packet| packet.capture_us).collect::<Vec<_>>(), [0, 900_000]);
    }
}
