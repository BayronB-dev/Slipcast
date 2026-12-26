//! Sesiones de Windows y procesos que corren en ellas.

use crate::win::{is_system, os_error, own, raw, text, token_user_sid, wait_any};
use mirror_setup::windows::system_dir;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, IsWellKnownSid, SecurityImpersonation, SetTokenInformation,
    TokenGroups, TokenLinkedToken, TokenPrimary, TokenSessionId, WinBuiltinAdministratorsSid,
    SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_GROUPS, TOKEN_LINKED_TOKEN, TOKEN_QUERY,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::*;

/// Sesión que se ve en la pantalla del equipo. `None` mientras Windows cambia de una a otra.
pub fn active_session() -> Option<u32> {
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    (session != u32::MAX).then_some(session)
}

pub fn session_of(pid: u32) -> io::Result<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session) }.map_err(os_error)?;
    Ok(session)
}

/// Si alguien está usando esa sesión ahora mismo, en el equipo o por escritorio remoto.
pub fn is_active(session: u32) -> bool {
    query(session, WTSConnectState, |state: &WTS_CONNECTSTATE_CLASS| *state == WTSActive).unwrap_or(false)
}

/// Si hay un usuario con la sesión iniciada y si está bloqueada.
pub fn user_and_lock(session: u32) -> (bool, bool) {
    query(session, WTSSessionInfoEx, |info: &WTSINFOEXW| {
        let info = unsafe { &info.Data.WTSInfoExLevel1 };
        (info.UserName[0] != 0, info.SessionFlags == WTS_SESSIONSTATE_LOCK as i32)
    })
    .unwrap_or_default()
}

/// La cuenta con la que se inició esa sesión.
pub fn user_name(session: u32) -> Option<String> {
    let (mut buffer, mut size) = (PWSTR::null(), 0);
    unsafe {
        WTSQuerySessionInformationW(None, session, WTSUserName, &mut buffer, &mut size).ok()?;
        let name = text(PCWSTR(buffer.0));
        WTSFreeMemory(buffer.0.cast());
        Some(name).filter(|name| !name.is_empty())
    }
}

/// Si quien inició esa sesión es administrador de este PC, aunque ahora no use ese permiso. Si Windows no lo dice, es
/// que no.
pub fn is_admin(session: u32) -> bool {
    let token = if !is_system() && session_of(std::process::id()).is_ok_and(|own| own == session) {
        // La consola de desarrollo no puede ver la cuenta de una sesión, pero la suya es la de quien la abrió.
        own_token()
    } else {
        person_of(session)
    };
    let admin = token.and_then(|token| Ok(names_administrators(&token)? || can_become_one(&token)));
    admin.unwrap_or_else(|error| {
        log::warn!("no se sabe si la cuenta de la sesión {session} es de administrador: {error}");
        false
    })
}

/// El permiso de la persona que inició esa sesión. Solo lo consigue SYSTEM, y falla si ahí ya no hay nadie.
pub fn person_of(session: u32) -> io::Result<OwnedHandle> {
    let mut token = HANDLE::default();
    unsafe { WTSQueryUserToken(session, &mut token) }.map(|()| own(token)).map_err(os_error)
}

fn own_token() -> io::Result<OwnedHandle> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) }
        .map(|()| own(token))
        .map_err(os_error)
}

