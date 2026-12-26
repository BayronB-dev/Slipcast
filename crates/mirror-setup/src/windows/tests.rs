//! Contra Windows de verdad, pero sin tocar nada del equipo: carpetas temporales, un registro
//! privado en un archivo y, del servicio y del firewall, solo consultas.

use super::access::{DATA, PROGRAM};
use super::*;
use crate::names::{ACTIVATOR, ACTIVATOR_ID, APP_ID, TRAY_ARG};
use crate::package::{write_package, Package};
use crate::setup::{Aftermath, Leftovers};
use crate::{change, install, next_action, status, uninstall};
use std::cell::{Cell, RefCell};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::process::Child;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{TokenUser, PSID, TOKEN_USER};
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Registry::{RegLoadAppKeyW, KEY_ALL_ACCESS, REG_PROCESS_APPKEY};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Services::{
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS_PROCESS, SERVICE_STOPPED, SERVICE_STOP_PENDING,
};
use windows::Win32::System::Variant::VT_CLSID;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mirror-windows-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // Windows tarda un momento en soltar el ejecutable de un proceso recién cerrado.
        let _ = files::remove(&self.0, true);
    }
}

/// Sin ser administrador no se puede nombrar dueño a los administradores: aquí lo es esta cuenta.
fn owned_by_me(rights: Rights) -> Rights {
    Rights { owner: "", ..rights }
}

/// Los de la carpeta de datos, pero dejando entrar a esta cuenta para poder mirar dentro.
fn mine(trusted: fn(PSID) -> bool) -> Rights {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).unwrap();
        let token = Owned::new(token);
        let mut buffer = [0u64; 32];
        let size = size_of_val(&buffer) as u32;
        GetTokenInformation(*token, TokenUser, Some(buffer.as_mut_ptr() as _), size, &mut 0).unwrap();
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut sid).unwrap();
        let access = format!("{}(A;OICI;FA;;;{})", DATA.access, sid.to_string().unwrap());
        Rights { owner: "", access: access.leak(), trusted }
    }
}

/// Como dueña, esta cuenta puede volver a darse permiso para borrar lo que cerró.
fn open_up(dir: &Path) {
    let icacls = Command::new(system_dir().unwrap().join("icacls.exe"))
        .arg(dir)
        .arg("/reset")
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .status();
    assert!(icacls.unwrap().success());
}

fn denied<T>(result: io::Result<T>) -> bool {
    result.is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
}

fn run_from(dir: &Path, name: &str, seconds: u32) -> Child {
    fs::create_dir_all(dir).unwrap();
    let exe = dir.join(name);
    fs::copy(system_dir().unwrap().join("ping.exe"), &exe).unwrap();
    Command::new(exe)
        .args(["-n", &(seconds + 1).to_string(), "127.0.0.1"])
        .current_dir(system_dir().unwrap())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap()
}

fn junction(from: &Path, to: &Path) {
    let status = Command::new(system_dir().unwrap().join("cmd.exe"))
        .raw_arg(format!("/d /c mklink /J \"{}\" \"{}\"", from.display(), to.display()))
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .status();
    assert!(status.unwrap().success());
}

#[test]
fn rutas_y_estado_sin_permisos() {
    let system = Windows::new().unwrap();
    assert!(system.paths.program.is_absolute() && system.paths.program.ends_with("Slipcast"));
    assert!(system.paths.data.ends_with(r"ProgramData\Slipcast"), "{:?}", system.paths.data);
    assert!(system.paths.shortcut.parent().unwrap().is_dir());
    assert!(system.paths.desktop.ends_with(r"Public\Desktop\Slipcast.lnk"), "{:?}", system.paths.desktop);
    assert!(system.free_space().unwrap() > 0);
    crate::status(&system).unwrap();
    // Sin ser administrador no hay nada que activar, pero tampoco debe fallar.
    use_privileges();
}

#[test]
fn un_entorno_manipulado_no_cambia_las_rutas() {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "windows::tests::con_el_entorno_manipulado", "--ignored"])
        .env("RUTAS", format!("{:?}", known_paths().unwrap()))
        .envs([
            ("SystemDrive", "Z:"),
            ("SystemRoot", r"Z:\malo"),
            ("windir", r"Z:\malo"),
            ("PATH", r"Z:\malo"),
        ])
        .envs([("ProgramData", r"Z:\malo"), ("ALLUSERSPROFILE", r"Z:\malo"), ("PUBLIC", r"Z:\malo")])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .unwrap();
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stdout));
}

#[test]
#[ignore = "la ejecuta la anterior en un proceso aparte"]
fn con_el_entorno_manipulado() {
    harden().unwrap();
    assert_eq!(format!("{:?}", known_paths().unwrap()), std::env::var("RUTAS").unwrap());
    let changed = std::env::vars().filter(|(name, value)| name != "RUTAS" && value.contains("Z:"));
    assert_eq!(changed.collect::<Vec<_>>(), []);
}

