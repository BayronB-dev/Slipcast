//! Windows de verdad.
//!
//! Los cambios exigen ser administrador. Las consultas, no.

mod access;
pub(crate) mod files;
mod firewall;
mod process;
mod registry;
pub(crate) mod service;
mod shortcut;
#[cfg(test)]
mod tests;

use crate::life::Life;
use crate::names::{is_inside, Paths, ACTIVATOR, ACTIVATOR_ID, FOLDER, SERVICE, SHORTCUT};
use crate::shown::{self, Shown};
use crate::state::{Change, State};
use crate::system::{Data, OnFailure, Rule, Service, System, Value};
use access::Rights;
use mirror_proto::language::both;
use std::any::Any;
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::core::{s, w, Owned, BOOL, GUID, HSTRING, PWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, IsWellKnownSid, LookupPrivilegeValueW, TokenElevation,
    TokenUser, WinLocalSystemSid, LUID_AND_ATTRIBUTES, SE_BACKUP_NAME, SE_DEBUG_NAME, SE_PRIVILEGE_ENABLED,
    SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, SetDefaultDllDirectories, SetDllDirectoryW,
    LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE};
use windows::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemWindowsDirectoryW, IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_ARM64,
    OSVERSIONINFOW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_Public,
    FOLDERID_PublicDesktop, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY,
};

/// Cuánto se espera a que otro termine de cambiar algo: lo que tarda en irse quien acaba de fallar.
const TURN: Duration = Duration::from_secs(8);
/// Y al punto de encuentro: quien desinstala no tiene por qué notar que internet va lento.
const CLOUD_LIMIT: Duration = Duration::from_secs(10);

pub struct Windows {
    paths: Paths,
    program_rights: Rights,
    data_rights: Rights,
    registry: HKEY,
    elevated: bool,
    /// Procesos que no se cierran aunque su ejecutable esté en la carpeta de programa.
    spared: Vec<u32>,
    /// Este mismo ejecutable está en la carpeta de programa: Windows no lo deja borrar hasta que termine.
    inside: bool,
}

impl Windows {
    pub fn new() -> io::Result<Self> {
        let paths = known_paths()?;
        let inside = is_inside(&paths.program, &std::env::current_exe()?);
        let elevated = is_elevated()?;
        Ok(Self {
            paths,
            program_rights: access::PROGRAM,
            data_rights: access::DATA,
            registry: HKEY_LOCAL_MACHINE,
            elevated,
            spared: vec![std::process::id()],
            inside,
        })
    }

    /// No cierra ese proceso: es la ventana desde la que se pidió el trabajo.
    pub fn spare(&mut self, pid: u32) {
        self.spared.push(pid);
    }
}

/// Lo primero que debe hacer un proceso que corre como administrador: no cargar bibliotecas de la
/// carpeta desde la que se abrió, y no creer las variables de entorno, que el usuario puede cambiar
/// y de las que Windows saca las rutas de sus propias carpetas.
pub fn harden() -> io::Result<()> {
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32).plain()?;
        SetDllDirectoryW(w!("")).plain()?;
    }
    let system = system_dir()?;
    let windows = path_from(|buffer| unsafe { GetSystemWindowsDirectoryW(Some(buffer)) })?;
    let drive = windows.components().next().map(|drive| drive.as_os_str().to_owned()).unwrap_or_default();
    std::env::set_current_dir(&system)?;
    std::env::set_var("SystemDrive", drive);
    std::env::set_var("SystemRoot", &windows);
    std::env::set_var("windir", &windows);
    std::env::set_var("PATH", &system);
    let data = known_folder(&FOLDERID_ProgramData)?;
    std::env::set_var("ProgramData", &data);
    std::env::set_var("ALLUSERSPROFILE", &data);
    std::env::set_var("PUBLIC", known_folder(&FOLDERID_Public)?);
    Ok(())
}

fn known_paths() -> io::Result<Paths> {
    Ok(Paths {
        program: known_folder(&FOLDERID_ProgramFiles)?.join(FOLDER),
        data: known_folder(&FOLDERID_ProgramData)?.join(FOLDER),
        shortcut: known_folder(&FOLDERID_CommonPrograms)?.join(SHORTCUT),
        desktop: known_folder(&FOLDERID_PublicDesktop)?.join(SHORTCUT),
    })
}

/// Dónde va, aunque alguien la haya borrado: sin el escritorio de todos, el servicio tiene que arrancar igual.
fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).plain()?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as _));
        Ok(text.map_err(io::Error::other)?.into())
    }
}

/// `C:\Windows\System32`
pub fn system_dir() -> io::Result<PathBuf> {
    path_from(|buffer| unsafe { GetSystemDirectoryW(Some(buffer)) })
}