/// Si el grupo de administradores está en ese permiso, valga o no. Al de un administrador, Windows se lo deja solo
/// para negarle cosas hasta que acepta un aviso, y por eso no basta con preguntar si pertenece a él. El de una cuenta
/// corriente no lo nombra.
fn names_administrators(token: &OwnedHandle) -> io::Result<bool> {
    let mut size = 0;
    unsafe {
        // Sin sitio donde escribir, solo dice cuánto hace falta.
        let _ = GetTokenInformation(raw(token), TokenGroups, None, 0, &mut size);
        // Alineado como pide la estructura.
        let mut buffer = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
        let groups = buffer.as_mut_ptr().cast::<TOKEN_GROUPS>();
        GetTokenInformation(raw(token), TokenGroups, Some(groups.cast()), size, &mut size)
            .map_err(os_error)?;
        let first = (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>();
        let all = std::slice::from_raw_parts(first, (*groups).GroupCount as usize);
        Ok(all.iter().any(|group| IsWellKnownSid(group.Sid, WinBuiltinAdministratorsSid).as_bool()))
    }
}

/// Si, al aceptar un aviso, Windows le daría a ese permiso el de un administrador. Con la protección de administrador de
/// Windows 11 el completo es de otra cuenta, y Microsoft no dice si el corriente sigue nombrando al grupo. El de una
/// cuenta corriente no tiene otro detrás.
fn can_become_one(token: &OwnedHandle) -> bool {
    let mut full = TOKEN_LINKED_TOKEN::default();
    let size = size_of_val(&full) as u32;
    let asked = unsafe {
        GetTokenInformation(raw(token), TokenLinkedToken, Some((&raw mut full).cast()), size, &mut 0)
    };
    asked.is_ok() && names_administrators(&own(full.LinkedToken)).unwrap_or(false)
}

fn query<T, R>(session: u32, what: WTS_INFO_CLASS, read: impl FnOnce(&T) -> R) -> Option<R> {
    let (mut buffer, mut size) = (PWSTR::null(), 0);
    unsafe {
        WTSQuerySessionInformationW(None, session, what, &mut buffer, &mut size).ok()?;
        let fits = size as usize >= size_of::<T>() && !buffer.is_null();
        // Windows lo reserva alineado para cualquiera de sus estructuras.
        let result = fits.then(|| read(&*buffer.0.cast::<T>()));
        WTSFreeMemory(buffer.0.cast());
        result
    }
}

/// Un proceso ajeno, del que solo se quiere saber quién es.
pub struct Stranger(OwnedHandle);

impl Stranger {
    pub fn open(pid: u32) -> io::Result<Self> {
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map(|process| Self(own(process)))
            .map_err(os_error)
    }

    pub fn path(&self) -> io::Result<PathBuf> {
        let mut path = vec![0u16; 1024];
        let mut size = path.len() as u32;
        let target = PWSTR(path.as_mut_ptr());
        unsafe { QueryFullProcessImageNameW(raw(&self.0), PROCESS_NAME_WIN32, target, &mut size) }
            .map_err(os_error)?;
        Ok(PathBuf::from(unsafe { text(PCWSTR(path.as_ptr())) }))
    }

    pub fn user_sid(&self) -> io::Result<String> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(raw(&self.0), TOKEN_QUERY, &mut token) }.map_err(os_error)?;
        token_user_sid(&own(token))
    }
}

/// Un proceso lanzado por este. Al soltarlo, termina; y también si este cae de golpe.
pub struct Child {
    pub pid: u32,
    process: OwnedHandle,
    /// Al cerrarse termina con todo lo que haya dentro.
    _job: Option<OwnedHandle>,
}

impl Drop for Child {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Child {
    /// Con `session`, en el escritorio de esa sesión y con los permisos de SYSTEM, que
    /// solo SYSTEM puede dar. Sin ella, igual que este proceso.
    pub fn launch(exe: &Path, args: &[String], session: Option<u32>) -> io::Result<Self> {
        let token = session.map(system_token).transpose()?;
        // Nace en pausa: no debe hacer nada antes de estar atado a este proceso.
        let Created { process, thread, pid } =
            create(exe, args, token.as_ref(), None, None, CREATE_SUSPENDED)?;
        let tied = job().and_then(|job| {
            unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) }.map_err(os_error).map(|()| job)
        });
        // Es una red de seguridad: sin ella, el proceso termina igual al quedarse sin
        // tubería. No vale la pena dejar al usuario sin imagen por esto.
        let _job =
            tied.inspect_err(|error| log::warn!("el proceso lanzado no queda atado a este: {error}")).ok();
        unsafe { ResumeThread(raw(&thread)) };
        Ok(Self { pid, process, _job })
    }

    /// Se enciende cuando termina.
    pub fn handle(&self) -> HANDLE {
        raw(&self.process)
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        wait_any(&[self.handle()], Some(timeout)).is_some()
    }

    pub fn kill(&self) {
        let _ = unsafe { TerminateProcess(self.handle(), 1) };
    }
}

/// Ejecuta un programa que no depende de este: sigue en marcha aunque este proceso termine. Vuelve cuando acaba,
/// con su código. Trabaja desde `System32`, para no retener ninguna carpeta de Slipcast.
pub fn run_apart(exe: &Path, args: &[String]) -> io::Result<u32> {
    let created = create(exe, args, None, None, Some(&system_dir()?), PROCESS_CREATION_FLAGS(0))?;
    wait_any(&[raw(&created.process)], None);
    let mut code = 0;
    unsafe { GetExitCodeProcess(raw(&created.process), &mut code) }.map_err(os_error)?;
    Ok(code)
}

