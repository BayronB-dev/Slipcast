//! Agente: todo lo que ocurre dentro de la sesión de Windows del usuario.

pub mod audio;
pub mod clipboard;
pub mod controls;
pub mod desktop;
pub mod input;
pub mod process;
pub mod video;

/// Zona del escritorio virtual que se está transmitiendo, en píxeles físicos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// Marca de los eventos de entrada que genera Slipcast (`dwExtraInfo`).
pub const INPUT_TAG: usize = 0x4D49_5252;