fn path_from(fill: impl FnOnce(&mut [u16]) -> u32) -> io::Result<PathBuf> {
    let mut buffer = [0u16; 260];
    let len = fill(&mut buffer) as usize;
    match buffer.get(..len) {
        Some(path) if len > 0 => Ok(String::from_utf16_lossy(path).into()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Si este proceso puede cambiar Windows: es de un administrador que dio permiso, o de SYSTEM, que no lo
/// necesita y del que Windows no siempre dice que esté elevado.
pub fn is_elevated() -> io::Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).plain()?;
        let token = Owned::new(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let size = size_of::<TOKEN_ELEVATION>() as u32;
        GetTokenInformation(*token, TokenElevation, Some(&mut elevation as *mut _ as _), size, &mut 0)
            .plain()?;
        // Detrás del dueño va su identificador, que ocupa como mucho 68 bytes.
        let mut owner = [0u64; 16];
        let size = size_of_val(&owner) as u32;
        GetTokenInformation(*token, TokenUser, Some(owner.as_mut_ptr() as _), size, &mut 0).plain()?;
        let owner = (*owner.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        Ok(elevation.TokenIsElevated != 0 || IsWellKnownSid(owner, WinLocalSystemSid).as_bool())
    }
}

/// El número de compilación de Windows. A diferencia de otras formas de preguntarlo, esta no miente a los
/// programas que no digan conocer la versión.
pub fn build() -> u32 {
    windows::core::link!("ntdll.dll" "system" fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32);
    let mut info =
        OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // Nunca falla.
    unsafe { RtlGetVersion(&mut info) };
    info.dwBuildNumber
}

/// Si el procesador es ARM. Windows en ARM también abre este programa, traducido, y solo lo dice si se le pregunta
/// así. La función se busca en marcha: a un Windows de antes de 2016 le falta, y si hiciera falta para cargar, este
/// programa no se abriría ni para decir que es demasiado viejo.
pub fn is_arm() -> bool {
    type Ask = unsafe extern "system" fn(HANDLE, *mut IMAGE_FILE_MACHINE, *mut IMAGE_FILE_MACHINE) -> BOOL;
    unsafe {
        let Ok(kernel) = GetModuleHandleW(w!("kernel32.dll")) else { return false };
        let Some(ask) = GetProcAddress(kernel, s!("IsWow64Process2")) else { return false };
        let ask = std::mem::transmute::<unsafe extern "system" fn() -> isize, Ask>(ask);
        let (mut own, mut native) = (IMAGE_FILE_MACHINE::default(), IMAGE_FILE_MACHINE::default());
        ask(GetCurrentProcess(), &mut own, &mut native).as_bool() && native == IMAGE_FILE_MACHINE_ARM64
    }
}

/// Con qué se apunta en Windows un texto que lleva `program`, para que cada cuenta lo lea en su idioma. Las versiones
/// anteriores a la 0.5.0 no llevan ninguno y se puede volver a ellas: entonces va escrito y en español, como lo ponían
/// ellas, porque en Servicios saldría un error en su lugar.
pub fn reference(program: &Path, text: &Shown) -> String {
    if carries(program, text.number) {
        format!("@{},-{}", program.display(), text.number)
    } else {
        let (spanish, _) = text.text;
        spanish.into()
    }
}

/// Si ese programa lleva un texto con ese número. Se mira en él y no con lo que usa el Explorador, que contestaría lo que
/// recuerda de otra versión.
fn carries(program: &Path, number: u16) -> bool {
    windows::core::link!("user32.dll" "system" fn LoadStringW(module: HMODULE, number: u32, text: PWSTR, len: i32) -> i32);
    let as_data = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
    unsafe {
        let Ok(module) = LoadLibraryExW(&HSTRING::from(program), None, as_data) else { return false };
        // Se suelta enseguida: mientras tanto, su carpeta no se podría mover.
        let module = Owned::new(module);
        let mut start = [0u16; 8];
        LoadStringW(*module, number.into(), PWSTR(start.as_mut_ptr()), start.len() as i32) > 0
    }
}

/// Un administrador puede cerrar programas de otras sesiones y mover carpetas cuyos permisos lo
/// excluyen, pero tiene que activarlo. Sin esto, otra cuenta podría impedir la instalación.
fn use_privileges() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token).is_err() {
            return;
        }
        let token = Owned::new(token);
        for name in [SE_DEBUG_NAME, SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let privilege = LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() };
            let mut wanted = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [privilege] };
            if LookupPrivilegeValueW(None, name, &mut wanted.Privileges[0].Luid).is_ok() {
                let _ = AdjustTokenPrivileges(*token, false, Some(&wanted), 0, None, None);
            }
        }
    }
}

