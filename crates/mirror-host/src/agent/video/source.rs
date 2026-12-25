//! De dónde salen las imágenes: el escritorio o, en las pruebas, una escena.

use super::convert::Rotation;
use super::gpu::Gpu;
use super::screens::Place;
use super::SurfaceRect;
use mirror_proto::session::{CursorShape, DesktopState, MonitorInfo};
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub trait Source {
    /// Mira qué pantallas hay y dice de qué tarjeta es la pedida, o la principal
    /// si esa no existe. Con todas apagadas, la tarjeta de la que colgarían.
    fn place(&mut self, monitor: u8) -> anyhow::Result<Place>;

    /// Empieza a entregar imágenes de ese monitor, con la tarjeta que dijo
    /// [`Source::place`]. Si ya estaba abierta, la abre de nuevo.
    fn open(&mut self, gpu: &Gpu, monitor: u8) -> Result<Surface, Trouble>;

    /// Espera como mucho `timeout` a que cambie algo.
    fn next(&mut self, timeout: Duration) -> Result<Update, Trouble>;

    fn close(&mut self);

    /// Conectaron, quitaron o cambiaron una pantalla: conviene abrir de nuevo.
    fn outdated(&self) -> bool;

    fn monitors(&self) -> Vec<MonitorInfo>;

    fn desktop(&self) -> DesktopState;
}

/// Lo que se está capturando.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    /// Tal como se ve, ya girado.
    pub rect: SurfaceRect,
    pub rotation: Rotation,
    pub refresh_us: u64,
    pub monitor: u8,
}

impl Surface {
    pub fn seen_size(&self) -> (u32, u32) {
        (self.rect.width, self.rect.height)
    }

    /// Tamaño de las texturas que entrega la fuente, sin girar.
    pub fn texture_size(&self) -> (u32, u32) {
        self.rotation.turn(self.seen_size())
    }
}

#[derive(Default)]
pub struct Update {
    pub image: Option<Image>,
    pub pointer: Option<Pointer>,
    pub shape: Option<CursorShape>,
}

/// Solo es válida hasta la siguiente llamada a [`Source::next`].
pub struct Image {
    pub texture: ID3D11Texture2D,
    pub presented_us: u64,
    /// Qué parte puede ser distinta de la imagen anterior, de 0 a 1.
    pub changed: f32,
}

/// Punto activo del cursor, en píxeles de la superficie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pointer {
    pub x: i32,
    pub y: i32,
    pub visible: bool,
}

#[derive(Debug)]
pub enum Trouble {
    /// Cambió el escritorio, la resolución o el modo: basta con abrir de nuevo.
    Lost,
    /// Lo que hay en pantalla no se puede ver sin permisos de sistema.
    Denied,
    /// No hay ninguna pantalla encendida o conectada.
    NoScreen,
    /// Windows no deja capturar esa pantalla con la tarjeta de la que dice que cuelga: pasa en
    /// portátiles de dos gráficas, y un instante al cambiar de modo.
    OtherGpu(anyhow::Error),
    /// No queda ningún codificador que funcione. Solo lo dice el motor.
    NoEncoder,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Trouble {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}
