//! El servicio, a través del administrador de servicios de Windows.

use super::Plain;
use crate::system::Service;
use mirror_proto::language::both;
use std::ffi::c_void;
use std::io;
use std::sync::OnceLock;
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::core::{w, Error, Owned, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_REQUEST_TIMEOUT, NO_ERROR,
    WIN32_ERROR,
};
use windows::Win32::System::Registry::{RegFlushKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

const TICK: Duration = Duration::from_millis(100);
const START_LIMIT: Duration = Duration::from_secs(30);
/// Uno que se cae al arrancar suele hacerlo enseguida.
const PROVEN: Duration = Duration::from_secs(2);
/// Al detenerse avisa a los celulares conectados.
const STOP_LIMIT: Duration = Duration::from_secs(20);

type Handle = Owned<SC_HANDLE>;

fn is(error: &Error, code: WIN32_ERROR) -> bool {
    error.code() == code.to_hresult()
}

fn manager(access: u32) -> io::Result<Handle> {
    unsafe { Ok(Owned::new(OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access).plain()?)) }
}

fn open(name: &str, access: u32) -> io::Result<Option<Handle>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    match unsafe { OpenServiceW(*manager, &HSTRING::from(name), access) } {
        Ok(service) => Ok(Some(unsafe { Owned::new(service) })),
        Err(error) if is(&error, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        Err(error) => Err(error).plain(),
    }
}

fn status(service: &Handle) -> io::Result<SERVICE_STATUS_PROCESS> {
    let mut bytes = [0u8; size_of::<SERVICE_STATUS_PROCESS>()];
    unsafe {
        QueryServiceStatusEx(**service, SC_STATUS_PROCESS_INFO, Some(&mut bytes), &mut 0).plain()?;
        Ok(bytes.as_ptr().cast::<SERVICE_STATUS_PROCESS>().read_unaligned())
    }
}

pub fn is_running(name: &str) -> io::Result<bool> {
    match open(name, SERVICE_QUERY_STATUS)? {
        Some(service) => Ok(status(&service)?.dwCurrentState == SERVICE_RUNNING),
        None => Ok(false),
    }
}

/// Si sigue en marcha el servicio recién puesto, o vuelve a estarlo: [`keeps`].
pub fn keeps_running(name: &str) -> io::Result<bool> {
    match open(name, SERVICE_START | SERVICE_QUERY_STATUS)? {
        Some(service) => keeps(&status(&service)?, || unsafe { StartServiceW(*service, None) }),
        None => Ok(false),
    }
}

/// `false` si se cayó. Uno que se detuvo sin fallar es que alguien se lo pidió: se le arranca otra vez, y si es que
/// Windows se está apagando contesta con su error, `ERROR_SHUTDOWN_IN_PROGRESS`.
pub(super) fn keeps(
    now: &SERVICE_STATUS_PROCESS,
    start: impl FnMut() -> windows::core::Result<()>,
) -> io::Result<bool> {
    match now.dwCurrentState {
        SERVICE_STOPPED if now.dwWin32ExitCode == NO_ERROR.0 => insist_once(start).map(|()| true),
        state => Ok(state != SERVICE_STOPPED),
    }
}

pub fn query(name: &str) -> io::Result<Option<Service>> {
    let Some(service) = open(name, SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)? else { return Ok(None) };
    let mut needed = 0;
    if let Err(error) = unsafe { QueryServiceConfigW(*service, None, 0, &mut needed) } {
        if !is(&error, ERROR_INSUFFICIENT_BUFFER) {
            return Err(error).plain();
        }
    }
    // En unidades de 8 bytes para que la estructura quede alineada.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let command = unsafe {
        QueryServiceConfigW(*service, Some(config), needed, &mut needed).plain()?;
        (*config).lpBinaryPathName.to_string().map_err(io::Error::other)?
    };
    Ok(Some(Service { command, running: status(&service)?.dwCurrentState != SERVICE_STOPPED }))
}

/// Crea el servicio o corrige el que haya. Qué hacer si se cae se dice aparte, con [`on_failure`]. `description`: la
/// ven todas las cuentas, así que es lo que diga [`super::reference`].
pub fn put(name: &str, command: &str, description: &str) -> io::Result<()> {
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let key = name;
    let (name, command) = (HSTRING::from(name), HSTRING::from(command));
    let deadline = Instant::now() + Duration::from_secs(5);
    let service = loop {
        match create_or_change(&manager, &name, &command) {
            Ok(service) => break service,
            Err(error) if is(&error, ERROR_SERVICE_MARKED_FOR_DELETE) => {
                if Instant::now() > deadline {
                    return Err(io::Error::other(both(
                        "Windows aún está borrando el servicio anterior: cierra la ventana Servicios o reinicia",
                        "Windows is still deleting the previous service: close the Services window or restart",
                    )));
                }
                sleep(TICK);
            }
            Err(error) => return Err(error).plain(),
        }
    };
    let mut text: Vec<u16> = description.encode_utf16().chain([0]).collect();
    let description = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(text.as_mut_ptr()) };
    configure(&service, SERVICE_CONFIG_DESCRIPTION, &description)?;
    flush(key)
}

