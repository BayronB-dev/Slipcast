//! Lo que cambia entre el celular y el PC donde se prueba. En el PC no hay pantalla,
//! altavoz ni códecs: el puente se puede cargar en una JVM y ejercitar todo lo demás.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(not(target_os = "android"))]
pub use pc::*;

#[cfg(not(target_os = "android"))]
mod pc {
    use crate::decoder::{CodecEvent, Decoder, Opener, Plan};
    use crate::encoder::{Encoder, EncoderEvent, Output};
    use crate::format::StreamFormat;
    use crate::host::Platform;
    use crate::settings::Settings;
    use crossbeam_channel::Sender;
    use jni::objects::JObject;
    use jni::Env;
    use mirror_core::files::Target;
    use mirror_core::sending::Source;
    use mirror_proto::session::Codec;
    use mirror_sound::playout::{Notice, Playout, Speaker};
    use parking_lot::Mutex;
    use std::sync::Arc;

    const NOT_HERE: &str = "solo funciona en un celular";

    /// Abrirse a la red desde una prueba haría saltar el aviso del cortafuegos.
    pub const LOOPBACK_ONLY: bool = true;

    pub struct Device;
    pub struct Nothing;

    /// Se queda con su extremo, como el de verdad. Si se cerrara, la espera del hilo de video terminaría
    /// siempre al instante, y el de cada app que abre una prueba ocuparía un núcleo de este PC.
    pub struct NoVideo {
        _events: Sender<(u64, CodecEvent)>,
    }

    impl Platform for Device {
        type Surface = ();
        type Opener = NoVideo;
        type Speaker = Nothing;
        type Encoder = Nothing;

        fn opener(&self, _events: Sender<(u64, CodecEvent)>) -> NoVideo {
            NoVideo { _events }
        }

        fn speaker(&self, _: Sender<Notice>) -> Nothing {
            Nothing
        }

        fn encoder(&self, _: Codec, _: &Settings, _: Sender<EncoderEvent>) -> anyhow::Result<(Nothing, ())> {
            anyhow::bail!(NOT_HERE)
        }
    }

    impl Opener for NoVideo {
        type Surface = ();
        type Decoder = Nothing;

        fn open(&mut self, _: &Plan, _: &StreamFormat, _: &(), _: u64) -> anyhow::Result<Nothing> {
            anyhow::bail!(NOT_HERE)
        }
    }

    impl Decoder for Nothing {
        fn queue(&mut self, _: usize, _: &[u8], _: u64) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }

        fn release(&mut self, _: usize, _: bool) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }
    }

    impl Encoder for Nothing {
        fn take(&mut self, _: &Output, _: &mut Vec<u8>) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }

        fn request_key(&mut self) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }

        fn set_bitrate(&mut self, _: u32) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }
    }

    impl Speaker for Nothing {
        fn start(&mut self, _: Arc<Mutex<Playout>>) -> anyhow::Result<()> {
            anyhow::bail!(NOT_HERE)
        }

        fn stop(&mut self) {}
    }

    pub fn set_up() {}

    pub fn surface_from(_: &mut Env, surface: &JObject) -> Option<()> {
        (!surface.is_null()).then_some(())
    }

    pub fn surface_to<'local>(_: &mut Env<'local>, _: &()) -> JObject<'local> {
        JObject::null()
    }

    pub fn file_from(_: i32) -> anyhow::Result<Target> {
        anyhow::bail!(NOT_HERE)
    }

    pub fn source_from(_: i32) -> anyhow::Result<Source> {
        anyhow::bail!(NOT_HERE)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crossbeam_channel::{unbounded, TryRecvError};

        #[test]
        fn el_hilo_de_video_tiene_a_quien_esperar() {
            let (events, codec) = unbounded();
            let _opener = Device.opener(events);
            assert!(matches!(codec.try_recv(), Err(TryRecvError::Empty)));
        }
    }
}