#[test]
fn las_carpetas_nacen_cerradas() {
    if is_elevated().unwrap() {
        return;
    }
    let temp = Temp::new("cerradas");
    let (program, data) = (temp.join("programa"), temp.join("datos"));
    access::create_dir(&program, &owned_by_me(PROGRAM)).unwrap();
    access::create_dir(&data, &owned_by_me(DATA)).unwrap();
    let results = [
        denied(fs::write(program.join("version.dll"), b"x")),
        denied(fs::create_dir(program.join("sub"))),
        program.read_dir().is_ok(),
        denied(fs::write(data.join("dispositivos"), b"x")),
        denied(data.read_dir()),
    ];
    open_up(&program);
    open_up(&data);
    assert_eq!(results, [true; 5]);
    // Sin la P, quien abriera más tarde la carpeta de arriba abriría también estas.
    assert!([PROGRAM, DATA].iter().all(|rights| rights.access.starts_with("D:P(")));
    // Con los permisos de verdad, solo un administrador puede crearlas.
    assert!(access::create_dir(&temp.join("otra"), &PROGRAM).is_err());
}

#[test]
fn una_carpeta_de_otra_cuenta_se_aparta() {
    let temp = Temp::new("ajena");
    let data = temp.join("datos");
    for n in 1..=2 {
        fs::create_dir(&data).unwrap();
        fs::write(data.join("dispositivos"), b"celular de otro").unwrap();
        access::secure_dir(&data, &mine(|_| false)).unwrap();
        assert_eq!(data.read_dir().unwrap().count(), 0, "empieza vacía");
        assert!(temp.join(&format!("datos.ajena-{n}")).join("dispositivos").exists(), "lo ajeno no se borra");
        fs::remove_dir(&data).unwrap();
    }
}

#[test]
fn un_enlace_en_lugar_de_la_carpeta_no_se_sigue() {
    let temp = Temp::new("enlace");
    let (data, target) = (temp.join("datos"), temp.join("destino"));
    fs::create_dir(&target).unwrap();
    fs::write(target.join("importante"), b"x").unwrap();
    junction(&data, &target);
    access::secure_dir(&data, &mine(|_| true)).unwrap();
    assert!(!data.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(data.read_dir().unwrap().count(), 0);
    fs::write(target.join("nuevo"), b"x").expect("el destino del enlace conserva sus permisos");
    assert!(target.join("importante").exists());
}

#[test]
fn la_carpeta_propia_abierta_se_cierra_sin_perder_lo_bueno() {
    let temp = Temp::new("abierta");
    let (data, target) = (temp.join("datos"), temp.join("destino"));
    for dir in [&target, &data, &data.join("registro")] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("dispositivos"), b"moto g60").unwrap();
    }
    junction(&data.join("trampa"), &target);
    access::secure_dir(&data, &mine(|_| true)).unwrap();
    assert!(data.join("dispositivos").exists() && data.join(r"registro\dispositivos").exists());
    assert!(!data.join("trampa").exists());
    assert!(target.join("dispositivos").exists(), "quitar el enlace no borra su destino");

    // La carpeta es nuestra, pero lo de dentro lo dejó otra cuenta.
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let only_the_folder = mine(|_| ASKED.fetch_add(1, Ordering::Relaxed) == 0);
    access::secure_dir(&data, &only_the_folder).unwrap();
    assert!(data.join("dispositivos").exists(), "ya estaba cerrada: nadie pudo dejar nada dentro");
    open_up(&data);
    ASKED.store(0, Ordering::Relaxed);
    access::secure_dir(&data, &only_the_folder).unwrap();
    assert_eq!(data.read_dir().unwrap().count(), 0);
}

/// Lo que hace el Explorador cuando un administrador pulsa Continuar para entrar: la abre, con todo lo de dentro, para
/// él y para cualquier programa suyo.
#[test]
fn si_el_explorador_la_abrio_se_vuelve_a_cerrar() {
    let temp = Temp::new("continuar");
    let data = temp.join("datos");
    let icacls = |path: &Path, arguments: &[&str]| {
        let ran = Command::new(system_dir().unwrap().join("icacls.exe"))
            .arg(path)
            .args(arguments)
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .status();
        assert!(ran.unwrap().success());
    };
    let list = temp.join("permisos.txt");
    let users_can_enter = |path: &Path| {
        icacls(path, &["/save", list.to_str().unwrap()]);
        let bytes = fs::read(&list).unwrap();
        let text: Vec<u16> = bytes.as_chunks().0.iter().copied().map(u16::from_le_bytes).collect();
        let text = String::from_utf16_lossy(&text);
        text.contains(";;;BU)") || text.contains("NO_ACCESS_CONTROL")
    };
    let secure = || access::secure_dir(&data, &mine(|_| true)).unwrap();
    secure();
    fs::write(data.join("slipcast.dat"), b"moto g60").unwrap();
    let both = [data.clone(), data.join("slipcast.dat")];
    icacls(&data, &["/grant", "*S-1-5-32-545:(OI)(CI)RX"]);
    assert!(both.iter().all(|path| users_can_enter(path)));
    // Quien entró mientras tanto pudo dejarse la puerta abierta en algo de dentro.
    icacls(&data.join("slipcast.dat"), &["/grant", "*S-1-5-32-545:F"]);
    let inside = data.join("actualizacion");
    fs::create_dir(&inside).unwrap();
    icacls(&inside, &["/inheritance:d"]);
    icacls(&inside, &["/grant", "*S-1-5-32-545:(OI)(CI)F"]);
    fs::write(inside.join("estado.json"), b"{}").unwrap();
    let all = [&both[..], &[inside.clone(), inside.join("estado.json")]].concat();
    assert!(all.iter().all(|path| users_can_enter(path)));
    secure();
    let open: Vec<_> = all.iter().filter(|path| users_can_enter(path)).collect();
    assert!(open.is_empty(), "siguen abiertos: {open:?}");
    fs::write(inside.join("otro"), b"").unwrap();
    assert!(!users_can_enter(&inside.join("otro")), "lo que nazca ahí también");
    assert_eq!(fs::read(data.join("slipcast.dat")).unwrap(), b"moto g60");
}