/// Los errores de Windows con su número de siempre: `kind()` los reconoce y el mensaje dice 5, no -2147024891.
pub trait Plain<T> {
    fn plain(self) -> io::Result<T>;
}

impl<T> Plain<T> for windows::core::Result<T> {
    fn plain(self) -> io::Result<T> {
        self.map_err(|error| {
            let code = error.code().0;
            io::Error::from_raw_os_error(if code >> 16 == 0x8007_u16 as i16 as i32 {
                code & 0xFFFF
            } else {
                code
            })
        })
    }
}

/// Hace un trabajo con COM. Todos los objetos nacen y mueren dentro de `work`: uno que siguiera vivo
/// al cerrar COM usaría código que Windows ya descargó, y el programa se caería. `Send` impide
/// devolver uno, porque ninguno lo es.
fn with_com<T: Send>(work: impl FnOnce() -> windows::core::Result<T>) -> io::Result<T> {
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com =
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok());
    work().plain()
}

/// Cada cuánto se mira si la versión recién puesta ya dijo algo.
const LISTEN_EVERY: Duration = Duration::from_millis(250);

/// Espera a que quien acaba de arrancar diga en `file` que está bien. `running`: si sigue en marcha.
fn await_life(
    file: &Path,
    change: &Change,
    limit: Duration,
    running: impl Fn() -> io::Result<bool>,
) -> io::Result<()> {
    // Se cuentan las vueltas y no el reloj, que sigue corriendo mientras el PC duerme: con el inicio rápido de Windows,
    // quien lo apaga a mitad de un cambio lo encuentra al día siguiente justo donde estaba.
    let mut turns = limit.as_millis() / LISTEN_EVERY.as_millis();
    let mut last = both("no dijo nada", "it said nothing");
    loop {
        match Life::heard(file).map(|life| life.proves(change)) {
            Some(Ok(())) => return Ok(()),
            Some(Err(why)) => last = why,
            None => {}
        }
        if !running()? {
            let es = format!("se detuvo; antes, {last}");
            return Err(io::Error::other(both(es, format!("it stopped; before that, {last:+}"))));
        }
        if turns == 0 {
            return Err(io::Error::other(last));
        }
        turns -= 1;
        sleep(LISTEN_EVERY);
    }
}

/// Ejecuta algo sin ventana y sin entrada ni salida. Si tarda más de `limit`, lo termina.
fn run_for(order: &mut Command, limit: Duration) -> io::Result<()> {
    let order = order.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = order.creation_flags(CREATE_NO_WINDOW.0).spawn()?;
    let begun = Instant::now();
    loop {
        match child.try_wait()? {
            Some(ended) if ended.success() => return Ok(()),
            Some(ended) => return Err(io::Error::other(ended.to_string())),
            None if begun.elapsed() >= limit => {
                child.kill()?;
                child.wait()?;
                return Err(io::Error::other("tardaba demasiado"));
            }
            None => sleep(Duration::from_millis(50)),
        }
    }
}

impl Windows {
    /// Si se puede escribir ahí con permisos de administrador. Solo se duda del escritorio de todos: si falta, su
    /// carpeta la puede crear cualquiera.
    fn is_ours(&self, shortcut: &Path) -> io::Result<bool> {
        match shortcut.parent() {
            Some(folder) if shortcut == self.paths.desktop => {
                access::is_trusted(folder, &self.program_rights)
            }
            _ => Ok(true),
        }
    }
}

impl System for Windows {
    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn elevated(&self) -> bool {
        self.elevated
    }

    fn lock(&self) -> io::Result<Option<Box<dyn Any>>> {
        if self.elevated {
            use_privileges();
        }
        files::lock(&self.paths.lock(), TURN)
    }

    fn free_space(&self) -> io::Result<u64> {
        files::free_space(self.paths.program.parent().unwrap_or(&self.paths.program))
    }

    fn exists(&self, path: &Path) -> bool {
        path.symlink_metadata().is_ok()
    }

    fn is_empty(&self, dir: &Path) -> bool {
        dir.read_dir().is_ok_and(|mut entries| entries.next().is_none())
    }

    fn size(&self, path: &Path) -> Option<u64> {
        files::size(path)
    }

    fn create_program_dir(&self, dir: &Path) -> io::Result<()> {
        access::create_dir(dir, &self.program_rights)
    }

    fn write_file(&self, path: &Path, source: &mut dyn Read) -> io::Result<()> {
        files::write(path, source)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        files::rename(from, to)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        // Insistir con la carpeta donde está uno mismo no sirve de nada.
        files::remove(path, !(self.inside && path == self.paths.doomed()))
    }

