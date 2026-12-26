//! Las tarjetas gráficas de este PC y las pantallas de cada una.
//!
//! Una pantalla solo la puede capturar la tarjeta de la que cuelga: es la pantalla pedida quien elige con
//! cuál se trabaja, y no la marca ni el orden.

use super::SurfaceRect;
use anyhow::{Context, Result};
use mirror_proto::language::both;
use mirror_proto::session::MonitorInfo;
use serde::{Deserialize, Serialize};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

pub const NVIDIA: u32 = 0x10DE;
pub const INTEL: u32 = 0x8086;
pub const AMD: u32 = 0x1002;
const MICROSOFT: u32 = 0x1414;

/// Una tarjeta gráfica. Windows le da otro número al reiniciar, y también al actualizar su controlador.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub luid: LUID,
    pub vendor: u32,
    /// No es una tarjeta: Windows dibuja con el procesador.
    pub software: bool,
}

/// Cómo describe Windows una tarjeta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    /// La versión de su controlador; vacía si no la dice.
    pub driver: String,
    pub vendor: u32,
    pub device: u32,
    pub software: bool,
}

impl Card {
    pub fn of(adapter: &IDXGIAdapter1) -> Result<Self> {
        let desc = unsafe { adapter.GetDesc1() }.context(both(
            "la tarjeta gráfica no se describe",
            "the graphics card doesn't describe itself",
        ))?;
        let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').trim().to_owned();
        let version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) };
        let driver = version.map_or(String::new(), |version| {
            [48, 32, 16, 0].map(|shift| (version >> shift & 0xFFFF).to_string()).join(".")
        });
        let software = Place::of(adapter).is_some_and(|place| place.software);
        Ok(Self { name, driver, vendor: desc.VendorId, device: desc.DeviceId, software })
    }
}

impl Place {
    fn of(adapter: &IDXGIAdapter1) -> Option<Self> {
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        // Sin controlador, la que lleva las pantallas es de Microsoft pero no se declara por software.
        let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || desc.VendorId == MICROSOFT;
        Some(Self { luid: desc.AdapterLuid, vendor: desc.VendorId, software })
    }

    pub fn adapter(self) -> Result<IDXGIAdapter1> {
        let factory: IDXGIFactory4 =
            unsafe { CreateDXGIFactory1() }.context(both("DXGI no responde", "DXGI isn't responding"))?;
        unsafe { factory.EnumAdapterByLuid(self.luid) }
            .context(both("la tarjeta gráfica ya no está", "the graphics card is no longer there"))
    }

    /// El Direct3D por software que trae Windows, haya la tarjeta que haya.
    pub fn warp() -> Result<Self> {
        let factory: IDXGIFactory4 =
            unsafe { CreateDXGIFactory1() }.context(both("DXGI no responde", "DXGI isn't responding"))?;
        let adapter = unsafe { factory.EnumWarpAdapter() }.context(both(
            "Windows no puede dibujar sin tarjeta",
            "Windows can't draw without a graphics card",
        ))?;
        Self::of(&adapter).context(both(
            "Windows no describe su tarjeta por software",
            "Windows doesn't describe its software graphics card",
        ))
    }
}

pub struct Screen {
    pub output: IDXGIOutput5,
    pub info: MonitorInfo,
    /// Lo que ocupa en el escritorio.
    pub rect: SurfaceRect,
    pub place: Place,
}

/// Lo que hay conectado en un momento dado.
pub struct Layout {
    factory: IDXGIFactory1,
    /// En el orden de Windows.
    pub places: Vec<Place>,
    /// Las encendidas, la principal primero.
    pub screens: Vec<Screen>,
}

