//! Abrir programas con más permisos que esta ventana, o con los normales del usuario.

use mirror_setup::windows::{system_dir, Plain};
use std::io;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::core::{w, Interface, Owned, BOOL, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevationType, TokenElevationTypeFull, TOKEN_ELEVATION_TYPE, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IDispatch, IServiceProvider, CLSCTX_LOCAL_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser,
    ShellExecuteExW, ShellWindows, CSIDL_DESKTOP, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetWindowThreadProcessId, IsWindowVisible, MessageBoxW, ASFW_ANY,
    IDOK, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OKCANCEL, MESSAGEBOX_STYLE,
    SHOW_WINDOW_CMD, SW_HIDE, SW_SHOWNORMAL,
};

/// Lo que se espera a que el Explorador conteste. Suele tardar unas centésimas; colgado, no contesta nunca.
const EXPLORER: Duration = Duration::from_secs(5);

pub enum NoPermission {
    /// El usuario respondió que no al aviso de Windows.
    Refused,
    Failed(io::Error),
}

pub struct Process(Owned<HANDLE>);

impl Process {
    /// El código con el que terminó, o `None` si sigue en marcha.
    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        unsafe {
            let ended = WaitForSingleObject(*self.0, 0) == WAIT_OBJECT_0;
            (ended && GetExitCodeProcess(*self.0, &mut code).is_ok()).then_some(code)
        }
    }
}

/// Abre este mismo ejecutable como administrador y sin ventana. No vuelve hasta que el usuario
/// responde al aviso de Windows, que se muestra delante de `window`.
pub fn as_admin(window: HWND, arguments: &str) -> Result<Process, NoPermission> {
    let exe = std::env::current_exe().map_err(NoPermission::Failed)?;
    hidden(window, w!("runas"), &exe, arguments)
}

/// Abre un programa sin ventana. El verbo `runas` pide permiso de administrador; `open`, no.
pub fn hidden(window: HWND, verb: PCWSTR, exe: &Path, arguments: &str) -> Result<Process, NoPermission> {
    let mut info = SHELLEXECUTEINFOW { hwnd: window, nShow: SW_HIDE.0, ..Default::default() };
    let result = system_dir().and_then(|directory| {
        let (exe, arguments, directory) =
            (HSTRING::from(exe), HSTRING::from(arguments), HSTRING::from(directory.as_path()));
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb;
        info.lpFile = PCWSTR(exe.as_ptr());
        info.lpParameters = PCWSTR(arguments.as_ptr());
        info.lpDirectory = PCWSTR(directory.as_ptr());
        shell_execute(&mut info)
    });
    match result {
        Ok(()) if !info.hProcess.is_invalid() => Ok(Process(unsafe { Owned::new(info.hProcess) })),
        Ok(()) => Err(NoPermission::Failed(io::Error::other("Windows no abrió el proceso"))),
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) => Err(NoPermission::Refused),
        Err(error) => Err(NoPermission::Failed(error)),
    }
}

fn shell_execute(info: &mut SHELLEXECUTEINFOW) -> io::Result<()> {
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask |= SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteExW(info).plain()
    }
}

/// Abre una página en el navegador del usuario.
pub fn page(address: &str) -> io::Result<()> {
    let address = HSTRING::from(address);
    let mut info = SHELLEXECUTEINFOW {
        lpVerb: w!("open"),
        lpFile: PCWSTR(address.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    shell_execute(&mut info)
}

/// Si este proceso corre con más permisos de los normales de su usuario, como tras elegir
/// "Ejecutar como administrador".
pub fn is_raised() -> io::Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).plain()?;
        let token = Owned::new(token);
        let mut kind = TOKEN_ELEVATION_TYPE::default();
        let size = size_of::<TOKEN_ELEVATION_TYPE>() as u32;
        GetTokenInformation(*token, TokenElevationType, Some(&mut kind as *mut _ as _), size, &mut 0)
            .plain()?;
        Ok(kind == TokenElevationTypeFull)
    }
}

/// Le pide al Explorador que abra un programa. Lo abre él y no este proceso, así que hereda sus permisos, que son
/// los normales del usuario. Falla si no hay escritorio o no contesta.
pub fn as_user(exe: &Path, arguments: &str, show: SHOW_WINDOW_CMD) -> io::Result<()> {
    let (sender, answer) = channel();
    let (exe, arguments) = (exe.to_owned(), arguments.to_owned());
    std::thread::spawn(move || sender.send(ask_explorer(&exe, &arguments, show)));
    answer.recv_timeout(EXPLORER).unwrap_or_else(|_| Err(io::Error::other("el escritorio no contesta")))
}

