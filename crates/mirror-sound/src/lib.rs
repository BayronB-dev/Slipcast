//! El sonido que viaja entre los equipos, igual en los dos sentidos: [`packer`] lo comprime donde suena y
//! [`playout`] lo toca sin cortes donde se escucha. Capturarlo y el altavoz son de cada sistema.

pub mod packer;
pub mod playout;

pub const RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