#[test]
fn escribe_mueve_y_borra() {
    let temp = Temp::new("archivos");
    let (from, to) = (temp.join("Slipcast.nueva"), temp.join("Slipcast"));
    fs::create_dir(&from).unwrap();
    let content = vec![7u8; 700_000];
    files::write(&from.join("Slipcast.exe"), &mut &content[..]).unwrap();
    assert!(files::write(&from.join("Slipcast.exe"), &mut &b"x"[..]).is_err(), "no pisa nada");
    assert_eq!(files::size(&from), Some(700_000));
    files::rename(&from, &to).unwrap();
    assert!(fs::read(to.join("Slipcast.exe")).unwrap() == content);
    fs::create_dir(&from).unwrap();
    assert!(files::rename(&from, &to).is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), "ni mezcla");
    fs::write(from.join("ajeno"), b"x").unwrap();
    junction(&to.join("enlace"), &from);
    files::remove(&to, false).unwrap();
    files::remove(&to, false).unwrap();
    assert_eq!(files::size(&to), None);
    assert!(from.join("ajeno").exists(), "borrar un enlace no borra su destino");
    junction(&to, &from);
    files::remove(&to, false).unwrap();
    assert!(!to.exists() && from.join("ajeno").exists(), "tampoco si el enlace es la propia carpeta");
    files::remove(&from.join("ajeno"), false).unwrap();
    assert_eq!(from.read_dir().unwrap().count(), 0, "también vale para un archivo");
}

#[test]
fn espera_a_que_suelten_la_carpeta() {
    let temp = Temp::new("retenida");
    let (from, to) = (temp.join("a"), temp.join("b"));
    fs::create_dir(&from).unwrap();
    // Sin compartir nada, como un antivirus que la está revisando.
    let held =
        fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(from.join("x")).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        drop(held);
    });
    files::rename(&from, &to).unwrap();
    release.join().unwrap();
    assert!(to.join("x").exists());
}

#[test]
fn solo_una_instalacion_a_la_vez() {
    let temp = Temp::new("turno");
    let path = temp.join("Slipcast.instalando");
    let first = files::lock(&path, Duration::ZERO).unwrap();
    assert!(first.is_some());
    assert!(files::lock(&path, Duration::ZERO).unwrap().is_none());
    // Quien llama justo cuando el otro está terminando espera su turno en vez de rendirse.
    let waiting = std::thread::spawn({
        let path = path.clone();
        move || files::lock(&path, Duration::from_secs(10)).unwrap().is_some()
    });
    sleep(Duration::from_millis(200));
    drop(first);
    assert!(waiting.join().unwrap());
    assert!(!path.exists(), "no deja rastro");
}

/// Mientras corre no se puede borrar, y nadie más lo hará por él: ese encargo es para Windows.
#[test]
fn borra_todo_menos_a_si_mismo() {
    let temp = Temp::new("a si mismo");
    let dir = temp.join("Slipcast");
    let mut uninstaller = run_from(&dir, "Desinstalar.exe", 60);
    for name in ["adb.exe", "Slipcast.exe", "slipcast-host.exe", "z.dll"] {
        fs::write(dir.join(name), b"x").unwrap();
    }
    let moved = temp.join("Slipcast.quitar");
    files::rename(&dir, &moved).expect("se puede apartar en marcha");
    let begun = Instant::now();
    let removed = files::remove(&moved, false);
    let mut order = Vec::new();
    let listed = files::bottom_up(&moved, &mut |path| {
        order.push(path.to_owned());
        Ok(())
    });
    uninstaller.kill().unwrap();
    uninstaller.wait().unwrap();
    assert!(removed.is_err() && begun.elapsed() < Duration::from_secs(4), "no insiste en vano");
    listed.unwrap();
    // Una carpeta solo se borra vacía: va detrás de lo que tiene dentro.
    assert_eq!(order, [moved.join("Desinstalar.exe"), moved]);
}

#[test]
fn cierra_solo_los_programas_de_la_carpeta() {
    let temp = Temp::new("procesos");
    let dir = temp.join("Slipcast");
    let (mut app, mut window) = (run_from(&dir, "Slipcast.exe", 60), run_from(&dir, "Desinstalar.exe", 60));
    let mut other = run_from(&temp.join("Slipcast Studio"), "Slipcast.exe", 60);
    let result = process::close(&dir, &[std::process::id(), window.id()]);
    let alive = [&mut app, &mut window, &mut other].map(|child| child.try_wait().unwrap().is_none());
    for child in [&mut app, &mut window, &mut other] {
        let _ = child.kill();
        let _ = child.wait();
    }
    let mut own = 0;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut own) }.unwrap();
    assert_eq!(result.unwrap(), [own], "la sesión donde estaba la app");
    assert_eq!(alive, [false, true, true]);
    assert!(process::close(&dir, &[]).unwrap().is_empty(), "ya no hay nada que cerrar");
}

