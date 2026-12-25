//! Apagar, reiniciar y suspender, siempre con un aviso que se puede cancelar, y bloquear.

use super::availability::StayAwake;
use super::supervisor::AgentPort;
use crate::win::{os_error, own, raw};
use mirror_proto::ipc::ToAgent;
use mirror_proto::signal::{FarewellReason, PowerAction};
use std::io;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{s, w, BOOL, PCWSTR};
use windows::Win32::Foundation::{ERROR_ENVVAR_NOT_FOUND, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, SE_SYSTEM_ENVIRONMENT_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Power::{IsPwrSuspendAllowed, SetSuspendState};
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::WindowsProgramming::{
    GetFirmwareEnvironmentVariableW, SetFirmwareEnvironmentVariableW,
};

/// Tiempo para arrepentirse, desde el PC o desde el celular.
pub const NOTICE_SECS: u8 = 10;
/// Lo que se espera a que la despedida salga por la red antes de apagar.
pub const FAREWELL: Duration = Duration::from_millis(1200);

/// Qué se le cuenta al celular al irse. Bloquear no es irse.
pub fn farewell(action: PowerAction) -> Option<FarewellReason> {
    match action {
        PowerAction::Shutdown => Some(FarewellReason::Shutdown),
        PowerAction::Restart => Some(FarewellReason::Restart),
        PowerAction::Suspend => Some(FarewellReason::Suspend),
        PowerAction::Lock => None,
    }
}

/// Una acción anunciada que todavía se puede cancelar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Countdown {
    pub action: PowerAction,
    pub force: bool,
    /// Un reinicio que abre el BIOS.
    pub firmware: bool,
    due: Instant,
    /// Segundos del próximo anuncio.
    next: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Quedan estos segundos.
    Announce(u8),
    Due,
}

impl Countdown {
    pub fn new(action: PowerAction, force: bool, firmware: bool, now: Instant) -> Self {
        let due = now + Duration::from_secs(NOTICE_SECS.into());
        Self { action, force, firmware, due, next: NOTICE_SECS }
    }

    pub fn deadline(&self) -> Instant {
        self.due - Duration::from_secs(self.next.into())
    }

    /// Lo que toca decir o hacer ya; `None` si aún no toca nada.
    pub fn poll(&mut self, now: Instant) -> Option<Tick> {
        if now >= self.due {
            return Some(Tick::Due);
        }
        if now < self.deadline() {
            return None;
        }
        // Tras un retraso solo vale el número actual.
        let left = (self.due - now).as_millis().div_ceil(1000) as u8;
        self.next = left - 1;
        Some(Tick::Announce(left))
    }

    /// Segundos que faltan, para quien se entera a mitad.
    pub fn seconds(&self, now: Instant) -> u8 {
        self.due.saturating_duration_since(now).as_millis().div_ceil(1000).max(1) as u8
    }
}

/// Quien ejecuta la acción cuando se acaba el plazo. No debe hacer esperar.
pub trait PowerControl {
    fn run(&self, action: PowerAction, force: bool);
    /// Que el próximo arranque abra el BIOS.
    fn open_firmware(&self);
    /// Ctrl+Alt+Supr.
    fn secure_attention(&self);
    /// Que Windows no suspenda solo este PC. Con `true` otra vez, se lo pide de nuevo.
    fn stay_awake(&mut self, yes: bool);
}

/// Para desarrollo y pruebas: solo lo anota.
pub struct NotedPower;

impl PowerControl for NotedPower {
    fn run(&self, action: PowerAction, force: bool) {
        log::info!("energía solo anotada: {action:?}{}", if force { " a la fuerza" } else { "" });
    }

    fn open_firmware(&self) {
        log::info!("abrir el BIOS solo anotado");
    }

    fn secure_attention(&self) {
        log::info!("Ctrl+Alt+Supr solo anotado");
    }

    fn stay_awake(&mut self, yes: bool) {
        log::info!("no dormirse solo, solo anotado: {yes}");
    }
}

/// El de verdad. Solo funciona desde el servicio.
pub struct WindowsPower {
    agent: AgentPort,
    awake: Option<StayAwake>,
}

impl WindowsPower {
    pub fn new(agent: AgentPort) -> Self {
        Self { agent, awake: None }
    }
}

