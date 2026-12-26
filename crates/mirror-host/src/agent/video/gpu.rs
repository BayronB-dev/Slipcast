//! Dispositivo D3D11 del hilo de video.

use super::screens::{Card, Place, NVIDIA};
use anyhow::{Context, Result};
use mirror_proto::language::both;
use std::ffi::c_void;
use std::sync::OnceLock;
use windows::core::{s, w, Interface};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// Captura, conversión y codificación comparten este dispositivo y un solo
/// hilo: NVIDIA advierte de comportamientos indefinidos si se reparten.
///
/// Crearlo tarda entre 200 y 400 ms, así que se conserva aunque no haya nadie
/// mirando; en reposo no usa la GPU.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub place: Place,
    pub card: Card,
}

impl Gpu {
    pub fn open_on(place: Place) -> Result<Self> {
        let adapter = place.adapter()?;
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .context(both("no se pudo abrir la tarjeta gráfica", "couldn't open the graphics card"))?;
        let device =
            device.context(both("D3D11 no devolvió el dispositivo", "D3D11 didn't return the device"))?;
        let context =
            context.context(both("D3D11 no devolvió el contexto", "D3D11 didn't return the context"))?;
        Ok(Self { device, context, place, card: Card::of(&adapter)? })
    }

    /// Pide a la GPU que mantenga sus relojes al máximo, o deja de pedirlo.
    ///
    /// Con poca carga la GPU se frena y codificar se vuelve irregular: aquí el
    /// p99 baja de 4 a 2 ms, a cambio de unos 10 W. Es el refuerzo de Reflex, que
    /// solo afecta a este dispositivo y termina con él; el perfil del controlador
    /// haría lo mismo, pero exige elevar y queda escrito en el equipo.
    pub fn boost_clocks(&self, on: bool) {
        if self.place.vendor != NVIDIA {
            return;
        }
        let Some(set_sleep_mode) = nvapi_set_sleep_mode() else { return };
        let settings = SleepMode {
            version: size_of::<SleepMode>() as u32 | 1 << 16,
            low_latency: 0,
            boost: on as u8,
            ..Default::default()
        };
        let status = unsafe { set_sleep_mode(self.device.as_raw(), &settings) };
        if status != 0 {
            log::debug!("NVAPI no aceptó el cambio de relojes: {status}");
        }
    }

    /// Devuelve la memoria que el controlador conserva después de codificar. La próxima vez la
    /// vuelve a pedir.
    pub fn trim(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(device) = self.device.cast::<IDXGIDevice3>() {
                device.Trim();
            }
        }
    }

    /// El controlador se reinició o se actualizó: hay que crear otro dispositivo.
    pub fn is_lost(&self) -> bool {
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }
}

/// `NV_SET_SLEEP_MODE_PARAMS_V1` de NVAPI.
#[repr(C)]
#[derive(Default)]
struct SleepMode {
    version: u32,
    low_latency: u8,
    boost: u8,
    minimum_interval_us: u32,
    use_markers: u8,
    reserved: [u8; 31],
}

type SetSleepMode = unsafe extern "C" fn(device: *mut c_void, settings: *const SleepMode) -> i32;

/// `NvAPI_D3D_SetSleepMode`, o `None` si el controlador no la ofrece.
fn nvapi_set_sleep_mode() -> Option<SetSleepMode> {
    // NVAPI no exporta sus funciones por nombre: se piden por número.
    const INITIALIZE: u32 = 0x0150_E828;
    const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;
    type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
    static FUNCTION: OnceLock<Option<SetSleepMode>> = OnceLock::new();
    *FUNCTION.get_or_init(|| unsafe {
        let library = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let query = GetProcAddress(library, s!("nvapi_QueryInterface"))?;
        let query: QueryInterface = std::mem::transmute(query);
        let (initialize, set_sleep_mode) = (query(INITIALIZE), query(SET_SLEEP_MODE));
        if initialize.is_null() || set_sleep_mode.is_null() {
            return None;
        }
        let initialize: unsafe extern "C" fn() -> i32 = std::mem::transmute(initialize);
        (initialize() == 0).then(|| std::mem::transmute::<*mut c_void, SetSleepMode>(set_sleep_mode))
    })
}