/// Abre un programa en esa sesión con los permisos, el escritorio y las carpetas de la persona que la inició.
/// Solo lo puede hacer SYSTEM. Falla si ahí ya no hay nadie.
pub fn open_for_person(session: u32, exe: &Path, args: &[String]) -> io::Result<()> {
    open_as(&person_of(session)?, exe, args).map(drop)
}

fn open_as(person: &OwnedHandle, exe: &Path, args: &[String]) -> io::Result<OwnedHandle> {
    let environment = Environment::of(person)?;
    let folder = system_dir()?;
    let flags = PROCESS_CREATION_FLAGS(0);
    Ok(create(exe, args, Some(person), Some(&environment), Some(&folder), flags)?.process)
}

/// Las variables de entorno que tendría una persona al iniciar sesión. Con las de SYSTEM, sus programas
/// guardarían sus cosas en las carpetas de Windows.
struct Environment(*mut c_void);

impl Environment {
    fn of(person: &OwnedHandle) -> io::Result<Self> {
        let mut block = std::ptr::null_mut();
        unsafe { CreateEnvironmentBlock(&mut block, Some(raw(person)), false) }.map_err(os_error)?;
        Ok(Self(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        let _ = unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

struct Created {
    process: OwnedHandle,
    thread: OwnedHandle,
    pid: u32,
}

/// Con `token`, en el escritorio de su sesión y con sus permisos; sin él, con los de este proceso. No hereda nada de
/// lo que este tenga abierto.
fn create(
    exe: &Path,
    args: &[String],
    token: Option<&OwnedHandle>,
    environment: Option<&Environment>,
    folder: Option<&Path>,
    flags: PROCESS_CREATION_FLAGS,
) -> io::Result<Created> {
    let mut line: Vec<u16> = command_line(exe, args).encode_utf16().chain([0]).collect();
    let (line, exe) = (Some(PWSTR(line.as_mut_ptr())), HSTRING::from(exe));
    let folder = folder.map(HSTRING::from);
    let folder = folder.as_ref().map_or(PCWSTR::null(), |folder| PCWSTR(folder.as_ptr()));
    let environment = environment.map(|environment| environment.0.cast_const());
    let flags = flags | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
    let mut startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        match token {
            Some(token) => {
                startup.lpDesktop = PWSTR(w!("winsta0\\default").0.cast_mut());
                let token = Some(raw(token));
                CreateProcessAsUserW(
                    token,
                    &exe,
                    line,
                    None,
                    None,
                    false,
                    flags,
                    environment,
                    folder,
                    &startup,
                    &mut info,
                )
            }
            None => {
                CreateProcessW(&exe, line, None, None, false, flags, environment, folder, &startup, &mut info)
            }
        }
        .map_err(os_error)?;
        Ok(Created { process: own(info.hProcess), thread: own(info.hThread), pid: info.dwProcessId })
    }
}

fn job() -> io::Result<OwnedHandle> {
    unsafe {
        let job = own(CreateJobObjectW(None, None).map_err(os_error)?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // Sin ventanas de «dejó de funcionar»: hay que relanzarlo enseguida.
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        let size = size_of_val(&limits) as u32;
        let limits = (&raw const limits).cast();
        SetInformationJobObject(raw(&job), JobObjectExtendedLimitInformation, limits, size)
            .map_err(os_error)?;
        Ok(job)
    }
}

/// Copia del permiso de este proceso, que debe ser SYSTEM, para otra sesión.
fn system_token(session: u32) -> io::Result<OwnedHandle> {
    unsafe {
        let token = own_token()?;
        let access = TOKEN_ASSIGN_PRIMARY
            | TOKEN_DUPLICATE
            | TOKEN_QUERY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        let mut copy = HANDLE::default();
        DuplicateTokenEx(raw(&token), access, None, SecurityImpersonation, TokenPrimary, &mut copy)
            .map_err(os_error)?;
        let copy = own(copy);
        let size = size_of_val(&session) as u32;
        SetTokenInformation(raw(&copy), TokenSessionId, (&raw const session).cast(), size)
            .map_err(os_error)?;
        Ok(copy)
    }
}

/// Une los argumentos con las reglas con las que Windows los vuelve a separar.
fn command_line(exe: &Path, args: &[String]) -> String {
    let mut line = format!("\"{}\"", exe.display());
    for arg in args {
        line.push(' ');
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => slashes += 1,
                // Las barras solo hay que doblarlas delante de una comilla.
                '"' => line.push_str(&"\\".repeat(slashes + 1)),
                _ => {}
            }
            slashes = if c == '\\' { slashes } else { 0 };
            line.push(c);
        }
        line.push_str(&"\\".repeat(slashes));
        line.push('"');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::BOOL;
    use windows::Win32::Security::{
        CheckTokenMembership, CreateRestrictedToken, CreateWellKnownSid, ImpersonateAnonymousToken,
        SecurityIdentification, TokenImpersonation, CREATE_RESTRICTED_TOKEN_FLAGS, PSID,
    };

    #[test]
    fn los_argumentos_llegan_como_se_mandaron() {
        windows::core::link!("shell32.dll" "system" fn CommandLineToArgvW(line: PCWSTR, count: *mut i32) -> *mut PWSTR);
        let args = [r"\\.\pipe\x", "", "con espacio", r"C:\una carpeta\", r#"di "hola"\"#, r"a\\b", "ñ"];
        let args = args.map(str::to_owned);
        let line = command_line(Path::new(r"C:\Archivos de programa\Slipcast\x.exe"), &args);
        let mut count = 0;
        let parsed = unsafe {
            let parsed = CommandLineToArgvW(PCWSTR(HSTRING::from(line.as_str()).as_ptr()), &mut count);
            let parsed = std::slice::from_raw_parts(parsed, count as usize);
            parsed.iter().map(|arg| text(PCWSTR(arg.0))).collect::<Vec<_>>()
        };
        assert_eq!(parsed[0], r"C:\Archivos de programa\Slipcast\x.exe");
        assert_eq!(parsed[1..], args, "{line}");
    }

    #[test]
    fn el_hijo_muere_con_quien_lo_lanzo() {
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        // Espera un minuto sin hacer nada.
        let args = ["-n", "60", "127.0.0.1"].map(str::to_owned);
        let child = Child::launch(&system.join("ping.exe"), &args, None).unwrap();
        assert!(!child.wait(Duration::from_millis(200)), "debe seguir en marcha");
        let watcher = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, child.pid) }.map(own).unwrap();
        let stranger = Stranger::open(child.pid).unwrap();
        assert_eq!(stranger.path().unwrap().file_name().unwrap().to_ascii_lowercase(), "ping.exe");
        assert_eq!(stranger.user_sid().unwrap(), crate::win::current_user_sid().unwrap());
        drop(child);
        assert!(wait_any(&[raw(&watcher)], Some(Duration::from_secs(5))).is_some(), "quedó huérfano");
    }

    /// Lo que una orden de la consola de Windows deja escrito en un archivo, que se borra después.
    fn written(name: &str, order: &str, run: impl FnOnce(&Path, &[String])) -> String {
        let file = std::env::temp_dir().join(format!("mirror-{name}-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let order = order.replace("ARCHIVO", &file.to_string_lossy());
        run(&system_dir().unwrap().join("cmd.exe"), &["/d".into(), "/c".into(), order]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !std::fs::read_to_string(&file).is_ok_and(|text| text.contains("fin")) {
            assert!(std::time::Instant::now() < deadline, "no escribió nada");
            std::thread::sleep(Duration::from_millis(50));
        }
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        text
    }

    fn in_system32(text: &str) -> bool {
        let system = system_dir().unwrap();
        text.lines().any(|line| line.trim().eq_ignore_ascii_case(&system.to_string_lossy()))
    }

    #[test]
    fn se_espera_a_lo_lanzado_aparte_y_se_sabe_como_acabo() {
        let text = written("aparte", "(cd & echo fin) > ARCHIVO & exit 7", |exe, args| {
            assert_eq!(run_apart(exe, args).unwrap(), 7);
        });
        assert!(in_system32(&text), "{text}");
        assert!(run_apart(Path::new(r"Z:\no existe\x.exe"), &[]).is_err());
    }

    /// Lo primero que hace quien cambia la versión es parar este servicio.
    #[test]
    fn lo_lanzado_aparte_sigue_cuando_muere_quien_lo_lanzo() {
        use std::os::windows::process::CommandExt;
        written("sobrevive", "ping -n 3 127.0.0.1 >nul & echo fin> ARCHIVO", |exe, args| {
            let mut launcher = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "service::launch::tests::lanza_algo_aparte_y_espera", "--ignored"])
                .env("LANZAR", serde_json::to_string(&(exe, args)).unwrap())
                .stdout(std::process::Stdio::piped())
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(700));
            assert!(launcher.try_wait().unwrap().is_none(), "tenía que estar esperando");
            launcher.kill().unwrap();
            launcher.wait().unwrap();
        });
    }

    #[test]
    #[ignore = "la ejecuta la anterior en un proceso aparte"]
    fn lanza_algo_aparte_y_espera() {
        let (exe, args): (PathBuf, Vec<String>) =
            serde_json::from_str(&std::env::var("LANZAR").unwrap()).unwrap();
        run_apart(&exe, &args).unwrap();
    }

    /// Con el permiso de quien ejecuta la prueba: el de otra sesión solo lo consigue SYSTEM.
    #[test]
    fn se_abre_con_las_carpetas_de_la_persona_y_no_con_las_del_servicio() {
        let mut token = HANDLE::default();
        let access = TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY;
        unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }.unwrap();
        let person = own(token);
        std::env::set_var("MIRROR_SOLO_DEL_SERVICIO", "x");
        let text = written("persona", "(cd & set & echo fin) > ARCHIVO", |exe, args| {
            let opened = open_as(&person, exe, args).unwrap();
            assert!(wait_any(&[raw(&opened)], Some(Duration::from_secs(10))).is_some());
        });
        assert!(in_system32(&text), "{text}");
        let user = format!("USERNAME={}", std::env::var("USERNAME").unwrap());
        assert!(text.lines().any(|line| line.trim() == user), "{text}");
        assert!(!text.contains("MIRROR_SOLO_DEL_SERVICIO"), "hereda las variables del servicio");

        // Una sesión que ya no está.
        assert!(open_for_person(9_999, Path::new("x"), &[]).is_err());
    }

    /// Quien ejecuta las pruebas es administrador, y casi siempre sin haber aceptado ningún aviso.
    #[test]
    fn un_administrador_lo_es_aunque_ahora_no_use_ese_permiso() {
        let own = own_token().unwrap();
        assert!(names_administrators(&own).unwrap());
        assert!(is_admin(session_of(std::process::id()).unwrap()));
        assert!(can_become_one(&own));
        // Así lo recorta Windows a quien no ha aceptado ninguno.
        let mut sid = [0u64; 9];
        let sid = PSID(sid.as_mut_ptr().cast());
        let (mut cut, mut copy, mut member) = (HANDLE::default(), HANDLE::default(), BOOL::default());
        let cut = unsafe {
            CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut 72).unwrap();
            let denied = [SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0 }];
            let none = CREATE_RESTRICTED_TOKEN_FLAGS(0);
            CreateRestrictedToken(raw(&own), none, Some(&denied), None, None, &mut cut).unwrap();
            let cut = super::own(cut);
            DuplicateTokenEx(
                raw(&cut),
                TOKEN_QUERY,
                None,
                SecurityIdentification,
                TokenImpersonation,
                &mut copy,
            )
            .unwrap();
            CheckTokenMembership(Some(raw(&super::own(copy))), sid, &mut member).unwrap();
            cut
        };
        assert!(!member.as_bool(), "quien solo pregunte si pertenece creería que no");
        assert!(names_administrators(&cut).unwrap());
    }

    #[test]
    fn quien_no_es_administrador_no_lo_parece() {
        // Con la identidad de nadie, y solo en ese hilo.
        let nobody = std::thread::spawn(|| {
            let mut token = HANDLE::default();
            unsafe {
                ImpersonateAnonymousToken(GetCurrentThread()).unwrap();
                OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token).unwrap();
            }
            own(token)
        });
        let nobody = nobody.join().unwrap();
        assert!(!names_administrators(&nobody).unwrap() && !can_become_one(&nobody));
        // Sin poder leerlo tampoco: no es un permiso, o es de una sesión que no existe.
        assert!(names_administrators(&job().unwrap()).is_err());
        assert!(!is_admin(9_999));
    }

    #[test]
    fn se_conoce_la_sesion_en_la_que_corre() {
        let session = session_of(std::process::id()).unwrap();
        assert!(user_and_lock(session).0, "hay un usuario: quien ejecuta la prueba");
        let account = std::env::var("USERNAME").unwrap();
        assert!(user_name(session).is_some_and(|name| name.eq_ignore_ascii_case(&account)));
        assert_eq!(user_name(9_999), None);
        assert!(session_of(u32::MAX - 3).is_err());
        assert!(!is_active(9_999));
    }
}
