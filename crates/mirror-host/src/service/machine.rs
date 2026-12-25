//! Lo que el registro de Windows cuenta de este equipo. Solo se lee.

use crate::win::text;
use std::ffi::c_void;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const WEBVIEW: &str = r"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

/// Un texto corto de `HKEY_LOCAL_MACHINE`.
pub fn read_text(key: &str, name: &str) -> Option<String> {
    let mut value = [0u16; 128];
    read_value(key, name, RRF_RT_REG_SZ, value.as_mut_ptr().cast(), size_of_val(&value))
        .then(|| unsafe { text(PCWSTR(value.as_ptr())) })
}

pub fn read_number(key: &str, name: &str) -> Option<u32> {
    let mut value = 0u32;
    read_value(key, name, RRF_RT_REG_DWORD, (&raw mut value).cast(), 4).then_some(value)
}

fn read_value(key: &str, name: &str, kind: REG_ROUTINE_FLAGS, target: *mut c_void, size: usize) -> bool {
    let (key, name, mut size) = (HSTRING::from(key), HSTRING::from(name), size as u32);
    let (target, size) = (Some(target), Some(&raw mut size));
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, &name, kind, None, target, size) == NO_ERROR }
}

/// `10.0.26200.8457 (Professional)`. La edición dice, por ejemplo, si es una «N», a la que le faltan piezas.
pub fn windows_version() -> String {
    let number = |name| read_number(WINDOWS, name).unwrap_or_default();
    let written = |name| read_text(WINDOWS, name).unwrap_or_default();
    format!(
        "{}.{}.{}.{} ({})",
        number("CurrentMajorVersionNumber"),
        number("CurrentMinorVersionNumber"),
        written("CurrentBuildNumber"),
        number("UBR"),
        written("EditionID")
    )
}

/// La pieza de Microsoft con la que se dibuja la ventana.
pub fn webview_version() -> Option<String> {
    let roots = [r"SOFTWARE\WOW6432Node", "SOFTWARE"];
    roots.iter().find_map(|root| read_text(&format!(r"{root}\{WEBVIEW}"), "pv"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn se_lee_el_registro_sin_inventar() {
        assert!(read_text(WINDOWS, "ProductName").is_some_and(|name| name.contains("Windows")));
        assert_eq!(read_number(WINDOWS, "CurrentMajorVersionNumber"), Some(10));
        assert_eq!(read_text(WINDOWS, "Esto no existe"), None);
        assert_eq!(read_number(WINDOWS, "ProductName"), None, "no es un número");
    }

    #[test]
    fn se_sabe_que_windows_es() {
        let version = windows_version();
        assert!(version.starts_with("10.0.") && version.ends_with(')'), "{version}");
        let build: u32 = version.split('.').nth(2).unwrap().parse().unwrap();
        assert!(build >= 19_041, "{version}");
        println!("Windows {version}, WebView2 {:?}", webview_version());
    }
}
