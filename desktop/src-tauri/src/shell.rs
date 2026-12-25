//! Lo que se le pide a Windows fuera de las ventanas de la app: abrir algo con su programa, y un aviso suyo.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteExW, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, MB_ICONINFORMATION, MB_OKCANCEL, MB_SETFOREGROUND, SW_SHOWNORMAL,
};

/// Donde Windows deja agregar las piezas que trae sin instalar.
pub const OPTIONAL_FEATURES: &str = "ms-settings:optionalfeatures";
/// La página de Microsoft de donde cualquiera puede instalar WebView2.
const WEBVIEW_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/consumer/";
const NO_WEBVIEW: &str = "A este Windows le falta WebView2, una pieza gratuita de Microsoft con la que Slipcast \
                          dibuja sus ventanas. Pulsa Aceptar para abrir su página, instálala y vuelve a abrir Slipcast.";

/// Abre un archivo o una dirección con el programa que tenga puesto la persona. Nunca algo que venga de una
/// página.
pub fn open(what: &OsStr) -> io::Result<()> {
    let what = HSTRING::from(what);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // No vuelve hasta que esté abierto: puede que justo después la app termine.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(what.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteExW(&mut info).map_err(io::Error::from)
    }
}

/// Abre la carpeta de un archivo, con él elegido.
pub fn show_file(path: &Path) -> io::Result<()> {
    path.metadata()?;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if item.is_null() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        shown.map_err(io::Error::from)
    }
}

/// Sin WebView2 no se puede dibujar ninguna ventana: lo cuenta con un aviso de Windows y ofrece la página de donde
/// se instala.
pub fn explain_missing_webview() {
    let style = MB_OKCANCEL | MB_ICONINFORMATION | MB_SETFOREGROUND;
    if unsafe { MessageBoxW(None, &HSTRING::from(NO_WEBVIEW), w!("Slipcast"), style) } != IDOK {
        return;
    }
    if let Err(e) = open(WEBVIEW_PAGE.as_ref()) {
        log::error!("no se pudo abrir la página de WebView2: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abre_lo_que_hay_y_avisa_si_no_esta() {
        // Sin argumentos termina en el acto, y no enseña ninguna ventana.
        let quiet = Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\rundll32.exe");
        open(quiet.as_os_str()).unwrap();
        let missing = std::env::temp_dir().join("mirror-no-existe.txt");
        assert!(open(missing.as_os_str()).is_err());
        assert!(show_file(&missing).is_err());
    }
}