/// Windows guarda el registro en el disco cuando le conviene, segundos después. Mover carpetas sí es inmediato:
/// sin esto, un corte de luz podría dejar apuntado un servicio que ya no está donde dice.
fn flush(name: &str) -> io::Result<()> {
    let key = HSTRING::from(format!(r"SYSTEM\CurrentControlSet\Services\{name}"));
    unsafe {
        let mut opened = HKEY::default();
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, &key, None, KEY_READ, &mut opened).ok().plain()?;
        let opened = Owned::new(opened);
        RegFlushKey(*opened).ok().plain()
    }
}

fn create_or_change(manager: &Handle, name: &HSTRING, command: &HSTRING) -> windows::core::Result<Handle> {
    let access = SERVICE_CHANGE_CONFIG;
    let (own, auto, normal) = (SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL);
    let (none, system, no_password) = (PCWSTR::null(), w!("LocalSystem"), w!(""));
    unsafe {
        match OpenServiceW(**manager, name, access) {
            Ok(service) => {
                let service = Owned::new(service);
                ChangeServiceConfigW(
                    *service,
                    own,
                    auto,
                    normal,
                    command,
                    none,
                    None,
                    none,
                    system,
                    no_password,
                    name,
                )?;
                Ok(service)
            }
            Err(error) if is(&error, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(Owned::new(CreateServiceW(
                **manager,
                name,
                name,
                access,
                own,
                auto,
                normal,
                command,
                none,
                None,
                none,
                system,
                no_password,
            )?)),
            Err(error) => Err(error),
        }
    }
}

fn configure<T>(service: &Handle, what: SERVICE_CONFIG, value: &T) -> io::Result<()> {
    unsafe { ChangeServiceConfig2W(**service, what, Some(value as *const T as _)) }.plain()
}

/// Lo que se le pide a Windows para cuando el servicio se caiga: qué hace la primera vez, la segunda y las
/// demás, con qué orden, y al cuánto tiempo sin caídas vuelve a empezar la cuenta.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reaction {
    /// Milisegundos hasta volver a arrancarlo; sin ellos, se ejecuta `command`.
    pub steps: Vec<Option<u32>>,
    pub command: String,
    pub calm_secs: u32,
}

impl Reaction {
    pub fn nothing() -> Self {
        Self { steps: Vec::new(), command: String::new(), calm_secs: 24 * 60 * 60 }
    }

    pub fn restart() -> Self {
        Self { steps: vec![Some(1000), Some(5000), Some(30_000)], ..Self::nothing() }
    }

    /// Las primeras esperan más que de costumbre: si la versión recién puesta se cae mientras se prueba, da
    /// tiempo a deshacer el cambio antes de que Windows la vuelva a arrancar.
    pub fn go_back(command: String) -> Self {
        Self { steps: vec![Some(5000), Some(5000), None], command, calm_secs: 10 * 60 }
    }
}

/// Qué hace Windows, desde ya, si el servicio se cae.
pub(super) fn on_failure(name: &str, reaction: &Reaction) -> io::Result<()> {
    // Sin permiso para arrancarlo, Windows no acepta que se le pida.
    let service = open(name, SERVICE_CHANGE_CONFIG | SERVICE_START)?
        .ok_or_else(|| io::Error::from_raw_os_error(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32))?;
    react(&service, reaction)?;
    flush(name)
}

fn react(service: &Handle, reaction: &Reaction) -> io::Result<()> {
    let action = |step: &Option<u32>| match step {
        Some(delay) => SC_ACTION { Type: SC_ACTION_RESTART, Delay: *delay },
        None => SC_ACTION { Type: SC_ACTION_RUN_COMMAND, Delay: 0 },
    };
    let mut actions = Vec::with_capacity(3);
    actions.extend(reaction.steps.iter().map(action));
    // Vacía borra la que hubiera.
    let mut command: Vec<u16> = reaction.command.encode_utf16().chain([0]).collect();
    let asked = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: reaction.calm_secs,
        lpRebootMsg: PWSTR::null(),
        lpCommand: PWSTR(command.as_mut_ptr()),
        cActions: actions.len() as u32,
        // Aunque no haya ninguna no puede ser nulo: querría decir que se queden las de antes.
        lpsaActions: actions.as_mut_ptr(),
    };
    configure(service, SERVICE_CONFIG_FAILURE_ACTIONS, &asked)?;
    // También cuando termina por su cuenta con un error, no solo cuando se rompe.
    let any_error =
        SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: (!actions.is_empty()).into() };
    configure(service, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, &any_error)
}

/// Lo arranca y vuelve cuando lleva un momento en marcha.
pub fn start(name: &str) -> io::Result<()> {
    let missing = || io::Error::other(both("el servicio no está registrado", "the service isn't registered"));
    let service = open(name, SERVICE_START | SERVICE_QUERY_STATUS)?.ok_or_else(missing)?;
    insist_once(|| unsafe { StartServiceW(*service, None) })?;
    prove(&service)
}