/// Un registro aparte, en un archivo: el del equipo no se toca.
fn private_registry(file: &Path) -> Owned<HKEY> {
    let mut root = HKEY::default();
    unsafe {
        RegLoadAppKeyW(&HSTRING::from(file), &mut root, KEY_ALL_ACCESS.0, REG_PROCESS_APPKEY, None)
            .ok()
            .unwrap();
        Owned::new(root)
    }
}

#[test]
fn el_registro_se_escribe_se_lee_y_se_borra() {
    let temp = Temp::new("registro");
    let root = private_registry(&temp.join("privado.dat"));
    let value = |name| Value { key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Slipcast", name };
    assert_eq!(registry::read(*root, value("DisplayName")).unwrap(), None);
    registry::write(*root, value("DisplayName"), None).unwrap();
    let long = Data::Text("ñandú ".repeat(900));
    for data in [Data::Text("Slipcast".into()), Data::Number(3), Data::Binary(vec![3, 0, 0]), long] {
        registry::write(*root, value("DisplayName"), Some(&data)).unwrap();
        assert_eq!(registry::read(*root, value("DisplayName")).unwrap(), Some(data));
    }
    registry::write(*root, value("DisplayName"), None).unwrap();
    assert_eq!(registry::read(*root, value("DisplayName")).unwrap(), None);
    registry::write(*root, value("NoModify"), Some(&Data::Number(1))).unwrap();
    registry::remove_key(*root, value("").key).unwrap();
    registry::remove_key(*root, value("").key).unwrap();
    assert_eq!(registry::read(*root, value("NoModify")).unwrap(), None);
}

#[test]
fn consulta_los_servicios() {
    let log = service::query("EventLog").unwrap().expect("siempre existe");
    assert!(log.running && log.command.to_lowercase().contains("svchost.exe"), "{log:?}");
    assert_eq!(service::query("mirror-no-existe").unwrap(), None);
    service::stop("mirror-no-existe").unwrap();
    service::delete("mirror-no-existe").unwrap();
    assert!(service::start("mirror-no-existe").is_err());
    assert!(service::on_failure("mirror-no-existe", &service::Reaction::restart()).is_err());
}

/// Un antivirus que revisa un programa nuevo puede retrasarlo más de lo que Windows espera (1053).
#[test]
fn si_el_servicio_no_se_presenta_a_tiempo_se_intenta_otra_vez() {
    let start = |answers: &[u32]| {
        let mut answers = answers.iter();
        let result = service::insist_once(|| match *answers.next().expect("insiste de más") {
            0 => Ok(()),
            code => Err(WIN32_ERROR(code).into()),
        });
        assert_eq!(answers.len(), 0, "se rinde antes de tiempo");
        result.is_ok()
    };
    assert!(start(&[0]) && start(&[1053, 0]));
    assert!(start(&[1056]) && start(&[1053, 1056]), "ya estaba en marcha");
    assert!(!start(&[1053, 1053]) && !start(&[5]));
}

/// Al apagar el PC, Windows detiene también el servicio recién puesto, y eso no es que se haya caído.
#[test]
fn se_distingue_a_quien_se_cayo_de_a_quien_detuvieron() {
    let keeps = |state, code, answer: u32| {
        let now = SERVICE_STATUS_PROCESS {
            dwCurrentState: state,
            dwWin32ExitCode: code,
            ..SERVICE_STATUS_PROCESS::default()
        };
        let start = || if answer == 0 { Ok(()) } else { Err(WIN32_ERROR(answer).into()) };
        service::keeps(&now, start).map_err(|error| error.raw_os_error().unwrap() as u32)
    };
    for state in [SERVICE_START_PENDING, SERVICE_RUNNING, SERVICE_STOP_PENDING] {
        assert_eq!(keeps(state, 0, 5), Ok(true), "{state:?}");
    }
    assert_eq!(keeps(SERVICE_STOPPED, 1067, 0), Ok(false), "se cayó: no se toca");
    assert_eq!(keeps(SERVICE_STOPPED, 0, 0), Ok(true), "lo detuvo otro, y vuelve a estar en marcha");
    assert_eq!(keeps(SERVICE_STOPPED, 0, 1115), Err(1115), "Windows se está apagando");
}

/// Sin instalar uno no se puede ir más allá: aquí se fija lo que se le pide a Windows.
#[test]
fn a_prueba_la_tercera_caida_llama_a_la_anterior() {
    let paths = known_paths().unwrap();
    let trial = service::Reaction::go_back(paths.go_back_command());
    assert_eq!(trial.steps, [Some(5000), Some(5000), None]);
    assert!(trial.command.ends_with(r#"\Slipcast.anterior\slipcast-host.exe" volver"#), "{}", trial.command);
    assert_eq!(trial.calm_secs, 600);
    let normal = service::Reaction::restart();
    assert_eq!((normal.steps.len(), normal.command.as_str()), (3, ""));
    assert!(normal.steps.iter().all(Option::is_some), "siempre vuelve");
}

#[test]
fn espera_a_que_la_version_nueva_diga_que_esta_bien() {
    let temp = Temp::new("vivo");
    let file = temp.join("vivo.json");
    let change = Change { to: "0.5.0".into(), peers: 2, ..Change::default() };
    let wait = |ms, running: bool| {
        await_life(&file, &change, Duration::from_millis(ms), || Ok(running))
            .map_err(|error| (error.to_string(), format!("{error:+}")))
    };
    let failed = |es: &str, en: &str| Err((es.to_owned(), en.to_owned()));
    assert_eq!(wait(1, true), failed("no dijo nada", "it said nothing"));
    let life = |peers| Life { version: "0.5.0".into(), peers, port: true, ..Life::default() };
    life(1).tell(&file).unwrap();
    let lost = ("perdió dispositivos: tiene 1 de 2", "it lost devices: it has 1 of 2");
    assert_eq!(wait(1, true), failed(lost.0, lost.1));
    let begun = Instant::now();
    let stopped = (format!("se detuvo; antes, {}", lost.0), format!("it stopped; before that, {}", lost.1));
    assert_eq!(wait(60_000, false), Err(stopped));
    assert!(begun.elapsed() < Duration::from_secs(2), "si se cayó no hay nada que esperar");
    let speaker = std::thread::spawn({
        let (file, life) = (file.clone(), life(2));
        move || {
            sleep(Duration::from_millis(300));
            life.tell(&file).unwrap();
        }
    });
    assert_eq!(wait(10_000, true), Ok(()));
    speaker.join().unwrap();
}

/// El reloj sigue corriendo mientras el PC hiberna, también al apagarlo con el inicio rápido de Windows. Al volver, la
/// versión nueva tiene derecho al tiempo que le quedaba.
#[test]
fn lo_que_el_pc_pasa_dormido_no_cuenta() {
    let temp = Temp::new("dormido");
    let file = temp.join("vivo.json");
    let change = Change { to: "0.5.0".into(), ..Change::default() };
    let turns = Cell::new(0);
    let result = await_life(&file, &change, Duration::from_millis(500), || {
        match turns.replace(turns.get() + 1) {
            0 => sleep(Duration::from_millis(900)),
            _ => Life { version: "0.5.0".into(), port: true, ..Life::default() }.tell(&file)?,
        }
        Ok(true)
    });
    assert!(result.is_ok(), "{result:?}");
}

/// Quien se comprueba a sí mismo está en marcha. Si Windows dice que se está deteniendo es porque alguien apaga el PC,
/// y darlo por un fallo descartaría la versión.
#[test]
fn el_propio_servicio_no_se_da_por_caido() {
    let temp = Temp::new("propio");
    let mut world = Sandbox::new(&temp);
    fs::create_dir(&world.windows.paths.data).unwrap();
    world.windows.inside = true;
    let change = Change { to: "0.5.0".into(), ..Change::default() };
    let error = world.windows.await_life(&change, Duration::ZERO).unwrap_err();
    assert_eq!(error.to_string(), "no dijo nada");
}

#[test]
fn una_ayuda_que_tarda_no_detiene_nada() {
    let ping = system_dir().unwrap().join("ping.exe");
    let run = |count: &str, limit| {
        let begun = Instant::now();
        let result = run_for(Command::new(&ping).args(["-n", count, "127.0.0.1"]), limit);
        (result.is_ok(), begun.elapsed())
    };
    assert!(run("1", Duration::from_secs(10)).0);
    let (ended, took) = run("60", Duration::from_millis(300));
    assert!(!ended && took < Duration::from_secs(5), "{took:?}");
    assert!(run_for(&mut Command::new(r"Z:\no existe\x.exe"), Duration::from_secs(1)).is_err());
}

#[test]
fn sabe_que_windows_es() {
    // La primera de Windows 10 fue la 10240.
    assert!(build() > 10_000, "{}", build());
}

#[test]
fn consulta_el_firewall_y_describe_la_regla_propia() {
    let begun = Instant::now();
    if let Some(rules) = firewall::rules().unwrap() {
        println!("{} reglas en {:?}", rules.len(), begun.elapsed());
        assert!(rules.iter().any(|r| r.allow && r.inbound && !r.group.is_empty()));
        assert!(rules.iter().all(|r| !r.program.contains('%')), "sin variables de entorno");
        firewall::remove(&|_| false).unwrap();
    }
    let ours = Rule::ours(&known_paths().unwrap());
    let blocked = Rule {
        inbound: false,
        allow: false,
        enabled: false,
        protocol: 6,
        ports: "80".into(),
        ..ours.clone()
    };
    for rule in [ours, blocked] {
        // Solo en memoria: no se añade.
        assert_eq!(with_com(|| firewall::describe(&firewall::build(&rule)?)).unwrap(), rule);
    }
}

/// Cada una sola en su proceso: con otras pruebas usando COM a la vez no se nota si un objeto vive
/// más que COM, y eso cierra el programa de golpe.
#[test]
fn com_se_cierra_sin_objetos_vivos() {
    for test in ["consulta_el_firewall_y_describe", "el_acceso_directo_lleva", "rutas_y_estado"] {
        let child = Command::new(std::env::current_exe().unwrap())
            .arg(format!("windows::tests::{test}"))
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .unwrap();
        assert!(child.status.success(), "{test}: {}", child.status);
    }
}

/// Quién dice un acceso directo que atiende los avisos.
fn activator_of(path: &Path) -> Option<GUID> {
    with_com(|| unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(path), STGM_READ)?;
        let value = link.cast::<IPropertyStore>()?.GetValue(&PKEY_AppUserModel_ToastActivatorCLSID)?;
        let inner = &value.Anonymous.Anonymous;
        Ok((inner.vt == VT_CLSID).then(|| *inner.Anonymous.puuid))
    })
    .unwrap()
}

#[test]
fn el_acceso_directo_lleva_el_identificador_de_la_app() {
    let temp = Temp::new("acceso");
    let path = temp.join("Slipcast.lnk");
    let target = system_dir().unwrap().join("ping.exe");
    let holds = |text: &str| {
        let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::read(&path).unwrap().windows(text.len()).any(|part| part == text)
    };
    let elsewhere = r"@C:\Program Files\Slipcast\slipcast-host.exe,-102";
    shortcut::write(&path, &target, elsewhere, None).unwrap();
    assert_eq!(activator_of(&path), None);
    assert!(holds(elsewhere), "tal cual: lo busca cada cuenta al leerlo");
    let written = reference(&target, &shown::SHORTCUT);
    assert_eq!(written, shown::SHORTCUT.text.0, "ese programa no lo lleva");
    shortcut::write(&path, &target, &written, Some(ACTIVATOR_ID)).expect("se puede repetir");
    assert_eq!(activator_of(&path), Some(ACTIVATOR_ID));
    let read = || unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(path.as_path()), STGM_READ)?;
        let mut buffer = [0u16; 260];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0)?;
        let id = link.cast::<IPropertyStore>()?.GetValue(&PKEY_AppUserModel_ID)?;
        let mut description = [0u16; 1024];
        link.GetDescription(&mut description)?;
        let text = |buffer: &[u16]| String::from_utf16_lossy(buffer).trim_end_matches('\0').to_owned();
        Ok((text(&buffer), id.to_string(), text(&description)))
    };
    let (shown, id, description) = with_com(read).unwrap();
    assert!(shown.eq_ignore_ascii_case(&target.display().to_string()), "{shown}");
    assert_eq!(description, written);
    assert_eq!(id, APP_ID);
    assert_eq!(TRAY_ARG, "--bandeja");
}

