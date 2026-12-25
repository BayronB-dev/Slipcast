//! La pantalla del celular simulado: una imagen que se mueve, codificada en H.264.

use anyhow::Result;
use mirror_core::clock::mono_us;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::{Codec, PhoneState, StreamInfo, StreamKind, ViewRequest};
use openh264::encoder::{Encoder, EncoderConfig, FrameRate, FrameType, RateControlMode};
use openh264::formats::YUVBuffer;
use openh264::OpenH264API;
use std::time::Duration;

/// La mitad de la pantalla del moto g60 en cada eje.
const WIDTH: usize = 540;
const HEIGHT: usize = 1_230;
const MAX_FPS: u8 = 60;

/// Un celular desbloqueado y con todos los permisos.
pub(crate) const STATE: PhoneState = PhoneState {
    screen_on: true,
    locked: false,
    can_control: true,
    can_capture: true,
    can_type: true,
    battery: 80,
    charging: false,
};

pub(crate) struct Screen {
    encoder: Encoder,
    pub info: StreamInfo,
    frame: u32,
}

impl Screen {
    pub fn new(view: &ViewRequest) -> Result<Self> {
        let fps = view.max_fps.clamp(1, MAX_FPS);
        // Calidad fija: con una tasa por cumplir se saltaría cuadros.
        let config = EncoderConfig::new()
            .rate_control_mode(RateControlMode::Off)
            .max_frame_rate(FrameRate::from_hz(fps.into()))
            .skip_frames(false);
        let (width, height) = (WIDTH as u16, HEIGHT as u16);
        let info = StreamInfo {
            stream: StreamKind::PhoneScreen,
            codec: Codec::H264,
            width,
            height,
            fps,
            source_width: 2 * width,
            source_height: 2 * height,
            monitor: 0,
        };
        Ok(Self { encoder: Encoder::with_api_config(OpenH264API::from_source(), config)?, info, frame: 0 })
    }

    pub fn interval(&self) -> Duration {
        Duration::from_secs(1) / u32::from(self.info.fps)
    }

    /// El próximo cuadro será independiente de los anteriores.
    pub fn restart(&mut self) {
        self.encoder.force_intra_frame();
    }

    pub fn capture(&mut self) -> Result<VideoPacket> {
        let capture_us = mono_us();
        self.frame += 1;
        let shift = self.frame as usize * 3;
        let luma = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (((x + shift) ^ y) / 2) as u8));
        let yuv = luma.chain(std::iter::repeat_n(128, WIDTH * HEIGHT / 2)).collect();
        let encoded = self.encoder.encode(&YUVBuffer::from_vec(yuv, WIDTH, HEIGHT))?;
        let keyframe = matches!(encoded.frame_type(), FrameType::IDR);
        let data = encoded.to_vec();
        Ok(VideoPacket {
            frame_id: self.frame,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us,
            encoded_us: mono_us(),
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::formats::YUVSource;

    #[test]
    fn la_pantalla_se_puede_decodificar_y_da_claves_si_se_le_piden() {
        let mut screen = Screen::new(&ViewRequest::new(StreamKind::PhoneScreen)).unwrap();
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        for i in 0..12 {
            if i == 8 {
                screen.restart();
            }
            let packet = screen.capture().unwrap();
            assert_eq!(packet.keyframe, i == 0 || i == 8, "cuadro {i}");
            assert!(packet.data.len() < 100_000, "un cuadro de {} bytes", packet.data.len());
            let size = decoder.decode(&packet.data).unwrap().map(|picture| picture.dimensions());
            assert_eq!(size, Some((WIDTH, HEIGHT)));
        }
    }
}