    fn remove_at_boot(&self, dir: &Path) -> io::Result<()> {
        files::remove_at_boot(dir)
    }

    fn prepare_data_dir(&self) -> io::Result<()> {
        access::secure_dir(&self.paths.data, &self.data_rights)
    }

    fn put_helper(&self, host: &Path) -> io::Result<()> {
        let helper = self.paths.helper();
        if std::env::current_exe()?.as_os_str().eq_ignore_ascii_case(helper.as_os_str()) {
            return Ok(());
        }
        // Dentro de la carpeta de datos, así que hereda sus permisos.
        for dir in [self.paths.updates(), self.paths.change()] {
            if !dir.exists() {
                std::fs::create_dir(dir)?;
            }
        }
        files::remove(&helper, true)?;
        files::write(&helper, &mut std::fs::File::open(host)?)
    }

    fn recall(&self) -> State {
        State::load(&self.paths.state())
    }

    fn remember(&self, state: &State) -> io::Result<()> {
        state.save(&self.paths.state())
    }

    fn close_processes(&self, dir: &Path) -> io::Result<Vec<u32>> {
        process::close(dir, &self.spared)
    }

    fn service(&self) -> io::Result<Option<Service>> {
        service::query(SERVICE)
    }

    fn put_service(&self, command: &str) -> io::Result<()> {
        // El del sitio de siempre, aunque el servicio apuntado sea el rescate: esa copia dura lo que dura el cambio.
        service::put(SERVICE, command, &reference(&self.paths.host(), &shown::SERVICE))
    }

    fn on_failure(&self, what: OnFailure) -> io::Result<()> {
        let reaction = match what {
            OnFailure::Nothing => service::Reaction::nothing(),
            OnFailure::Restart => service::Reaction::restart(),
            OnFailure::GoBack => service::Reaction::go_back(self.paths.go_back_command()),
        };
        service::on_failure(SERVICE, &reaction)
    }

    fn start_service(&self) -> io::Result<()> {
        service::start(SERVICE)
    }

    fn await_life(&self, change: &Change, limit: Duration) -> io::Result<()> {
        // El servicio que se comprueba a sí mismo está en marcha. Si Windows dice que se está deteniendo es que
        // alguien se lo pidió, por ejemplo al apagar el PC, y no que haya fallado.
        let running = || if self.inside { Ok(true) } else { service::keeps_running(SERVICE) };
        await_life(&self.paths.life(), change, limit, running)
    }

    fn stop_service(&self) -> io::Result<()> {
        service::stop(SERVICE)
    }

    fn delete_service(&self) -> io::Result<()> {
        service::delete(SERVICE)
    }

    fn forget_cloud(&self, host: &Path) {
        let result = system_dir().and_then(|system| {
            let mut order = Command::new(host);
            order.arg("borrar-nube").arg("--datos").arg(&self.paths.data).current_dir(system);
            run_for(&mut order, CLOUD_LIMIT)
        });
        if let Err(error) = result {
            log::warn!("el punto de encuentro no olvidó a este PC: {error}");
        }
    }

    fn read_value(&self, value: Value) -> io::Result<Option<Data>> {
        registry::read(self.registry, value)
    }

    fn write_value(&self, value: Value, data: Option<&Data>) -> io::Result<()> {
        registry::write(self.registry, value, data)
    }

    fn remove_key(&self, key: &str) -> io::Result<()> {
        registry::remove_key(self.registry, key)
    }

    fn firewall_rules(&self) -> io::Result<Option<Vec<Rule>>> {
        firewall::rules()
    }

    fn add_firewall_rule(&self, rule: &Rule) -> io::Result<()> {
        firewall::add(rule)
    }

    fn remove_firewall_rules(&self, which: &dyn Fn(&Rule) -> bool) -> io::Result<()> {
        firewall::remove(which)
    }

    fn put_shortcut(&self, at: &Path) -> io::Result<()> {
        if !self.is_ours(at)? {
            return Err(io::Error::other(both(
                "la carpeta del escritorio la creó otra cuenta",
                "another account created the desktop folder",
            )));
        }
        let activator = self.read_value(ACTIVATOR)?.map(|_| ACTIVATOR_ID);
        let description = reference(&self.paths.host(), &shown::SHORTCUT);
        shortcut::write(at, &self.paths.app(), &description, activator)
    }

    fn remove_shortcut(&self, at: &Path) -> io::Result<()> {
        if !self.is_ours(at).unwrap_or(false) {
            return Ok(());
        }
        files::ignore_missing(std::fs::remove_file(at))
    }
}
