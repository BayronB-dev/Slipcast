//! Puente entre Kotlin y el núcleo.
//!
//! Lo que solo existe en Android (MediaCodec, AAudio) queda tras `cfg(target_os = "android")`;
//! el resto se prueba en el PC con `cargo test -p mirror-android`.

pub mod audio;
pub mod bridge;
pub mod contract;
pub mod decoder;
pub mod device;
pub mod encoder;
pub mod files;
pub mod format;
pub mod host;
pub mod settings;
pub mod stats;
pub mod upcalls;