/// Archivos, permisos, procesos, acceso directo y registro de verdad, en una carpeta temporal. El
/// servicio y el firewall, que exigen ser administrador, son de mentira.
struct Sandbox {
    windows: Windows,
    service: RefCell<Option<Service>>,
    on_failure: Cell<OnFailure>,
    rules: RefCell<Vec<Rule>>,
    service_fails: Cell<bool>,
    _registry: Owned<HKEY>,
}

impl Sandbox {
    fn new(temp: &Temp) -> Self {
        let paths = Paths {
            program: temp.join("Archivos de programa").join("Slipcast"),
            data: temp.join("ProgramData").join("Slipcast"),
            shortcut: temp.join("Slipcast.lnk"),
            desktop: temp.join("Escritorio").join("Slipcast.lnk"),
        };
        for dir in [&paths.program, &paths.data, &paths.desktop] {
            fs::create_dir(dir.parent().unwrap()).unwrap();
        }
        let registry = private_registry(&temp.join("registro.dat"));
        let windows = Windows {
            paths,
            program_rights: mine(|_| true),
            data_rights: mine(|_| true),
            registry: *registry,
            elevated: true,
            spared: vec![std::process::id()],
            inside: false,
        };
        let (service, rules, service_fails) = Default::default();
        let on_failure = Cell::new(OnFailure::Nothing);
        Self { windows, service, on_failure, rules, service_fails, _registry: registry }
    }