/// La vía que recomienda Microsoft: el objeto que maneja el escritorio, que vive en el Explorador, sabe abrir
/// cosas como si se hubieran pulsado en él.
fn ask_explorer(exe: &Path, arguments: &str, show: SHOW_WINDOW_CMD) -> io::Result<()> {
    let text = |value: &str| VARIANT::from(BSTR::from(value));
    let (program, directory) = (BSTR::from(exe.to_string_lossy().as_ref()), system_dir()?);
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok().plain()?;
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).plain()?;
        let place = VARIANT::from(CSIDL_DESKTOP as i32);
        let desktop = windows
            .FindWindowSW(&place, &VARIANT::default(), SWC_DESKTOP, &mut 0, SWFO_NEEDDISPATCH)
            .and_then(|desktop| desktop.cast::<IServiceProvider>())
            .and_then(|desktop| desktop.QueryService::<IShellBrowser>(&SID_STopLevelBrowser))
            .and_then(|browser| browser.QueryActiveShellView())
            .and_then(|view| view.GetItemObject::<IDispatch>(SVGIO_BACKGROUND))
            .and_then(|folder| folder.cast::<IShellFolderViewDual>())
            .and_then(|folder| folder.Application())
            .and_then(|shell| shell.cast::<IShellDispatch2>())
            .plain()?;
        let (arguments, directory) = (text(arguments), text(&directory.to_string_lossy()));
        // La ventana que se abra es de otro: sin esto, Windows podría dejarla detrás de las demás.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        desktop.ShellExecute(&program, &arguments, &directory, &text("open"), &VARIANT::from(show.0)).plain()
    }
}

/// Si ese proceso tiene ya alguna ventana a la vista.
pub fn has_window(pid: u32) -> bool {
    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        search.found = owner == search.pid && unsafe { IsWindowVisible(window) }.as_bool();
        // Se sigue mirando mientras no aparezca.
        (!search.found).into()
    }
    let mut search = Search { pid, found: false };
    // Que se corte antes de llegar al final también lo cuenta como un fallo.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
    search.found
}

/// Un aviso de Windows, para cuando ni siquiera se puede mostrar la ventana.
pub fn warn(text: &str) {
    dialog(text, MB_ICONWARNING);
}

pub fn tell(text: &str) {
    dialog(text, MB_ICONINFORMATION);
}

/// Lo mismo, con Aceptar y Cancelar. Devuelve si aceptó.
pub fn ask(text: &str) -> bool {
    dialog(text, MB_OKCANCEL | MB_ICONQUESTION)
}

fn dialog(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Slipcast"), style) == IDOK }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_setup::windows::is_elevated;
    use std::time::Instant;
    use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;

    #[test]
    fn sabe_si_corre_con_mas_permisos_de_los_normales() {
        assert!(!is_raised().unwrap() || is_elevated().unwrap());
    }

    #[test]
    fn distingue_quien_tiene_una_ventana_a_la_vista() {
        // El escritorio siempre tiene la barra de tareas; una prueba, nada.
        let mut desktop = 0;
        unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut desktop)) };
        assert!(has_window(desktop));
        assert!(!has_window(std::process::id()));
    }

    #[test]
    fn abre_con_los_permisos_del_escritorio() {
        let file = std::env::temp_dir().join(format!("mirror-escritorio-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let cmd = system_dir().unwrap().join("cmd.exe");
        // El grupo de administradores solo cuenta para un proceso elevado.
        let arguments = format!(
            "/d /c whoami.exe /groups > \"{0}.parte\" & move /y \"{0}.parte\" \"{0}\"",
            file.display()
        );
        as_user(&cmd, &arguments, SW_HIDE).unwrap();
        let begun = Instant::now();
        while !file.exists() {
            assert!(begun.elapsed() < Duration::from_secs(10), "no se abrió");
            std::thread::sleep(Duration::from_millis(50));
        }
        let groups = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        std::fs::remove_file(&file).unwrap();
        assert!(!groups.contains("S-1-16-12288"), "corre con integridad alta");
    }
}
