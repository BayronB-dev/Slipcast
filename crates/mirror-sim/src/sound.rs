//! Lo que suena en el celular simulado: un tono que no para. Nadie lo oye, solo viaja.

use anyhow::Result;
use mirror_core::clock::mono_us;
use mirror_proto::ipc::AudioPacket;
use mirror_sound::packer::{Packer, FRAME};
use mirror_sound::{CHANNELS, RATE};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

const HZ: f32 = 440.0;
/// Tras una pausa no se manda de golpe todo lo que faltó.
const MOST: Duration = Duration::from_millis(100);

pub(crate) struct Tone {
    packer: Packer,
    /// Hasta cuándo ha sonado.
    until: Instant,
    phase: f32,
}

impl Tone {
    pub fn new() -> Result<Self> {
        Ok(Self { packer: Packer::new()?, until: Instant::now(), phase: 0.0 })
    }

    /// Lo que ha sonado desde la última vez, en tramas enteras.
    pub fn play(&mut self) -> Vec<AudioPacket> {
        let now = Instant::now();
        self.until = self.until.max(now.checked_sub(MOST).unwrap_or(now));
        let mut packets = Vec::new();
        while self.until + Duration::from_millis(10) <= now {
            self.until += Duration::from_millis(10);
            let mut frame = [0.0; FRAME];
            for sample in frame.as_chunks_mut::<CHANNELS>().0 {
                self.phase = (self.phase + HZ / RATE as f32).fract();
                sample.fill((TAU * self.phase).sin() * 0.25);
            }
            self.packer.push(&frame, mono_us(), &mut |packet| packets.push(packet));
        }
        packets
    }
}