    /// Lo que hay en Archivos de programa.
    fn folders(&self) -> Vec<std::ffi::OsString> {
        let folder = self.windows.paths.program.parent().unwrap();
        folder.read_dir().unwrap().flatten().map(|entry| entry.file_name()).collect()
    }
}

impl System for Sandbox {
    fn service(&self) -> io::Result<Option<Service>> {
        Ok(self.service.borrow().clone())
    }
    fn put_service(&self, command: &str) -> io::Result<()> {
        let running = self.service.borrow().as_ref().is_some_and(|s| s.running);
        *self.service.borrow_mut() = Some(Service { command: command.into(), running });
        Ok(())
    }
    fn on_failure(&self, what: OnFailure) -> io::Result<()> {
        self.on_failure.set(what);
        Ok(())
    }
    fn start_service(&self) -> io::Result<()> {
        if self.service_fails.replace(false) {
            return Err(io::Error::other("se detuvo al arrancar, código 1067"));
        }
        let paths = &self.windows.paths;
        assert!(paths.host().exists());
        fs::write(paths.data.join("slipcast.dat"), b"identidad")?;
        self.service.borrow_mut().as_mut().unwrap().running = true;
        if let Some(change) = self.recall().change {
            Life { version: change.to, port: true, ..Life::default() }.tell(&paths.life())?;
        }
        Ok(())
    }
    fn await_life(&self, change: &Change, _limit: Duration) -> io::Result<()> {
        await_life(&self.windows.paths.life(), change, Duration::ZERO, || Ok(true))
    }
    fn stop_service(&self) -> io::Result<()> {
        self.service.borrow_mut().iter_mut().for_each(|s| s.running = false);
        self.on_failure(OnFailure::Nothing)
    }
    fn delete_service(&self) -> io::Result<()> {
        *self.service.borrow_mut() = None;
        Ok(())
    }
    fn firewall_rules(&self) -> io::Result<Option<Vec<Rule>>> {
        Ok(Some(self.rules.borrow().clone()))
    }
    fn add_firewall_rule(&self, rule: &Rule) -> io::Result<()> {
        self.rules.borrow_mut().push(rule.clone());
        Ok(())
    }
    fn remove_firewall_rules(&self, which: &dyn Fn(&Rule) -> bool) -> io::Result<()> {
        self.rules.borrow_mut().retain(|rule| !which(rule));
        Ok(())
    }
    /// Sin permisos, Windows no acepta el encargo. Basta con saber que se le iba a hacer.
    fn remove_at_boot(&self, dir: &Path) -> io::Result<()> {
        assert_eq!(dir, self.windows.paths.doomed());
        Ok(())
    }