impl PowerControl for WindowsPower {
    fn run(&self, action: PowerAction, force: bool) {
        // Lo que afecta a los programas abiertos se hace desde su sesión.
        if action != PowerAction::Suspend && self.agent.send(&ToAgent::Power { action, force }) {
            return;
        }
        // Suspender no vuelve hasta que el equipo despierta.
        let work = move || {
            let done = match action {
                PowerAction::Suspend => suspend(),
                PowerAction::Shutdown => shut_down_system(false),
                PowerAction::Restart => shut_down_system(true),
                PowerAction::Lock => Err(io::Error::other("no hay nadie en la sesión del usuario")),
            };
            if let Err(error) = done {
                log::error!("Windows no aceptó {action:?}: {error}");
            }
        };
        if let Err(error) = std::thread::Builder::new().name("energia".into()).spawn(work) {
            log::error!("no se pudo hacer {action:?}: {error}");
        }
    }

    fn open_firmware(&self) {
        if let Err(error) = ask_for_firmware() {
            log::error!("la placa no aceptó abrir el BIOS al volver: {error}");
        }
    }

    fn secure_attention(&self) {
        if let Err(error) = send_sas() {
            log::error!("no se pudo mandar Ctrl+Alt+Supr: {error}");
        }
    }

    fn stay_awake(&mut self, yes: bool) {
        let ask = || {
            let asked = StayAwake::begin();
            asked.inspect_err(|error| log::error!("Windows puede dormir solo este PC: {error}")).ok()
        };
        // La de antes se suelta cuando ya hay otra: en medio, Windows podría dormirse.
        self.awake = yes.then(ask).flatten();
    }
}

/// Windows solo lo acepta de un servicio, y si el instalador activó
/// `SoftwareSASGeneration`. No avisa si lo ignora.
fn send_sas() -> io::Result<()> {
    // Se carga al usarla: si faltara, el servicio no podría ni arrancar.
    unsafe {
        let library = LoadLibraryExW(w!("sas.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(os_error)?;
        let function = GetProcAddress(library, s!("SendSAS")).ok_or_else(io::Error::last_os_error)?;
        let send: unsafe extern "system" fn(BOOL) = std::mem::transmute(function);
        // Falso: quien lo pide es un servicio, no el usuario.
        send(false.into());
    }
    Ok(())
}

/// Windows permite suspender este equipo; muchos de escritorio lo tienen desactivado.
pub fn can_suspend() -> bool {
    unsafe { IsPwrSuspendAllowed() }
}

/// Las variables que la especificación UEFI reserva para lo que comparten Windows y la placa.
const UEFI: PCWSTR = w!("{8BE4DF61-93CA-11D2-AA0D-00E098032B8C}");
/// `EFI_OS_INDICATIONS_BOOT_TO_FW_UI`: al arrancar, abrir la configuración de la placa.
const BOOT_TO_FIRMWARE: u64 = 1;

/// La placa admite que Windows le pida abrir el BIOS al reiniciar. Los equipos que arrancan en
/// modo antiguo, no. Solo lo pueden saber SYSTEM y los administradores.
pub fn can_open_firmware() -> bool {
    // No cambia con el equipo encendido, y leer de la placa detiene un instante todo el PC.
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let supported = read_firmware(w!("OsIndicationsSupported"));
        supported.is_ok_and(|flags| flags & BOOT_TO_FIRMWARE != 0)
    })
}

/// Lo mismo que hace `shutdown /r /fw` antes de reiniciar.
fn ask_for_firmware() -> io::Result<()> {
    const NOTHING_YET: i32 = ERROR_ENVVAR_NOT_FOUND.0 as i32;
    let name = w!("OsIndications");
    let others = match read_firmware(name) {
        Err(error) if error.raw_os_error() == Some(NOTHING_YET) => 0,
        flags => flags?,
    };
    let flags = others | BOOT_TO_FIRMWARE;
    let (value, size) = ((&raw const flags).cast(), size_of_val(&flags) as u32);
    unsafe { SetFirmwareEnvironmentVariableW(name, UEFI, Some(value), size) }.map_err(os_error)
}

fn read_firmware(name: PCWSTR) -> io::Result<u64> {
    allow(SE_SYSTEM_ENVIRONMENT_NAME)?;
    let mut flags = 0u64;
    let (value, size) = ((&raw mut flags).cast(), size_of_val(&flags) as u32);
    match unsafe { GetFirmwareEnvironmentVariableW(name, UEFI, Some(value), size) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(flags),
    }
}

