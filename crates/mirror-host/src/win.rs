//! Piezas pequeñas de Windows que comparten varios módulos.

use mirror_proto::language::{both, Both};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, RevertToSelf, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcessToken, SetEvent, SetPriorityClass,
    SetThreadPriority, WaitForMultipleObjects, HIGH_PRIORITY_CLASS, INFINITE, THREAD_PRIORITY,
};

/// Identificador del sistema de SYSTEM.
pub const SYSTEM_SID: &str = "S-1-5-18";

pub fn own(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

pub fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// Conserva el código de Windows para que `io::Error::kind` funcione.
pub fn os_error(error: windows::core::Error) -> io::Error {
    match WIN32_ERROR::from_error(&error) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other(error),
    }
}

/// Un error, para quien lo lea en cualquiera de los dos idiomas. De los de Windows va solo el número, que es lo que se
/// busca: su explicación viene en el idioma de Windows y como frase aparte, y pegada a una nuestra se leería mal.
pub fn reason(error: &io::Error) -> Both {
    let ours = error.get_ref().and_then(|inner| inner.downcast_ref::<Both>());
    match (ours, error.raw_os_error()) {
        (Some(ours), _) => ours.clone(),
        (None, Some(code)) => both(format!("error {code}"), format!("error {code}")),
        (None, None) => both("no se sabe por qué", "the reason isn't known"),
    }
}

/// Señal de Windows. Las manuales siguen encendidas hasta apagarlas; las demás se
/// apagan solas en cuanto alguien las atiende.
pub struct Event(OwnedHandle);

impl Event {
    pub fn manual() -> io::Result<Self> {
        Self::new(true)
    }

    pub fn auto() -> io::Result<Self> {
        Self::new(false)
    }

    fn new(manual: bool) -> io::Result<Self> {
        unsafe { CreateEventW(None, manual, false, None) }.map(|event| Self(own(event))).map_err(os_error)
    }

    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.raw()) };
    }

    pub fn is_set(&self) -> bool {
        wait_any(&[self.raw()], Some(Duration::ZERO)) == Some(0)
    }

    pub fn raw(&self) -> HANDLE {
        raw(&self.0)
    }
}

/// Espera a que se encienda alguna y dice cuál; `None` si se acaba el plazo.
pub fn wait_any(handles: &[HANDLE], timeout: Option<Duration>) -> Option<usize> {
    let millis = timeout.map_or(INFINITE, |t| t.as_micros().div_ceil(1000).min(INFINITE as u128 - 1) as u32);
    let signaled = unsafe { WaitForMultipleObjects(handles, false, millis) };
    if signaled == WAIT_TIMEOUT {
        return None;
    }
    let index = signaled.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    // Un identificador inválido haría girar en vacío a quien espera: se trata como
    // la primera señal, que siempre es la de terminar.
    Some(if index < handles.len() { index } else { 0 })
}

/// Descriptor de seguridad a partir de su forma escrita (SDDL).
pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

// Es memoria propia que nadie modifica.
unsafe impl Send for SecurityDescriptor {}
unsafe impl Sync for SecurityDescriptor {}

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            let text = HSTRING::from(sddl);
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(os_error)?;
        Ok(Self(descriptor))
    }

    pub fn raw(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    /// Lo que piden las funciones que crean objetos; nunca se hereda.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// Identificador (SID) de quien ejecuta este proceso.
pub fn current_user_sid() -> io::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(os_error)?;
    token_user_sid(&own(token))
}

pub fn token_user_sid(token: &OwnedHandle) -> io::Result<String> {
    // El usuario y su SID ocupan menos de 100 bytes; alineado como pide la estructura.
    let mut buffer = [0u64; 32];
    let mut size = 0;
    unsafe {
        let target = Some(buffer.as_mut_ptr().cast());
        GetTokenInformation(raw(token), TokenUser, target, size_of_val(&buffer) as u32, &mut size)
            .map_err(os_error)?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(os_error)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid.map_err(io::Error::other)
    }
}

pub fn is_system() -> bool {
    current_user_sid().is_ok_and(|sid| sid == SYSTEM_SID)
}

/// Hace algo con la identidad que `assume` le da a este hilo, y después vuelve a la suya.
pub fn with_identity<T>(
    assume: impl FnOnce() -> windows::core::Result<()>,
    action: impl FnOnce() -> T,
) -> io::Result<T> {
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            // Seguir con la identidad de otro sería peor que terminar.
            if unsafe { RevertToSelf() }.is_err() {
                std::process::abort();
            }
        }
    }
    assume().map_err(os_error)?;
    let _revert = Revert;
    Ok(action())
}

/// Las bibliotecas solo se cargan de System32 y de la carpeta del ejecutable: una
/// plantada en la carpeta actual o en el PATH correría con permisos de sistema.
pub fn restrict_dll_search() {
    let folders = LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR;
    if let Err(error) = unsafe { SetDefaultDllDirectories(folders) } {
        log::error!("no se pudo limitar de dónde se cargan las bibliotecas: {error}");
    }
}

/// Antes que los programas normales. Slipcast casi no usa el procesador, pero cuando le
/// toca no puede esperar a que termine, por ejemplo, una compilación.
pub fn raise_process_priority() {
    if let Err(error) = unsafe { SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS) } {
        log::debug!("el proceso queda con prioridad normal: {error}");
    }
}

pub fn raise_priority(priority: THREAD_PRIORITY) {
    if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), priority) } {
        log::debug!("el hilo queda con prioridad normal: {error}");
    }
}

/// Nombre del equipo tal como lo escribió el usuario.
pub fn computer_name() -> String {
    let mut name = [0u16; 256];
    let mut size = name.len() as u32;
    let read = unsafe {
        GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(name.as_mut_ptr())), &mut size)
    };
    match read {
        Ok(()) if size > 0 => String::from_utf16_lossy(&name[..(size as usize).min(name.len())]),
        _ => "PC".into(),
    }
}

/// Texto que Windows devuelve terminado en cero.
///
/// # Safety
/// `text` es nulo o apunta a un texto terminado en cero que sigue vivo.
pub unsafe fn text(text: PCWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    String::from_utf16_lossy(unsafe { text.as_wide() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_senales_se_esperan_y_se_apagan() {
        let (manual, auto) = (Event::manual().unwrap(), Event::auto().unwrap());
        let both = [manual.raw(), auto.raw()];
        assert_eq!(wait_any(&both, Some(Duration::ZERO)), None);
        auto.set();
        assert_eq!(wait_any(&both, None), Some(1));
        assert_eq!(wait_any(&both, Some(Duration::from_millis(1))), None, "se apagó al atenderla");
        manual.set();
        assert!(manual.is_set() && manual.is_set(), "la manual sigue encendida");
    }

    #[test]
    fn se_sabe_quien_ejecuta_el_proceso() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(!computer_name().is_empty());
    }

    #[test]
    fn un_descriptor_mal_escrito_es_un_error() {
        assert!(SecurityDescriptor::from_sddl("D:P(A;;GA;;;SY)").is_ok());
        assert!(SecurityDescriptor::from_sddl("esto no es SDDL").is_err());
    }
}