    fn paths(&self) -> &Paths {
        self.windows.paths()
    }
    fn elevated(&self) -> bool {
        self.windows.elevated()
    }
    fn lock(&self) -> io::Result<Option<Box<dyn Any>>> {
        self.windows.lock()
    }
    fn free_space(&self) -> io::Result<u64> {
        self.windows.free_space()
    }
    fn exists(&self, path: &Path) -> bool {
        self.windows.exists(path)
    }
    fn is_empty(&self, dir: &Path) -> bool {
        self.windows.is_empty(dir)
    }
    fn size(&self, path: &Path) -> Option<u64> {
        self.windows.size(path)
    }
    fn create_program_dir(&self, dir: &Path) -> io::Result<()> {
        self.windows.create_program_dir(dir)
    }
    fn write_file(&self, path: &Path, source: &mut dyn Read) -> io::Result<()> {
        self.windows.write_file(path, source)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.windows.rename(from, to)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.windows.remove(path)
    }
    fn prepare_data_dir(&self) -> io::Result<()> {
        self.windows.prepare_data_dir()
    }
    fn put_helper(&self, host: &Path) -> io::Result<()> {
        self.windows.put_helper(host)
    }
    fn recall(&self) -> State {
        self.windows.recall()
    }
    fn remember(&self, state: &State) -> io::Result<()> {
        self.windows.remember(state)
    }
    fn close_processes(&self, dir: &Path) -> io::Result<Vec<u32>> {
        self.windows.close_processes(dir)
    }
    fn forget_cloud(&self, host: &Path) {
        self.windows.forget_cloud(host);
    }
    fn read_value(&self, value: Value) -> io::Result<Option<Data>> {
        self.windows.read_value(value)
    }
    fn write_value(&self, value: Value, data: Option<&Data>) -> io::Result<()> {
        self.windows.write_value(value, data)
    }
    fn remove_key(&self, key: &str) -> io::Result<()> {
        self.windows.remove_key(key)
    }
    fn put_shortcut(&self, at: &Path) -> io::Result<()> {
        self.windows.put_shortcut(at)
    }
    fn remove_shortcut(&self, at: &Path) -> io::Result<()> {
        self.windows.remove_shortcut(at)
    }
}

fn start_from(exe: &Path) -> Child {
    Command::new(exe)
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(system_dir().unwrap())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap()
}

/// Un paquete con un programa de verdad en el papel de todos, para tenerlos abiertos.
fn whole_package(version: &str, apk: &[u8]) -> Vec<u8> {
    let ping = fs::read(system_dir().unwrap().join("ping.exe")).unwrap();
    let files: [(&str, &[u8]); 5] = [
        ("slipcast-host.exe", &ping),
        ("Slipcast.exe", &ping),
        ("Desinstalar.exe", &ping),
        ("adb.exe", b"adb"),
        ("Slipcast.apk", apk),
    ];
    let mut bytes = Vec::new();
    write_package(version, &files, &mut bytes).unwrap();
    bytes
}

#[test]
fn instala_actualiza_y_desinstala_en_una_carpeta_temporal() {
    let temp = Temp::new("completo");
    let mut world = Sandbox::new(&temp);
    let paths = world.paths().clone();
    let apk = |version: u8| -> Vec<u8> {
        (0..3_000_000u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8 ^ version).collect()
    };
    let (old, new) = (whole_package("0.1.0", &apk(1)), whole_package("0.2.0", &apk(2)));
    let (old, new) = (Package::open(&old).unwrap(), Package::open(&new).unwrap());
    let quiet = &mut |_| {};
    let installed_apk = || fs::read(paths.program.join("Slipcast.apk")).unwrap();

    install(&world, &old, quiet).unwrap();
    assert!(installed_apk() == apk(1));
    assert!(paths.shortcut.exists() && paths.desktop.exists());
    let answers = || world.windows.read_value(ACTIVATOR).unwrap();
    assert_eq!(activator_of(&paths.shortcut), Some(ACTIVATOR_ID));
    assert_eq!(answers(), Some(Data::Text(format!("\"{}\" --bandeja", paths.app().display()))));
    let installed = status(&world).unwrap().unwrap();
    assert!(installed.complete);
    assert_eq!(next_action(Some(&installed), Some(&old)), crate::setup::Action::Uninstall);

    fs::write(paths.data.join("dispositivos"), b"moto g60").unwrap();
    let mut app = start_from(&paths.app());
    install(&world, &new, quiet).unwrap();
    assert!(app.try_wait().unwrap().is_some(), "cierra la app abierta");
    assert!(installed_apk() == apk(2));
    assert_eq!(fs::read(paths.data.join("dispositivos")).unwrap(), b"moto g60");
    assert_eq!(world.folders(), ["Slipcast"]);
    assert!(!paths.change().exists(), "el rescate ya no hace falta");

    // Una versión que no arranca: vuelve la que había, con todos sus archivos.
    world.service_fails.set(true);
    let broken = whole_package("0.3.0", &apk(3));
    let failure = install(&world, &Package::open(&broken).unwrap(), quiet).unwrap_err();
    assert_eq!(failure.aftermath, Aftermath::Kept);
    assert_eq!(failure.to_string(), "El servicio de Slipcast no arrancó. Lo que había sigue funcionando.");
    assert!(installed_apk() == apk(2));
    let kept = status(&world).unwrap().unwrap();
    assert!(kept.complete && kept.version == "0.2.0", "{kept:?}");
    assert_eq!(world.folders(), ["Slipcast"]);

    // El desinstalador corre desde la propia carpeta, y su ventana también.
    let (mut window, mut app) = (start_from(&paths.uninstaller()), start_from(&paths.app()));
    world.windows.spare(window.id());
    world.windows.inside = true;
    let leftovers = uninstall(&world, false, quiet);
    let alive = [&mut window, &mut app].map(|child| child.try_wait().unwrap().is_none());
    window.kill().unwrap();
    window.wait().unwrap();
    assert_eq!(leftovers.unwrap(), Leftovers { at_boot: true, stuck: Vec::new() });
    assert_eq!(alive, [true, false]);
    assert!(!paths.program.exists() && !paths.data.exists());
    assert!(!paths.shortcut.exists() && !paths.desktop.exists());
    assert_eq!(files::size(&paths.doomed()), files::size(&system_dir().unwrap().join("ping.exe")));
    assert_eq!(status(&world).unwrap(), None);
    assert!(world.service.borrow().is_none() && world.rules.borrow().is_empty());
    assert_eq!(world.read_value(ACTIVATOR).unwrap(), None);
}

