//! Escritorio que recibe la entrada: el normal, el de los avisos de
//! administrador (UAC) o el de inicio de sesión.
//!
//! Capturar e inyectar solo funciona desde un hilo asociado al escritorio que
//! está a la vista, y Windows lo cambia sin avisar.

use std::cell::RefCell;
use std::io;
use windows::Win32::Foundation::{GENERIC_ALL, HANDLE, WIN32_ERROR};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop,
    DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, HDESK, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;

thread_local! {
    /// Escritorio abierto para este hilo. Windows no deja cerrarlo mientras se
    /// usa, así que se conserva hasta pasar al siguiente.
    static FOLLOWED: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}

/// Asocia el hilo actual al escritorio que está a la vista. Devuelve si cambió.
///
/// El hilo no puede tener ventanas ni ganchos. Falla con `PermissionDenied` si
/// el escritorio es seguro y el proceso no corre como SYSTEM.
pub fn follow_input_desktop() -> io::Result<bool> {
    let input = Desktop::open_input(DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0))?;
    if desktop_name(input.0)? == thread_desktop_name()? {
        return Ok(false);
    }
    unsafe { SetThreadDesktop(input.0) }.map_err(os_error)?;
    FOLLOWED.set(Some(input));
    Ok(true)
}

/// Si lo que está a la vista es un aviso de administrador o el inicio de sesión.
/// También cuenta como seguro el escritorio que este proceso no puede abrir.
pub fn is_secure() -> bool {
    match Desktop::open_input(DESKTOP_READOBJECTS) {
        Ok(desktop) => desktop_name(desktop.0).is_ok_and(|name| name.eq_ignore_ascii_case("Winlogon")),
        Err(_) => true,
    }
}

/// Bloquea Windows. Solo funciona dentro de la sesión del usuario.
pub fn lock() -> io::Result<()> {
    unsafe { LockWorkStation() }.map_err(os_error)
}

struct Desktop(HDESK);

impl Desktop {
    fn open_input(access: DESKTOP_ACCESS_FLAGS) -> io::Result<Self> {
        unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, access) }.map(Self).map_err(os_error)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = unsafe { CloseDesktop(self.0) };
    }
}

fn thread_desktop_name() -> io::Result<String> {
    // Este identificador es prestado: no hay que cerrarlo.
    desktop_name(unsafe { GetThreadDesktop(GetCurrentThreadId()) }.map_err(os_error)?)
}

fn desktop_name(desktop: HDESK) -> io::Result<String> {
    let mut name = [0u16; 128];
    let size = size_of_val(&name) as u32;
    unsafe {
        GetUserObjectInformationW(HANDLE(desktop.0), UOI_NAME, Some(name.as_mut_ptr().cast()), size, None)
    }
    .map_err(os_error)?;
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..len]))
}

/// Conserva el código de Windows para que `io::Error::kind` funcione.
fn os_error(error: windows::core::Error) -> io::Error {
    match WIN32_ERROR::from_error(&error) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other(error),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::RemoteDesktop::*;
    use windows::Win32::System::StationsAndDesktops::CreateDesktopW;
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetProcessHandleCount, ReleaseMutex, WaitForSingleObject,
    };

    /// Ejecuta `test` en un hilo asociado a un escritorio propio e invisible,
    /// que nunca se llega a mostrar. El escritorio es una propiedad del hilo.
    pub fn in_hidden_desktop(name: &str, test: impl FnOnce(&dyn Fn()) + Send + 'static) {
        if is_secure() {
            return eprintln!("omitida: el equipo está bloqueado");
        }
        let name = HSTRING::from(format!("mirror-prueba-{name}-{}", std::process::id()));
        let run = move || {
            let flags = DESKTOP_CONTROL_FLAGS(0);
            let hidden = unsafe { CreateDesktopW(&name, None, None, flags, GENERIC_ALL.0, None) };
            let hidden = Desktop(hidden.expect("no se pudo crear un escritorio de prueba"));
            let hide = || unsafe { SetThreadDesktop(hidden.0) }.unwrap();
            hide();
            test(&hide);
        };
        std::thread::spawn(run).join().unwrap();
    }

    #[test]
    fn sigue_al_escritorio_a_la_vista() {
        in_hidden_desktop("seguir", |_| {
            assert_ne!(thread_desktop_name().unwrap(), "Default");

            assert!(follow_input_desktop().unwrap(), "debe cambiar de escritorio");
            assert_eq!(thread_desktop_name().unwrap(), "Default");
            assert!(!follow_input_desktop().unwrap(), "ya estaba en él");
        });
    }

    /// Si aquí se diera por seguro lo que no lo es, todas las pruebas que
    /// necesitan el escritorio se omitirían sin que nadie lo notara.
    #[test]
    fn el_escritorio_del_usuario_no_es_seguro() {
        let (mut info, mut size) = (windows::core::PWSTR::null(), 0);
        let flags = unsafe {
            let session = WTS_CURRENT_SESSION;
            WTSQuerySessionInformationW(None, session, WTSSessionInfoEx, &mut info, &mut size).unwrap();
            let flags = (*info.0.cast::<WTSINFOEXW>()).Data.WTSInfoExLevel1.SessionFlags;
            WTSFreeMemory(info.0.cast());
            flags as u32
        };
        match flags {
            WTS_SESSIONSTATE_UNLOCK => assert!(!is_secure()),
            WTS_SESSIONSTATE_LOCK => assert!(is_secure()),
            _ => eprintln!("omitida: Windows no sabe si la sesión está bloqueada"),
        }
    }

    #[test]
    fn seguir_muchas_veces_no_acumula_identificadores() {
        in_hidden_desktop("fugas", |hide| {
            const ROUNDS: u32 = 4000;
            let before = handle_count();
            for _ in 0..ROUNDS {
                hide();
                assert!(follow_input_desktop().unwrap());
            }
            // Holgura para lo que abran a la vez otras pruebas del mismo proceso.
            let leaked = handle_count().saturating_sub(before);
            assert!(leaked < ROUNDS / 2, "{leaked} identificadores sin cerrar");
        });
    }

    #[test]
    fn el_error_de_acceso_se_reconoce() {
        let denied = windows::core::Error::from(windows::Win32::Foundation::ERROR_ACCESS_DENIED);
        assert_eq!(os_error(denied).kind(), io::ErrorKind::PermissionDenied);
    }

    /// Turno que comparten las pruebas de todos los procesos.
    pub struct Turn(HANDLE);

    impl Turn {
        pub fn wait(name: PCWSTR) -> Self {
            unsafe {
                let mutex = CreateMutexW(None, false, name).unwrap();
                let result = WaitForSingleObject(mutex, 30_000);
                assert!(
                    result == WAIT_OBJECT_0 || result == WAIT_ABANDONED,
                    "otra prueba no suelta el turno"
                );
                Self(mutex)
            }
        }
    }

    impl Drop for Turn {
        fn drop(&mut self) {
            unsafe {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn handle_count() -> u32 {
        let mut count = 0;
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.unwrap();
        count
    }
}