/// No vuelve hasta que el equipo despierta.
pub fn suspend() -> io::Result<()> {
    allow(SE_SHUTDOWN_NAME)?;
    // El último valor en falso conserva el encendido por red.
    if unsafe { SetSuspendState(false, false, false) } {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

const REASON: SHUTDOWN_REASON =
    SHUTDOWN_REASON(SHTDN_REASON_MAJOR_OTHER.0 | SHTDN_REASON_MINOR_OTHER.0 | SHTDN_REASON_FLAG_PLANNED.0);

/// Desde la sesión del usuario. Sin forzar, un programa con algo sin guardar puede
/// impedirlo, y se ve en la pantalla.
pub fn shut_down_session(restart: bool, force: bool) -> io::Result<()> {
    allow(SE_SHUTDOWN_NAME)?;
    let what = if restart { EWX_REBOOT } else { EWX_POWEROFF };
    let how = if force { EWX_FORCE } else { EWX_FORCEIFHUNG };
    unsafe { ExitWindowsEx(what | how, REASON) }.map_err(os_error)
}

/// Desde el servicio, cuando no hay nadie en la sesión del usuario que pueda hacerlo.
/// Windows exige entonces cerrar todo a la fuerza.
pub fn shut_down_system(restart: bool) -> io::Result<()> {
    allow(SE_SHUTDOWN_NAME)?;
    let what = if restart { SHUTDOWN_RESTART } else { SHUTDOWN_POWEROFF };
    let flags = what | SHUTDOWN_FORCE_OTHERS | SHUTDOWN_FORCE_SELF;
    match unsafe { InitiateShutdownW(PCWSTR::null(), PCWSTR::null(), 0, flags, REASON) } {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// SYSTEM y los administradores tienen el permiso, pero hay que activarlo.
fn allow(privilege: PCWSTR) -> io::Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)
            .map_err(os_error)?;
        let token = own(token);
        let mut luid = LUID::default();
        LookupPrivilegeValueW(None, privilege, &mut luid).map_err(os_error)?;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
        };
        AdjustTokenPrivileges(raw(&token), false, Some(&privileges), 0, None, None).map_err(os_error)?;
        // Que no falle no significa que lo haya concedido.
        match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(ERROR_NOT_ALL_ASSIGNED.0 as i32) => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Con tope: si no dejara de avisar, se llevaría toda la memoria.
    fn run(countdown: &mut Countdown, now: Instant) -> Vec<Tick> {
        std::iter::from_fn(|| countdown.poll(now).filter(|tick| *tick != Tick::Due)).take(20).collect()
    }

    #[test]
    fn avisa_cada_segundo_y_al_final_toca() {
        let start = Instant::now();
        let mut countdown = Countdown::new(PowerAction::Shutdown, false, false, start);
        let mut seen = Vec::new();
        let mut now = start;
        for _ in 0..100 {
            match countdown.poll(now) {
                Some(Tick::Due) => break,
                Some(Tick::Announce(left)) => seen.push(left),
                None => {
                    assert!(countdown.deadline() > now, "un plazo vencido haría girar el bucle");
                    now = countdown.deadline();
                }
            }
        }
        assert_eq!(seen, (1..=NOTICE_SECS).rev().collect::<Vec<_>>());
        assert_eq!(now - start, Duration::from_secs(10));
    }

    #[test]
    fn tras_un_retraso_solo_cuenta_lo_que_falta() {
        let start = Instant::now();
        let mut countdown = Countdown::new(PowerAction::Restart, true, false, start);
        assert_eq!(run(&mut countdown, start), [Tick::Announce(10)]);
        assert_eq!(run(&mut countdown, start + Duration::from_millis(6_500)), [Tick::Announce(4)]);
        assert_eq!(countdown.seconds(start + Duration::from_millis(6_500)), 4);
        assert_eq!(countdown.poll(start + Duration::from_secs(3600)), Some(Tick::Due));
    }

    /// Solo lee. Sin permisos de administrador no se puede saber, y entonces no se ofrece.
    #[test]
    fn se_pregunta_a_la_placa_si_puede_abrir_el_bios() {
        let supported = read_firmware(w!("OsIndicationsSupported"));
        let pending = read_firmware(w!("OsIndications"));
        println!("admite: {supported:?}; pendiente: {pending:?}");
        assert_eq!(can_open_firmware(), matches!(supported, Ok(flags) if flags & BOOT_TO_FIRMWARE != 0));
        let missing = read_firmware(w!("MirrorNoExiste")).unwrap_err();
        assert_ne!(missing.raw_os_error(), Some(0), "un fallo siempre dice cuál");
    }

    #[test]
    fn bloquear_no_es_despedirse() {
        assert_eq!(farewell(PowerAction::Lock), None);
        assert_eq!(farewell(PowerAction::Suspend), Some(FarewellReason::Suspend));
    }
}