/// Si falta el escritorio de todos, cualquier cuenta puede crearlo como un enlace a otra carpeta.
#[test]
fn en_un_escritorio_que_creo_otra_cuenta_no_se_toca_nada() {
    let temp = Temp::new("escritorio");
    let mut world = Sandbox::new(&temp);
    let windows = &mut world.windows;
    let Paths { shortcut, desktop, .. } = windows.paths.clone();
    windows.put_shortcut(&desktop).unwrap();
    windows.remove_shortcut(&desktop).unwrap();
    assert!(!desktop.exists());

    windows.program_rights = mine(|_| false);
    let (folder, target) = (desktop.parent().unwrap(), temp.join("ajena"));
    fs::remove_dir(folder).unwrap();
    assert!(windows.put_shortcut(&desktop).is_err(), "sin carpeta no se crea");
    windows.remove_shortcut(&desktop).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("Slipcast.lnk"), b"de otro").unwrap();
    junction(folder, &target);
    assert!(windows.put_shortcut(&desktop).is_err());
    windows.remove_shortcut(&desktop).unwrap();
    assert_eq!(fs::read(target.join("Slipcast.lnk")).unwrap(), b"de otro");
    // El menú Inicio lo crea Windows y no cambia de dueño.
    windows.put_shortcut(&shortcut).unwrap();
}

/// Con archivos y programas de verdad: quien vuelve atrás corre desde la carpeta que él mismo cambia de nombre.
#[test]
fn cambia_de_version_y_la_anterior_vuelve_desde_su_propia_carpeta() {
    let temp = Temp::new("volver");
    let world = Sandbox::new(&temp);
    let paths = world.paths().clone();
    let (old, new) = (whole_package("0.4.0", b"apk 0.4.0"), whole_package("0.5.0", b"apk 0.5.0"));
    let quiet = &mut |_| {};
    install(&world, &Package::open(&old).unwrap(), quiet).unwrap();
    let mut app = start_from(&paths.app());
    change::update(&world, &Package::open(&new).unwrap(), quiet).unwrap();
    assert!(app.try_wait().unwrap().is_some(), "cierra la app abierta");
    let state = change::tidy(&world, "0.5.0").unwrap();
    assert_eq!(state.reopen.len(), 1, "sabe en qué sesión estaba");
    assert_eq!(fs::read(paths.program.join("Slipcast.apk")).unwrap(), b"apk 0.5.0");
    assert_eq!(world.folders(), ["Slipcast", "Slipcast.anterior"]);
    assert_eq!(world.on_failure.get(), OnFailure::GoBack);
    let now = status(&world).unwrap().unwrap();
    assert!(now.complete && now.version == "0.5.0", "{now:?}");

    let mut state = world.recall();
    state.change.as_mut().unwrap().failed = true;
    world.remember(&state).unwrap();
    let (mut doer, mut app) = (start_from(&paths.previous_host()), start_from(&paths.app()));
    let begun = Instant::now();
    let result = change::go_back(&world, "0.4.0", 0, quiet);
    println!("volver tardó {:?}", begun.elapsed());
    let alive = [&mut doer, &mut app].map(|child| child.try_wait().unwrap().is_none());
    let tidied = change::tidy(&world, "0.4.0");
    doer.kill().unwrap();
    doer.wait().unwrap();
    result.unwrap();
    assert_eq!(alive, [true, false], "cierra la app nueva, y no a quien está volviendo");
    assert_eq!(tidied.unwrap().rejected, ["0.5.0"]);
    assert_eq!(fs::read(paths.program.join("Slipcast.apk")).unwrap(), b"apk 0.4.0");
    assert_eq!(world.folders(), ["Slipcast"]);
    let now = status(&world).unwrap().unwrap();
    assert!(now.complete && now.version == "0.4.0", "{now:?}");
    assert_eq!(world.on_failure.get(), OnFailure::Restart);
}