impl Layout {
    /// Se parte de una fábrica nueva: las anteriores no ven los cambios.
    pub fn read() -> Result<Self> {
        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.context(both("DXGI no responde", "DXGI isn't responding"))?;
        let (mut places, mut screens) = (Vec::new(), Vec::new());
        for adapter in (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok()) {
            let Some(place) = Place::of(&adapter) else { continue };
            places.push(place);
            let outputs = (0..).map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok());
            screens.extend(outputs.filter_map(|output| Screen::describe(&output, place)));
        }
        screens.sort_by_key(|screen| !screen.info.primary);
        screens.truncate(u8::MAX as usize);
        for (index, screen) in screens.iter_mut().enumerate() {
            screen.info.index = index as u8;
            screen.info.name = format!("Pantalla {}", index + 1);
        }
        Ok(Self { factory, places, screens })
    }

    /// Conectaron, quitaron o cambiaron algo desde entonces.
    pub fn outdated(&self) -> bool {
        !unsafe { self.factory.IsCurrent() }.as_bool()
    }

    /// La pedida, o la principal si esa no está.
    pub fn screen(&self, monitor: u8) -> Option<&Screen> {
        self.screens.get(monitor as usize).or(self.screens.first())
    }

    /// La tarjeta con la que hay que trabajar para esa pantalla. Si están todas apagadas, la primera, que es
    /// de la que cuelga la principal.
    pub fn place(&self, monitor: u8) -> Option<Place> {
        self.screen(monitor).map(|screen| screen.place).or(self.places.first().copied())
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        self.screens.iter().map(|screen| screen.info.clone()).collect()
    }
}

impl Screen {
    /// `None` si está apagada o no forma parte del escritorio.
    fn describe(output: &IDXGIOutput, place: Place) -> Option<Self> {
        let desc = unsafe { output.GetDesc() }.ok()?;
        let area = desc.DesktopCoordinates;
        let rect = SurfaceRect {
            left: area.left,
            top: area.top,
            width: u32::try_from(area.right - area.left).ok()?,
            height: u32::try_from(area.bottom - area.top).ok()?,
        };
        if !desc.AttachedToDesktop.as_bool() || rect.width == 0 || rect.height == 0 {
            return None;
        }
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let name = PCWSTR(desc.DeviceName.as_ptr());
        let known = unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
        let info = MonitorInfo {
            index: 0,
            name: String::new(),
            width: rect.width as u16,
            height: rect.height as u16,
            refresh_hz: if known { mode.dmDisplayFrequency as u16 } else { 0 },
            // La principal está siempre en el origen del escritorio virtual.
            primary: (rect.left, rect.top) == (0, 0),
        };
        Some(Self { output: output.cast().ok()?, info, rect, place })
    }
}

/// Pantallas que se podrían transmitir ahora mismo, la principal primero. No empieza a capturar.
pub fn monitors() -> Result<Vec<MonitorInfo>> {
    // Sin esto Windows da medidas escaladas.
    let previous = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let layout = Layout::read();
    unsafe { SetThreadDpiAwarenessContext(previous) };
    Ok(layout?.monitors())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Este equipo muestra dos veces la misma tarjeta, una de ellas sin pantallas: por marca o por orden se
    /// podría elegir la que no puede capturar.
    #[test]
    fn la_pantalla_pedida_dice_con_que_tarjeta_se_trabaja() {
        let layout = Layout::read().unwrap();
        assert!(layout.places.iter().any(|place| place.software), "Windows siempre trae la suya");
        let Some(main) = layout.screens.first() else { return eprintln!("omitida: no hay pantallas") };
        for screen in &layout.screens {
            assert!(layout.places.contains(&screen.place));
            assert_eq!(layout.place(screen.info.index), Some(screen.place));
        }
        assert_eq!(layout.screen(200).unwrap().rect, main.rect, "si no está la pedida, la principal");
    }

    #[test]
    fn la_tarjeta_por_software_se_reconoce() {
        let warp = Place::warp().unwrap();
        assert!(warp.software && warp.vendor == MICROSOFT, "{warp:?}");
        assert!(!Layout::read().unwrap().screens.iter().any(|screen| screen.place == warp));
    }
}
