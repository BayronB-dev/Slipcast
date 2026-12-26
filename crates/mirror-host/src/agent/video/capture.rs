//! El escritorio de Windows, con Desktop Duplication: es la única captura que
//! también ve la pantalla de inicio de sesión y los avisos de administrador.

use super::convert::Rotation;
use super::cursor::{to_rgba, RawShape, ShapeKind};
use super::gpu::Gpu;
use super::screens::{Layout, Place, Screen};
use super::source::{Image, Pointer, Source, Surface, Trouble, Update};
use super::SurfaceRect;
use crate::agent::desktop::{follow_input_desktop, is_secure};
use anyhow::{anyhow, Context};
use mirror_core::clock::qpc_to_us;
use mirror_proto::language::{both, Both};
use mirror_proto::session::{CursorShape, DesktopState, MonitorInfo};
use std::time::Duration;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{E_ACCESSDENIED, POINT, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};

#[derive(Default)]
pub struct Desktop {
    layout: Option<Layout>,
    capture: Option<Capture>,
}

struct Capture {
    duplication: IDXGIOutputDuplication,
    texture_size: (u32, u32),
    /// Hay una imagen sin devolver a Windows.
    holding: bool,
    /// Lo que ocupa la pantalla en el escritorio.
    rect: SurfaceRect,
    /// Lo último que se contó del cursor.
    pointer: Option<Pointer>,
    corner: POINT,
    hotspot: POINT,
    visible: bool,
    shape: Vec<u8>,
    /// Ya entregó alguna imagen.
    started: bool,
    drawn: Vec<RECT>,
    moved: Vec<DXGI_OUTDUPL_MOVE_RECT>,
}

impl Source for Desktop {
    fn place(&mut self, monitor: u8) -> anyhow::Result<Place> {
        let layout = self.layout.insert(Layout::read()?);
        layout.place(monitor).context(both("no hay ninguna tarjeta gráfica", "there's no graphics card"))
    }

    fn open(&mut self, gpu: &Gpu, monitor: u8) -> Result<Surface, Trouble> {
        self.close();
        follow_input_desktop().map_err(|error| match error.kind() {
            std::io::ErrorKind::PermissionDenied => Trouble::Denied,
            _ => Trouble::Failed(
                anyhow!(error)
                    .context(both("no se pudo seguir al escritorio", "couldn't follow the desktop")),
            ),
        })?;

        let layout = self.layout.as_ref().ok_or(Trouble::Lost)?;
        let screen = layout.screen(monitor).ok_or(Trouble::NoScreen)?;

        let duplication = duplicate(gpu, screen).map_err(|error| {
            trouble(error, both("no se pudo capturar la pantalla", "couldn't capture the screen"))
        })?;
        let desc = unsafe { duplication.GetDesc() };
        let surface = Surface {
            rect: screen.rect,
            rotation: Rotation::from_dxgi(desc.Rotation),
            refresh_us: refresh_us(&desc),
            monitor: screen.info.index,
        };
        self.capture = Some(Capture {
            duplication,
            texture_size: surface.texture_size(),
            holding: false,
            rect: screen.rect,
            pointer: None,
            corner: POINT::default(),
            hotspot: POINT::default(),
            visible: false,
            shape: Vec::new(),
            started: false,
            drawn: Vec::new(),
            moved: Vec::new(),
        });
        Ok(surface)
    }

    fn next(&mut self, timeout: Duration) -> Result<Update, Trouble> {
        self.capture.as_mut().ok_or(Trouble::Lost)?.next(timeout)
    }

    fn close(&mut self) {
        self.capture = None;
    }

    fn outdated(&self) -> bool {
        self.layout.as_ref().is_some_and(Layout::outdated)
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        self.layout.as_ref().map(Layout::monitors).unwrap_or_default()
    }

    fn desktop(&self) -> DesktopState {
        let (locked, user_session) = session_state().unwrap_or_default();
        DesktopState { secure: is_secure(), locked, user_session }
    }
}

impl Capture {
    fn next(&mut self, timeout: Duration) -> Result<Update, Trouble> {
        // Windows recomienda devolver la imagen justo antes de pedir otra:
        // mientras tanto no gasta copiando cambios que nadie va a leer.
        self.release()?;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let timeout = timeout.as_micros().div_ceil(1000) as u32;
        match unsafe { self.duplication.AcquireNextFrame(timeout, &mut info, &mut resource) } {
            Ok(()) => self.holding = true,
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Update::default()),
            Err(error) => return Err(trouble(error, both("la captura falló", "the capture failed"))),
        }