/// Que ya esté en marcha no es un fallo.
pub(super) fn insist_once(mut start: impl FnMut() -> windows::core::Result<()>) -> io::Result<()> {
    let mut result = start();
    // Tardó más de 30 segundos en presentarse. Suele ser un antivirus que revisa un programa que no conocía: la
    // segunda vez ya lo conoce.
    if result.as_ref().is_err_and(|error| is(error, ERROR_SERVICE_REQUEST_TIMEOUT)) {
        log::warn!("el servicio no se presentó a tiempo: se intenta otra vez");
        result = start();
    }
    match result {
        Err(error) if is(&error, ERROR_SERVICE_ALREADY_RUNNING) => Ok(()),
        other => other.plain(),
    }
}

fn prove(service: &Handle) -> io::Result<()> {
    let begun = Instant::now();
    let mut running_since = None;
    loop {
        let now = status(service)?;
        if now.dwCurrentState != SERVICE_RUNNING {
            running_since = None;
        } else if running_since.get_or_insert_with(Instant::now).elapsed() >= PROVEN {
            return Ok(());
        }
        if !keeps(&now, || unsafe { StartServiceW(**service, None) })? {
            let code = match now.dwServiceSpecificExitCode {
                0 => now.dwWin32ExitCode,
                specific => specific,
            };
            return Err(io::Error::other(both(
                format!("se detuvo al arrancar, código {code}"),
                format!("it stopped while starting, code {code}"),
            )));
        }
        if begun.elapsed() > START_LIMIT {
            return Err(io::Error::other(both("tarda demasiado en arrancar", "it takes too long to start")));
        }
        sleep(TICK);
    }
}

pub fn stop(name: &str) -> io::Result<()> {
    let access = SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS | SERVICE_CHANGE_CONFIG;
    let Some(service) = open(name, access)? else { return Ok(()) };
    react(&service, &Reaction::nothing())?;
    // Se abre antes de detenerlo: después su número puede ser de otro proceso.
    let process = match status(&service)?.dwProcessId {
        0 => None,
        pid => unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) }.ok(),
    };
    let process = process.map(|process| unsafe { Owned::new(process) });
    let begun = Instant::now();
    loop {
        match status(&service)?.dwCurrentState {
            SERVICE_STOPPED => break,
            // Mientras arranca no acepta la orden, así que se repite.
            SERVICE_RUNNING | SERVICE_PAUSED => unsafe {
                let _ = ControlService(*service, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default());
            },
            _ => {}
        }
        if begun.elapsed() > STOP_LIMIT + Duration::from_secs(5) {
            return Err(io::Error::other(both("no responde", "it isn't responding")));
        }
        if let (true, Some(process)) = (begun.elapsed() > STOP_LIMIT, &process) {
            let _ = unsafe { TerminateProcess(**process, 1) };
        }
        sleep(TICK);
    }
    if let Some(process) = process {
        unsafe { WaitForSingleObject(*process, 5000) };
    }
    Ok(())
}

pub fn delete(name: &str) -> io::Result<()> {
    // El permiso DELETE es genérico y no tiene nombre entre los de los servicios.
    const DELETE: u32 = 0x0001_0000;
    match open(name, DELETE)? {
        Some(service) => unsafe { DeleteService(*service) }.plain(),
        None => Ok(()),
    }
}

/// Se presenta ante Windows como el servicio `name`, hace `work` y termina el proceso con un fallo, sin decir
/// que se detuvo: para Windows se cayó, y hace lo que se le haya pedido para ese caso. Solo vuelve si no lo
/// arrancó Windows.
pub fn work_and_fall(name: &str, work: fn()) -> io::Result<()> {
    static JOB: OnceLock<(HSTRING, fn())> = OnceLock::new();

    unsafe extern "system" fn main(_count: u32, _arguments: *mut PWSTR) {
        let Some((name, work)) = JOB.get() else { return };
        // Con esto Windows da el arranque por bueno y no espera. Si falla, el trabajo hace falta igual.
        if let Ok(status) = unsafe { RegisterServiceCtrlHandlerExW(name, Some(heed), None) } {
            let running = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: SERVICE_RUNNING,
                ..Default::default()
            };
            let _ = unsafe { SetServiceStatus(status, &running) };
        }
        work();
        log::logger().flush();
        std::process::exit(1);
    }

    unsafe extern "system" fn heed(control: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
        if control == SERVICE_CONTROL_INTERROGATE {
            NO_ERROR.0
        } else {
            ERROR_CALL_NOT_IMPLEMENTED.0
        }
    }

    let (name, _) = JOB.get_or_init(|| (HSTRING::from(name), work));
    let ours =
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_ptr().cast_mut()), lpServiceProc: Some(main) };
    let table = [ours, SERVICE_TABLE_ENTRYW::default()];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.plain()
}
