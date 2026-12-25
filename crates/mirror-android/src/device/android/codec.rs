//! MediaCodec en modo asíncrono, siempre a través de una superficie: ningún cuadro pasa
//! por la memoria de la app.
//!
//! Cada códec se usa una sola vez: para cambiar algo se cierra y se abre otro. Volver a
//! configurar uno parado, o vaciarlo, da problemas distintos en cada fabricante, y además
//! sus avisos atrasados se confundirían con los nuevos.

use crate::decoder::{CodecEvent, Decoder, Opener, Plan};
use crate::encoder::{Encoder, EncoderEvent, Output};
use crate::format::StreamFormat;
use crate::settings::{self, Settings, Value};
use anyhow::Context;
use crossbeam_channel::Sender;
use mirror_proto::session::Codec;
use ndk::media::media_codec::{AsyncNotifyCallback, BufferInfo, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;

const KEY_FRAME: u32 = 1;
const CODEC_CONFIG: u32 = 2;
const END_OF_STREAM: u32 = 4;

pub struct SurfaceOpener {
    events: Sender<(u64, CodecEvent)>,
}

impl SurfaceOpener {
    pub fn new(events: Sender<(u64, CodecEvent)>) -> Self {
        Self { events }
    }
}

impl Opener for SurfaceOpener {
    type Surface = NativeWindow;
    type Decoder = SurfaceDecoder;

    fn open(
        &mut self,
        plan: &Plan,
        format: &StreamFormat,
        surface: &NativeWindow,
        number: u64,
    ) -> anyhow::Result<SurfaceDecoder> {
        let codec = match &plan.decoder {
            Some(name) => MediaCodec::from_codec_name(name),
            None => MediaCodec::from_decoder_type(settings::mime(format.codec)),
        };
        let mut codec = codec.context("no existe")?;
        let name = codec.name().unwrap_or_default();
        let (input, output, error) = (self.events.clone(), self.events.clone(), self.events.clone());
        let tell = move |events: &Sender<_>, event| drop(events.send((number, event)));
        codec.set_async_notify_callback(Some(AsyncNotifyCallback {
            on_input_available: Some(Box::new(move |index| tell(&input, CodecEvent::Input(index)))),
            on_output_available: Some(Box::new(move |index, info| {
                let pts_us = u64::try_from(info.presentation_time_us()).unwrap_or(0);
                tell(&output, CodecEvent::Output { index, pts_us });
            })),
            on_format_changed: Some(Box::new(|format| {
                log::info!("el decodificador entrega {}", brief(format))
            })),
            on_error: Some(Box::new(move |status, _, detail| {
                let text = format!("{status} {}", detail.to_string_lossy());
                tell(&error, CodecEvent::Failed(text));
            })),
        }))?;
        let settings = to_format(&settings::decoder(plan, format, &name));
        codec.configure(&settings, Some(surface), MediaCodecDirection::Decoder).context("configurar")?;
        codec.start().context("arrancar")?;
        log::info!("decodifica {name}");
        Ok(SurfaceDecoder(codec))
    }
}

pub struct SurfaceDecoder(MediaCodec);

impl Decoder for SurfaceDecoder {
    fn queue(&mut self, input: usize, data: &[u8], pts_us: u64) -> anyhow::Result<()> {
        let buffer = self.0.input_buffer(input).context("búfer de entrada no disponible")?;
        anyhow::ensure!(data.len() <= buffer.len(), "un cuadro de {} bytes no cabe", data.len());
        // SAFETY: `buffer` tiene al menos `data.len()` bytes propios del códec.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buffer.as_mut_ptr().cast(), data.len()) };
        Ok(self.0.queue_input_buffer_by_index(input, 0, data.len(), pts_us, 0)?)
    }

    fn release(&mut self, output: usize, show: bool) -> anyhow::Result<()> {
        Ok(self.0.release_output_buffer_by_index(output, show)?)
    }
}

pub struct ScreenEncoder(MediaCodec);

impl ScreenEncoder {
    pub fn open(
        codec: Codec,
        settings: &Settings,
        events: Sender<EncoderEvent>,
    ) -> anyhow::Result<(Self, NativeWindow)> {
        let mut codec = MediaCodec::from_encoder_type(settings::mime(codec)).context("no existe")?;
        let errors = events.clone();
        codec.set_async_notify_callback(Some(AsyncNotifyCallback {
            on_input_available: None,
            on_output_available: Some(Box::new(move |index, info| {
                if let Some(output) = describe(index, info) {
                    let _ = events.send(EncoderEvent::Output(output));
                }
            })),
            on_format_changed: Some(Box::new(|format| {
                log::info!("el codificador entrega {}", brief(format))
            })),
            on_error: Some(Box::new(move |status, _, detail| {
                let text = format!("{status} {}", detail.to_string_lossy());
                let _ = errors.send(EncoderEvent::Failed(text));
            })),
        }))?;
        codec.configure(&to_format(settings), None, MediaCodecDirection::Encoder).context("configurar")?;
        let window = codec.create_input_surface().context("crear la superficie")?;
        codec.start().context("arrancar")?;
        log::info!("codifica {}", codec.name().unwrap_or_default());
        Ok((Self(codec), window))
    }

    fn set(&self, key: &str, value: i32) -> anyhow::Result<()> {
        let mut change = MediaFormat::new();
        change.set_i32(key, value);
        Ok(self.0.set_parameters(change)?)
    }
}

fn describe(index: usize, info: &BufferInfo) -> Option<Output> {
    let flags = info.flags();
    let (offset, size) = (usize::try_from(info.offset()).ok()?, usize::try_from(info.size()).ok()?);
    Some(Output {
        index,
        offset,
        // El aviso de final viene en un búfer vacío; así se devuelve sin enviar nada.
        size: if flags & END_OF_STREAM != 0 { 0 } else { size },
        pts_us: info.presentation_time_us(),
        keyframe: flags & KEY_FRAME != 0,
        headers: flags & CODEC_CONFIG != 0,
    })
}

impl Encoder for ScreenEncoder {
    fn take(&mut self, output: &Output, out: &mut Vec<u8>) -> anyhow::Result<()> {
        let buffer = self.0.output_buffer(output.index).context("búfer de salida no disponible")?;
        let data = buffer.get(output.offset..).and_then(|rest| rest.get(..output.size));
        out.extend_from_slice(data.context("búfer de salida incoherente")?);
        Ok(self.0.release_output_buffer_by_index(output.index, false)?)
    }

    fn request_key(&mut self) -> anyhow::Result<()> {
        self.set("request-sync", 0)
    }

    fn set_bitrate(&mut self, bps: u32) -> anyhow::Result<()> {
        self.set("video-bitrate", bps.min(i32::MAX as u32) as i32)
    }
}

/// Lo que ayuda a entender un problema de imagen o de color.
fn brief(format: &MediaFormat) -> String {
    let keys =
        ["width", "height", "stride", "color-format", "color-standard", "color-range", "profile", "level"];
    let known = keys.iter().filter_map(|key| Some(format!("{key}={}", format.i32(key)?)));
    known.collect::<Vec<_>>().join(" ")
}

fn to_format(settings: &Settings) -> MediaFormat {
    let mut format = MediaFormat::new();
    for (key, value) in settings {
        match value {
            Value::Int(value) => format.set_i32(key, *value),
            Value::Long(value) => format.set_i64(key, *value),
            Value::Text(value) => format.set_str(key, value),
            Value::Bytes(value) => format.set_buffer(key, value),
        }
    }
    format
}