        let mut update = Update::default();
        if info.PointerShapeBufferSize > 0 {
            update.shape = self.read_shape(info.PointerShapeBufferSize);
        }
        if info.LastMouseUpdateTime != 0 {
            self.visible = info.PointerPosition.Visible.as_bool();
            // Si está oculto, Windows no dice dónde: vale la última posición.
            if self.visible {
                self.corner = info.PointerPosition.Position;
            }
        }
        if info.LastMouseUpdateTime != 0 || update.shape.is_some() {
            // La posición es la esquina de la imagen; interesa dónde apunta.
            update.pointer = Some(Pointer {
                x: self.corner.x + self.hotspot.x,
                y: self.corner.y + self.hotspot.y,
                visible: self.visible,
            });
        }
        // Sin hora de presentación solo cambió el cursor. Justo después de abrir,
        // además, la imagen todavía está en negro.
        if info.LastPresentTime != 0 {
            if update.pointer.is_none() {
                update.pointer = self.find_pointer().filter(|found| self.pointer != Some(*found));
            }
            let resource =
                resource.context(both("Windows no entregó la imagen", "Windows didn't deliver the image"))?;
            let texture: ID3D11Texture2D =
                resource.cast().context(both("la imagen no es una textura", "the image isn't a texture"))?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            if (desc.Width, desc.Height) != self.texture_size {
                return Err(Trouble::Lost);
            }
            let changed = self.changed(info.TotalMetadataBufferSize);
            update.image = Some(Image { texture, presented_us: qpc_to_us(info.LastPresentTime), changed });
        }
        self.pointer = update.pointer.or(self.pointer);
        Ok(update)
    }

    /// Mientras otro programa comparte o graba la pantalla, Windows dibuja el cursor dentro de la
    /// imagen y la captura ya no cuenta dónde está: sin preguntarlo, el celular lo devolvería una y
    /// otra vez al último sitio conocido. Tampoco lo cuenta con la pantalla recién despierta.
    fn find_pointer(&mut self) -> Option<Pointer> {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe { GetCursorInfo(&mut info) }.ok()?;
        let (x, y) = (info.ptScreenPos.x - self.rect.left, info.ptScreenPos.y - self.rect.top);
        let inside = (0..self.rect.width as i32).contains(&x) && (0..self.rect.height as i32).contains(&y);
        self.visible = info.flags == CURSOR_SHOWING && inside;
        self.corner = POINT { x: x - self.hotspot.x, y: y - self.hotspot.y };
        Some(Pointer { x, y, visible: self.visible })
    }

    /// Qué parte de la imagen dice Windows que es distinta de la anterior. Ante la duda, toda.
    fn changed(&mut self, metadata: u32) -> f32 {
        if !std::mem::replace(&mut self.started, true) || metadata == 0 {
            return 1.0;
        }
        let from = &self.duplication;
        let drawn = fill(&mut self.drawn, metadata, |size, list, used| unsafe {
            from.GetFrameDirtyRects(size, list, used)
        });
        let moved = fill(&mut self.moved, metadata, |size, list, used| unsafe {
            from.GetFrameMoveRects(size, list, used)
        });
        match (drawn, moved) {
            (Ok(drawn), Ok(moved)) => part(drawn, moved, self.texture_size),
            _ => 1.0,
        }
    }

    fn release(&mut self) -> Result<(), Trouble> {
        if !std::mem::take(&mut self.holding) {
            return Ok(());
        }
        unsafe { self.duplication.ReleaseFrame() }
            .map_err(|error| trouble(error, both("la captura falló", "the capture failed")))
    }

    fn read_shape(&mut self, size: u32) -> Option<CursorShape> {
        self.shape.resize(size as usize, 0);
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut needed = 0;
        let read = unsafe {
            self.duplication.GetFramePointerShape(
                size,
                self.shape.as_mut_ptr().cast(),
                &mut needed,
                &mut info,
            )
        };
        if let Err(error) = read {
            log::debug!("no se pudo leer el cursor: {error}");
            return None;
        }
        self.hotspot = info.HotSpot;
        to_rgba(&RawShape {
            kind: ShapeKind::from_dxgi(info.Type)?,
            width: info.Width,
            height: info.Height,
            pitch: info.Pitch,
            hot_x: info.HotSpot.x,
            hot_y: info.HotSpot.y,
            data: &self.shape[..(needed as usize).min(self.shape.len())],
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// Pide a Windows una lista que cabe en `bytes`, y devuelve lo que puso en ella.
fn fill<T: Clone + Default>(
    list: &mut Vec<T>,
    bytes: u32,
    ask: impl FnOnce(u32, *mut T, *mut u32) -> windows::core::Result<()>,
) -> windows::core::Result<&[T]> {
    list.resize(bytes as usize / size_of::<T>() + 1, T::default());
    let mut used = 0;
    ask(size_of_val(&list[..]) as u32, list.as_mut_ptr(), &mut used)?;
    Ok(&list[..list.len().min(used as usize / size_of::<T>())])
}

/// Qué parte de una imagen de ese tamaño ocupa lo que se dibujó en ella y lo que cambió de sitio, que el
/// codificador no siempre encuentra. Donde se pisan cuenta dos veces.
fn part(drawn: &[RECT], moved: &[DXGI_OUTDUPL_MOVE_RECT], (width, height): (u32, u32)) -> f32 {
    let zones = drawn.iter().chain(moved.iter().map(|moved| &moved.DestinationRect));
    let area: f32 = zones.map(|zone| (zone.right - zone.left) as f32 * (zone.bottom - zone.top) as f32).sum();
    (area / (width as f32 * height as f32)).clamp(0.0, 1.0)
}

/// Le pide a Windows la captura de una pantalla.
pub(super) fn duplicate(gpu: &Gpu, screen: &Screen) -> windows::core::Result<IDXGIOutputDuplication> {
    // Pedir BGRA de 8 bits deja que Windows convierta si la pantalla es HDR.
    unsafe { screen.output.DuplicateOutput1(&gpu.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]) }
}

fn trouble(error: windows::core::Error, what: Both) -> Trouble {
    match error.code() {
        DXGI_ERROR_ACCESS_LOST
        | DXGI_ERROR_INVALID_CALL
        | DXGI_ERROR_MODE_CHANGE_IN_PROGRESS
        | DXGI_ERROR_NOT_FOUND => Trouble::Lost,
        E_ACCESSDENIED | DXGI_ERROR_ACCESS_DENIED => Trouble::Denied,
        // Otra sesión de Windows ocupa la pantalla.
        DXGI_ERROR_SESSION_DISCONNECTED => Trouble::NoScreen,
        DXGI_ERROR_UNSUPPORTED => Trouble::OtherGpu(anyhow!(error).context(what)),
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => {
            let full = both("ya hay cuatro programas capturándola", "four programs are already capturing it");
            Trouble::Failed(anyhow!(full).context(what))
        }
        _ => Trouble::Failed(anyhow!(error).context(what)),
    }
}

fn refresh_us(desc: &DXGI_OUTDUPL_DESC) -> u64 {
    let rate = desc.ModeDesc.RefreshRate;
    (rate.Denominator as u64 * 1_000_000)
        .checked_div(rate.Numerator as u64)
        .filter(|us| *us > 0)
        .unwrap_or(16_667)
}

/// Si la sesión está bloqueada y si hay un usuario en ella.
fn session_state() -> Option<(bool, bool)> {
    let mut buffer = PWSTR::null();
    let mut size = 0;
    unsafe {
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut size)
            .ok()?;
        let state = (size as usize >= size_of::<WTSINFOEXW>() && !buffer.is_null())
            .then(|| buffer.0.cast::<WTSINFOEXW>().read_unaligned())
            .filter(|info| info.Level == 1)
            .map(|info| info.Data.WTSInfoExLevel1);
        WTSFreeMemory(buffer.0.cast());
        state.map(|state| (state.SessionFlags == WTS_SESSIONSTATE_LOCK as i32, state.UserName[0] != 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Desplazar una lista casi no dibuja nada, pero lo deja todo en otro sitio.
    #[test]
    fn lo_que_cambia_de_sitio_tambien_cuenta() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let to = |area| DXGI_OUTDUPL_MOVE_RECT { SourcePoint: POINT { x: 0, y: 40 }, DestinationRect: area };
        let drawn = [rect(0, 90, 100, 100)];
        assert_eq!(part(&drawn, &[], (100, 100)), 0.1);
        assert_eq!(part(&drawn, &[to(rect(0, 0, 100, 90))], (100, 100)), 1.0);
        assert_eq!(part(&[], &[], (100, 100)), 0.0);
        assert_eq!(part(&[drawn[0]; 30], &[to(drawn[0])], (100, 100)), 1.0, "nunca más de toda");
    }
}
