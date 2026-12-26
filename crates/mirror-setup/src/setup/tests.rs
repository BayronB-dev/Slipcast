use super::*;
use crate::fake::{Access, Fake, State, Trap, BROKEN};
use crate::package::write_package;
use crate::system::{Data, OnFailure, Rule, Service, Value};
use std::path::Path;

const POLICY: Value = Value {
    key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
    name: "SoftwareSASGeneration",
};

/// Cada operación donde se puede poner una trampa, una tras otra. Ningún trabajo pide tantas: si se llega al
/// final, en cada vuelta pide más de las que se le dejan hacer y la prueba no terminaría nunca.
pub fn each_operation() -> impl Iterator<Item = usize> {
    const MOST: usize = 400;
    (0..).inspect(|n| {
        assert!(*n < MOST, "no termina: tras {MOST} vueltas el trabajo sigue pidiendo más operaciones")
    })
}

pub fn package(version: &str, host: &[u8]) -> Vec<u8> {
    let app = [b"app ", version.as_bytes(), &[b'x'; 5000]].concat();
    let files: [(&str, &[u8]); 5] = [
        (HOST_EXE, host),
        (APP_EXE, &app),
        ("adb.exe", b"adb"),
        ("Slipcast.apk", b"apk"),
        (UNINSTALL_EXE, b"desinstalador"),
    ];
    let mut bytes = Vec::new();
    write_package(version, &files, &mut bytes).unwrap();
    bytes
}

pub fn run_install(fake: &Fake, version: &str, host: &[u8]) -> Result<(), Failure> {
    install(fake, &Package::open(&package(version, host)).unwrap(), &mut |_| {})
}

pub fn installed(version: &str) -> Fake {
    let fake = Fake::default();
    run_install(&fake, version, format!("host {version}").as_bytes()).unwrap();
    fake
}

/// Como quedaría el PC al actualizar sin tropiezos de la 0.1.0 a la 0.2.0.
fn updated() -> State {
    let fake = installed("0.1.0");
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    snapshot(&fake)
}

pub fn snapshot(fake: &Fake) -> State {
    fake.state.borrow().clone()
}

/// Como si nunca hubiera habido un acceso directo en el escritorio: así lo deja la 0.4.0. Que no se pueda poner o quitar
/// es lo único que no impide lo demás.
pub fn without_desktop(fake: &Fake, mut state: State) -> State {
    state.shortcuts.remove(&fake.paths().desktop);
    state.registry.remove(&(ON_DESKTOP.key.into(), ON_DESKTOP.name.into()));
    state
}

/// Los programas abiertos se cierran al instalar, el tiempo pasa y el punto de encuentro no recuerda lo que
/// olvidó; lo demás tiene que volver a estar igual.
pub fn assert_same(now: &State, expected: &State, context: &str) {
    let mut now = now.clone();
    now.processes = expected.processes.clone();
    (now.now_ms, now.failures) = (expected.now_ms, expected.failures);
    now.cloud_forgotten = expected.cloud_forgotten;
    assert_eq!(now, *expected, "{context}");
}

pub fn text(fake: &Fake, value: Value) -> String {
    match fake.state.borrow().registry.get(&(value.key.into(), value.name.into())) {
        Some(Data::Text(text)) => text.clone(),
        other => panic!("{value:?}: {other:?}"),
    }
}

fn number(fake: &Fake, value: Value) -> Option<u32> {
    match fake.state.borrow().registry.get(&(value.key.into(), value.name.into())) {
        Some(Data::Number(number)) => Some(*number),
        None => None,
        other => panic!("{value:?}: {other:?}"),
    }
}

/// En dos sesiones de Windows, y en una de ellas preparando un celular.
pub fn open_app(fake: &Fake) {
    let paths = fake.paths().clone();
    let open = [(1, paths.app()), (1, paths.program.join("adb.exe")), (3, paths.app())];
    fake.state.borrow_mut().processes.extend(open);
}

#[test]
fn instala_desde_cero() {
    let fake = installed("0.1.0");
    let state = snapshot(&fake);
    let names: Vec<_> =
        state.files.keys().filter(|f| is_inside(Path::new(r"C:\Program Files\Slipcast"), f)).collect();
    assert_eq!(names.len(), 5);
    let dirs = [(fake.paths().program.clone(), Access::Program), (fake.paths().data.clone(), Access::Data)];
    assert_eq!(state.dirs, dirs.into(), "carpetas protegidas y sin restos");
    let command = r#""C:\Program Files\Slipcast\slipcast-host.exe" servicio"#.to_owned();
    assert_eq!(state.service, Some(Service { command, running: true }));
    assert_eq!(state.on_failure, OnFailure::Restart);
    assert_eq!(text(&fake, RUN), r#""C:\Program Files\Slipcast\Slipcast.exe" --bandeja"#);
    assert_eq!(state.rules, [Rule::ours(fake.paths())]);
    let shortcuts = [(fake.paths().shortcut.clone(), true), (fake.paths().desktop.clone(), true)];
    assert_eq!(state.shortcuts, shortcuts.into(), "en el menú Inicio y en el escritorio");
    assert_eq!(number(&fake, POLICY), Some(1));
    // Al pulsar un aviso con la app cerrada, Windows la abre así y le dice qué se pulsó.
    assert_eq!(text(&fake, ACTIVATOR), r#""C:\Program Files\Slipcast\Slipcast.exe" --bandeja"#);

    assert_eq!(text(&fake, entry("DisplayName")), "Slipcast");
    assert_eq!(text(&fake, entry("DisplayVersion")), "0.1.0");
    assert_eq!(text(&fake, entry("DisplayIcon")), r"C:\Program Files\Slipcast\Slipcast.exe");
    assert_eq!(text(&fake, entry("InstallLocation")), r"C:\Program Files\Slipcast");
    assert_eq!(text(&fake, entry("UninstallString")), r#""C:\Program Files\Slipcast\Desinstalar.exe""#);
    assert_eq!(number(&fake, entry("EstimatedSize")), Some(5), "en KB");
    assert!(fake.lock().unwrap().is_some(), "la instalación siguiente puede empezar");
}

#[test]
fn instalar_dos_veces_deja_lo_mismo() {
    let fake = installed("0.1.0");
    let first = snapshot(&fake);
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    assert_eq!(snapshot(&fake), first);
}

#[test]
fn actualizar_conserva_los_dispositivos_y_cierra_la_app() {
    let fake = installed("0.1.0");
    let devices = fake.paths().data.join("dispositivos");
    fake.state.borrow_mut().files.insert(devices.clone(), b"moto g60".into());
    open_app(&fake);
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    assert_eq!(fake.running_version().unwrap(), b"host 0.2.0");
    let state = snapshot(&fake);
    assert_eq!(state.files[&devices], b"moto g60");
    assert!(state.processes.is_empty());
    assert_eq!(state.dirs.len(), 2, "no queda la versión anterior");
    assert_eq!(text(&fake, entry("DisplayVersion")), "0.2.0");
}

#[test]
fn si_falla_cualquier_paso_la_version_anterior_sigue_funcionando() {
    let expected = updated();
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = installed("0.1.0");
            open_app(&fake);
            let before = snapshot(&fake);
            fake.set_trap(trap(n));
            let result = run_install(&fake, "0.2.0", b"host 0.2.0");
            let context = format!("{:?}: {result:?}", trap(n));
            if fake.operations() <= n {
                assert!(n >= 40, "la prueba no recorre la instalación: {n}");
                break;
            }
            // Solo se perdona no poder borrar lo que sobra: ya lo hará el servicio.
            fake.set_trap(Trap::None);
            fake.settle_in();
            match result {
                Err(failure) => {
                    assert_eq!(failure.aftermath, Aftermath::Kept, "{context}");
                    assert_same(&snapshot(&fake), &before, &context);
                }
                Ok(()) => {
                    let [now, expected] =
                        [snapshot(&fake), expected.clone()].map(|s| without_desktop(&fake, s));
                    assert_same(&now, &expected, &context);
                }
            }
            assert!(fake.running_version().is_some(), "{context}");
        }
    }
}

#[test]
fn si_falla_la_primera_instalacion_no_queda_nada() {
    let expected = snapshot(&installed("0.1.0"));
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = Fake::default();
            let before = snapshot(&fake);
            fake.set_trap(trap(n));
            let result = run_install(&fake, "0.1.0", b"host 0.1.0");
            let context = format!("{:?}: {result:?}", trap(n));
            if fake.operations() <= n {
                assert!(n >= 50, "la prueba no recorre la instalación: {n}");
                break;
            }
            match result {
                Err(failure) => {
                    assert_eq!(failure.aftermath, Aftermath::Untouched, "{context}");
                    assert_same(&snapshot(&fake), &before, &context);
                }
                Ok(()) => {
                    let [now, expected] =
                        [snapshot(&fake), expected.clone()].map(|s| without_desktop(&fake, s));
                    assert_same(&now, &expected, &context);
                }
            }
        }
    }
}

#[test]
fn si_la_version_nueva_no_arranca_vuelve_la_anterior() {
    let fake = installed("0.1.0");
    let before = snapshot(&fake);
    let failure = run_install(&fake, "0.2.0", BROKEN).unwrap_err();
    assert_eq!(failure.aftermath, Aftermath::Kept);
    assert_same(&snapshot(&fake), &before, "");
    assert_eq!(fake.running_version().unwrap(), b"host 0.1.0");
}

/// La 0.4.4 no sabe atender los avisos por ese camino: con el acceso directo de la nueva, sus clics se perderían.
#[test]
fn al_volver_a_una_version_que_no_atendia_los_avisos_no_queda_rastro() {
    let old = || {
        let fake = installed("0.4.4");
        let mut state = fake.state.borrow_mut();
        state.registry.retain(|(key, _), _| !key.starts_with(ACTIVATOR_KEY));
        state.shortcuts.values_mut().for_each(|activator| *activator = false);
        drop(state);
        fake
    };
    let before = snapshot(&old());
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = old();
            fake.set_trap(trap(n));
            let result = run_install(&fake, "0.5.0", b"host 0.5.0");
            if fake.operations() <= n {
                break;
            }
            fake.set_trap(Trap::None);
            fake.settle_in();
            match result {
                Err(_) => assert_same(&snapshot(&fake), &before, &format!("{:?}", trap(n))),
                Ok(()) => assert!(snapshot(&fake).shortcuts[&fake.paths().shortcut]),
            }
        }
    }
}

#[test]
fn si_el_servicio_apuntaba_a_otro_sitio_vuelve_a_apuntar_alli() {
    let elsewhere = || {
        let fake = Fake::default();
        let exe = PathBuf::from(r"D:\dev\slipcast-host.exe");
        let command = format!("\"{}\" servicio", exe.display());
        let data = fake.paths().data.clone();
        let mut state = fake.state.borrow_mut();
        state.files.insert(exe, b"host de desarrollo".into());
        state.files.insert(data.join("identidad"), b"clave".into());
        state.dirs.insert(data, Access::Data);
        state.service = Some(Service { command, running: true });
        state.on_failure = OnFailure::Restart;
        drop(state);
        fake
    };
    let fake = elsewhere();
    let before = snapshot(&fake);
    run_install(&fake, "0.1.0", BROKEN).unwrap_err();
    assert_same(&snapshot(&fake), &before, "");
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    assert_eq!(fake.running_version().unwrap(), b"host 0.1.0");
}

/// La regla del firewall puede cambiar de una versión a otra. Y la luz puede volver a irse mientras se arregla.
#[test]
fn tras_un_corte_de_luz_arranca_sola_una_version_entera() {
    let expected = updated();
    let mut seen = std::collections::BTreeMap::<Vec<u8>, u32>::new();
    for n in each_operation() {
        let fake = installed("0.1.0");
        fake.state.borrow_mut().rules[0].ports = "5000".into();
        fake.set_trap(Trap::PowerOff(n));
        let result = run_install(&fake, "0.2.0", b"host 0.2.0");
        if fake.operations() <= n {
            assert!(n >= 50, "la prueba no recorre la instalación: {n}");
            break;
        }
        drop(result);
        let rules = snapshot(&fake).rules;
        assert!(rules.iter().any(|rule| rule.allow), "corte en {n}: el firewall quedó cerrado");
        let halfway = snapshot(&fake);
        for m in each_operation() {
            *fake.state.borrow_mut() = halfway.clone();
            fake.set_trap(Trap::PowerOff(m));
            fake.boot();
            let over = fake.operations() <= m;
            fake.reboot();
            let running =
                fake.running_version().unwrap_or_else(|| panic!("cortes en {n} y {m}: sin servicio"));
            *seen.entry(running).or_default() += 1;
            run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
            assert_same(&snapshot(&fake), &expected, &format!("cortes en {n} y {m}, y se repite"));
            if over {
                break;
            }
        }
    }
    println!("instalando a mano, {} parejas de cortes: {seen:?}", seen.values().sum::<u32>());
    assert_eq!(seen.len(), 2, "en unos queda la de antes y en otros la nueva");
}

/// Con la persona delante, igual: lo que no se pueda devolver a su sitio ahora lo devuelve el rescate en cuanto pueda.
#[test]
fn si_algo_retiene_una_carpeta_al_deshacer_lo_termina_el_rescate() {
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = installed("0.1.0");
            fake.set_trap(trap(n));
            let result = run_install(&fake, "0.2.0", &[b"host 0.2.0 ", BROKEN].concat());
            if fake.operations() <= n {
                assert!(n >= 60, "la prueba no recorre la instalación: {n}");
                break;
            }
            let context = format!("{:?}: {result:?}", trap(n));
            fake.set_trap(Trap::None);
            fake.let_the_rescue_work();
            fake.reboot();
            assert_eq!(fake.running_version().as_deref(), Some(&b"host 0.1.0"[..]), "{context}");
        }
    }
}

/// La persona abre otra vez el instalador mientras el rescate todavía espera a que suelten la carpeta. Si esta vez tampoco
/// funciona, la que vuelve es la buena, y no la que se quedó a medias.
#[test]
fn se_puede_reintentar_mientras_el_rescate_espera() {
    let mut waiting = 0;
    for n in each_operation() {
        let fake = installed("0.1.0");
        fake.set_trap(Trap::Before(n));
        drop(run_install(&fake, "0.2.0", &[b"host 0.2.0 ", BROKEN].concat()));
        if fake.operations() <= n {
            break;
        }
        fake.set_trap(Trap::None);
        let world = snapshot(&fake);
        let rescuing = world.service.is_some_and(|s| s.running && s.command == fake.paths().rescue_command());
        if !rescuing {
            continue;
        }
        waiting += 1;
        run_install(&fake, "0.3.0", &[b"host 0.3.0 ", BROKEN].concat()).unwrap_err();
        fake.let_the_rescue_work();
        assert_eq!(fake.running_version().as_deref(), Some(&b"host 0.1.0"[..]), "{n}");
        run_install(&fake, "0.3.0", b"host 0.3.0").unwrap();
        assert_eq!(fake.running_version().as_deref(), Some(&b"host 0.3.0"[..]), "{n}");
    }
    assert!(waiting > 0, "el rescate no llegó a esperar");
}

#[test]
fn si_tampoco_se_puede_deshacer_lo_dice() {
    let fake = installed("0.1.0");
    let mut seen = false;
    for n in 0..60 {
        fake.set_trap(Trap::PowerOff(n));
        let result = run_install(&fake, "0.2.0", b"host 0.2.0");
        seen |= matches!(result, Err(Failure { aftermath: Aftermath::Damaged(ref what), .. }) if !what.is_empty());
        fake.reboot();
    }
    assert!(seen);
}

#[test]
fn repara_lo_que_falte() {
    let whole = snapshot(&installed("0.1.0"));
    let damages: [fn(&mut State); 12] = [
        |s| s.registry.retain(|(key, _), _| !key.starts_with(ACTIVATOR_KEY)),
        |s| {
            let blocked = Rule { group: String::new(), allow: false, ..s.rules[0].clone() };
            s.rules.push(blocked);
        },
        |s| s.service = None,
        |s| s.service.as_mut().unwrap().running = false,
        |s| s.service.as_mut().unwrap().command = r#""C:\Program.exe" servicio"#.into(),
        |s| s.rules.clear(),
        |s| s.rules[0].enabled = false,
        |s| s.registry.retain(|(key, _), _| !key.ends_with("Run")),
        |s| s.registry.retain(|(key, _), _| !key.ends_with("System")),
        |s| s.files.retain(|path, _| !path.ends_with(HOST_EXE)),
        |s| s.files.retain(|path, _| !path.ends_with("adb.exe") && !path.ends_with(APP_EXE)),
        |s| s.files.retain(|path, _| path.ends_with("adb.exe") || path.ends_with("identidad")),
    ];
    let bytes = package("0.1.0", b"host 0.1.0");
    let package = Package::open(&bytes).unwrap();
    for (n, damage) in damages.into_iter().enumerate() {
        let fake = installed("0.1.0");
        damage(&mut fake.state.borrow_mut());
        let status = status(&fake).unwrap().unwrap();
        assert!(!status.complete, "daño {n} sin detectar");
        assert_eq!(next_action(Some(&status), Some(&package)), Action::Repair, "daño {n}");
        run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
        assert_same(&snapshot(&fake), &whole, &format!("daño {n}"));
    }
}

#[test]
fn el_estado_decide_la_accion() {
    let old = package("0.1.0", b"host 0.1.0");
    let old = Package::open(&old).unwrap();
    let rebuilt = package("0.1.0", b"otra compilacion");
    let rebuilt = Package::open(&rebuilt).unwrap();
    let new = package("0.10.0", b"host 0.10.0");
    let new = Package::open(&new).unwrap();

    let fake = Fake::default();
    assert_eq!(status(&fake).unwrap(), None);
    assert_eq!(next_action(None, Some(&old)), Action::Install);
    assert_eq!(next_action(None, None), Action::Nothing);

    let fake = installed("0.1.0");
    let now = status(&fake).unwrap().unwrap();
    assert_eq!((now.version.as_str(), now.complete), ("0.1.0", true));
    assert_eq!(next_action(Some(&now), Some(&old)), Action::Uninstall);
    assert_eq!(next_action(Some(&now), None), Action::Uninstall);
    assert_eq!(next_action(Some(&now), Some(&rebuilt)), Action::Update);
    assert_eq!(next_action(Some(&now), Some(&new)), Action::Update);

    let newer = Status { version: "0.9.0".into(), ..now };
    assert_eq!(next_action(Some(&newer), Some(&old)), Action::Newer);
    assert_eq!(next_action(Some(&newer), Some(&new)), Action::Update, "0.10 > 0.9");
}

#[test]
fn no_vuelve_a_una_version_mas_vieja() {
    let fake = installed("0.2.0");
    let before = snapshot(&fake);
    let failure = run_install(&fake, "0.1.0", b"host 0.1.0").unwrap_err();
    assert!(matches!(failure.error, SetupError::Newer(ref v) if v == "0.2.0"), "{failure:?}");
    assert_eq!(snapshot(&fake), before);
}

#[test]
fn antes_de_empezar_comprueba_que_puede() {
    let check = |prepare: &dyn Fn(&mut State), expected: &dyn Fn(&SetupError) -> bool| {
        let fake = Fake::default();
        prepare(&mut fake.state.borrow_mut());
        let before = snapshot(&fake);
        let failure = run_install(&fake, "0.1.0", b"host 0.1.0").unwrap_err();
        assert!(expected(&failure.error), "{failure:?}");
        assert_eq!(failure.aftermath, Aftermath::Untouched);
        assert_eq!(snapshot(&fake), before);
    };
    check(&|s| s.elevated = false, &|e| matches!(e, SetupError::NeedsAdmin));
    check(&|s| s.free_space = 4000, &|e| matches!(e, SetupError::NoSpace(1..)));
    let other = |s: &mut State| {
        s.dirs.insert(r"C:\Program Files\Slipcast".into(), Access::Program);
        s.files.insert(r"C:\Program Files\Slipcast\otro.exe".into(), b"otro programa".into());
    };
    check(&other, &|e| matches!(e, SetupError::FolderTaken(_)));

    let fake = Fake::default();
    let _other = fake.lock().unwrap().unwrap();
    let failure = run_install(&fake, "0.1.0", b"host 0.1.0").unwrap_err();
    assert!(matches!(failure.error, SetupError::Busy));
}

#[test]
fn quita_los_bloqueos_del_firewall_de_este_programa_y_no_los_ajenos() {
    let fake = Fake::default();
    let rule = |name: &str, program: &str, allow| Rule {
        name: name.into(),
        group: String::new(),
        program: program.into(),
        inbound: true,
        allow,
        enabled: true,
        protocol: 6,
        ports: "*".into(),
    };
    let foreign = [
        rule("Slipcast", r"C:\Program Files\Slipcast Studio\Slipcast.exe", false),
        rule("slipcast-host.exe", r"D:\dev\slipcast-host.exe", false),
        rule("Navegador", "", true),
    ];
    let blocks = [
        rule("slipcast-host.exe", r"c:\program files\slipcast\SLIPCAST-HOST.EXE", false),
        rule("slipcast-host.exe", r"C:\Program Files\Slipcast\slipcast-host.exe", true),
    ];
    fake.state.borrow_mut().rules = [&foreign[..], &blocks[..]].concat();
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    let ours = Rule::ours(fake.paths());
    assert_eq!((ours.protocol, ours.ports.as_str(), ours.allow), (17, "*", true), "del programa, sin puerto");
    assert_eq!(snapshot(&fake).rules, [&foreign[..], &[ours]].concat());

    uninstall(&fake, false, &mut |_| {}).unwrap();
    assert_eq!(snapshot(&fake).rules, foreign);
}

#[test]
fn sin_firewall_tambien_se_instala() {
    let fake = Fake::default();
    fake.state.borrow_mut().firewall_off = true;
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    assert!(status(&fake).unwrap().unwrap().complete);
    uninstall(&fake, false, &mut |_| {}).unwrap();
}

#[test]
fn el_acceso_directo_del_escritorio_se_pone_una_sola_vez() {
    let there = |fake: &Fake| fake.exists(&fake.paths().desktop);
    let fake = installed("0.1.0");
    // Quien viene de una versión que no lo ponía lo recibe con la siguiente, si llega a quedarse.
    let old = without_desktop(&fake, snapshot(&fake));
    *fake.state.borrow_mut() = old.clone();
    run_install(&fake, "0.2.0", BROKEN).unwrap_err();
    assert_same(&snapshot(&fake), &old, "la nueva no funciona");
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    assert!(there(&fake));

    // Quien lo borra no quiere verlo: ni falta nada ni vuelve.
    fake.remove_shortcut(&fake.paths().desktop).unwrap();
    assert!(status(&fake).unwrap().unwrap().complete);
    run_install(&fake, "0.3.0", b"host 0.3.0").unwrap();
    assert!(!there(&fake));

    // Instalar desde cero es empezar de nuevo.
    uninstall(&fake, true, &mut |_| {}).unwrap();
    run_install(&fake, "0.3.0", b"host 0.3.0").unwrap();
    assert!(there(&fake));
}

/// Hay antivirus que protegen el escritorio de los programas que no conocen.
#[test]
fn sin_poder_tocar_el_escritorio_se_instala_y_se_quita_igual() {
    let fake = Fake::default();
    fake.state.borrow_mut().desktop_guarded = true;
    let failure = run_install(&fake, "0.1.0", BROKEN).unwrap_err();
    assert_eq!(failure.aftermath, Aftermath::Untouched);
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    assert!(status(&fake).unwrap().unwrap().complete);
    assert!(!fake.exists(&fake.paths().desktop));
    fake.state.borrow_mut().desktop_guarded = false;
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    assert!(fake.exists(&fake.paths().desktop), "se vuelve a intentar con la siguiente");
    fake.state.borrow_mut().desktop_guarded = true;
    let whole = snapshot(&fake);
    for n in each_operation() {
        *fake.state.borrow_mut() = whole.clone();
        fake.set_trap(Trap::Before(n));
        let result = uninstall(&fake, false, &mut |_| {});
        if fake.operations() <= n {
            break;
        }
        if let Err(failure) = result {
            assert_eq!(failure.aftermath, Aftermath::Kept, "{n}: el icono sigue ahí y no falta nada");
        }
    }
    fake.set_trap(Trap::None);
    assert_eq!(status(&fake).unwrap(), None);
}

#[test]
fn no_se_fia_de_una_carpeta_de_datos_ajena() {
    let fake = Fake::default();
    let planted = fake.paths().data.join("dispositivos");
    fake.state.borrow_mut().dirs.insert(fake.paths().data.clone(), Access::Anyone);
    fake.state.borrow_mut().files.insert(planted.clone(), b"celular de otro".into());
    run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
    let state = snapshot(&fake);
    assert_eq!(state.dirs[&fake.paths().data], Access::Data);
    assert!(!state.files.contains_key(&planted));
}

#[test]
fn desinstalar_no_deja_nada() {
    let clean = snapshot(&Fake::default());
    let fake = installed("0.1.0");
    open_app(&fake);
    let others = [r"C:\Program Files\Slipcast Studio\Slipcast.exe", r"C:\Windows\explorer.exe"];
    let others = others.map(|exe| (1, PathBuf::from(exe)));
    fake.state.borrow_mut().processes.extend(others.clone());
    fake.write_value(RUN_APPROVED, Some(&Data::Binary(vec![3; 12]))).unwrap();
    assert_eq!(uninstall(&fake, false, &mut |_| {}).unwrap(), Leftovers::default());
    let state = snapshot(&fake);
    assert_eq!(state.processes, others, "solo cierra lo suyo");
    assert!(state.cloud_forgotten);
    assert_same(&state, &clean, "");
    uninstall(&fake, false, &mut |_| {}).unwrap();
    assert_same(&snapshot(&fake), &clean, "repetir no hace daño");
}

#[test]
fn desinstalar_conserva_los_dispositivos_si_se_pide() {
    let fake = installed("0.1.0");
    // Lo de las versiones no: es de esta instalación.
    let paths = fake.paths().clone();
    fake.state.borrow_mut().files.extend([(paths.state(), b"{}".into()), (paths.kept_data(), b"x".into())]);
    uninstall(&fake, true, &mut |_| {}).unwrap();
    let state = snapshot(&fake);
    assert_eq!(state.dirs, [(paths.data.clone(), Access::Data)].into());
    assert_eq!(state.files.into_keys().collect::<Vec<_>>(), [paths.data.join("identidad")]);
    assert!(!state.cloud_forgotten, "sus celulares siguen contando con este PC");
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    assert_same(&snapshot(&fake), &updated(), "como si nunca se hubiera quitado");
}

#[test]
fn lo_que_el_desinstalador_no_puede_borrar_lo_borra_windows() {
    let clean = snapshot(&Fake::default());
    let fake = installed("0.1.0");
    fake.state.borrow_mut().installer = fake.paths().uninstaller();
    let leftovers = uninstall(&fake, false, &mut |_| {}).unwrap();
    assert_eq!(leftovers, Leftovers { at_boot: true, stuck: Vec::new() });
    assert!(!fake.exists(&fake.paths().program), "la carpeta ya no está aunque siga en marcha");
    assert_eq!(snapshot(&fake).files.len(), 1, "solo queda su propio ejecutable");
    fake.state.borrow_mut().installer = clean.installer.clone();
    let halfway = snapshot(&fake);
    fake.reboot();
    assert_same(&snapshot(&fake), &clean, "");

    // Y si antes de reiniciar se vuelve a instalar, ese encargo no le quita nada.
    *fake.state.borrow_mut() = halfway;
    run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
    fake.reboot();
    assert_same(&snapshot(&fake), &updated(), "");
}

/// Encargarle esa a Windows sería peor: al arrancar podría ser ya la de otra instalación.
#[test]
fn si_otro_programa_retiene_los_datos_lo_dice() {
    let fake = installed("0.1.0");
    let data = fake.paths().data.clone();
    fake.state.borrow_mut().held = Some(data.join("identidad"));
    let leftovers = uninstall(&fake, false, &mut |_| {}).unwrap();
    assert_eq!(leftovers, Leftovers { at_boot: false, stuck: vec![data] });
    assert!(snapshot(&fake).at_boot.is_empty());
}

#[test]
fn si_falla_desinstalar_todo_sigue_instalado() {
    let clean = snapshot(&Fake::default());
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = installed("0.1.0");
            let before = snapshot(&fake);
            fake.set_trap(trap(n));
            let result = uninstall(&fake, false, &mut |_| {});
            let context = format!("{:?}: {result:?}", trap(n));
            if fake.operations() <= n {
                assert!(n > 20, "la prueba no recorre la desinstalación");
                break;
            }
            match result {
                Err(failure) => {
                    assert_eq!(failure.aftermath, Aftermath::Kept, "{context}");
                    assert_same(&snapshot(&fake), &before, &context);
                }
                Ok(leftovers) => {
                    fake.reboot();
                    let mut now = without_desktop(&fake, snapshot(&fake));
                    // Lo que no se pudo borrar lo sabe la persona.
                    for dir in &leftovers.stuck {
                        now.dirs.remove(dir);
                        now.files.retain(|file, _| !is_inside(dir, file));
                    }
                    assert_same(&now, &clean, &context);
                }
            }
        }
    }
}

#[test]
fn una_desinstalacion_cortada_se_puede_terminar_o_reparar() {
    let whole = snapshot(&installed("0.1.0"));
    let clean = snapshot(&Fake::default());
    for n in each_operation() {
        let fake = installed("0.1.0");
        fake.set_trap(Trap::PowerOff(n));
        let _ = uninstall(&fake, false, &mut |_| {});
        if fake.operations() <= n {
            break;
        }
        // Mientras siga en Aplicaciones instaladas, su desinstalador está donde Windows lo busca.
        let listed = snapshot(&fake).registry.contains_key(&(entry("").key.into(), "UninstallString".into()));
        assert!(!listed || fake.exists(&fake.paths().uninstaller()), "corte en {n}");
        fake.reboot();
        let halfway = snapshot(&fake);
        uninstall(&fake, false, &mut |_| {}).unwrap();
        assert_same(&snapshot(&fake), &clean, &format!("corte en {n}, se desinstala otra vez"));
        *fake.state.borrow_mut() = halfway;
        run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
        let now = snapshot(&fake);
        assert_eq!(
            (now.dirs, now.files, now.service),
            (whole.dirs.clone(), whole.files.clone(), whole.service.clone())
        );
    }
}

#[test]
fn ctrl_alt_supr_respeta_lo_que_ya_habia() {
    // Valor previo, con Slipcast instalado y tras quitarlo: el bit 1 son los servicios; el 2, accesibilidad.
    for (before, with, after) in [
        (None, 1, None),
        (Some(0), 1, None),
        (Some(1), 1, Some(1)),
        (Some(2), 3, Some(2)),
        (Some(3), 3, Some(3)),
    ] {
        let fake = Fake::default();
        fake.write_value(POLICY, before.map(Data::Number).as_ref()).unwrap();
        run_install(&fake, "0.1.0", b"host 0.1.0").unwrap();
        run_install(&fake, "0.2.0", b"host 0.2.0").unwrap();
        assert_eq!(number(&fake, POLICY), Some(with), "{before:?}");
        uninstall(&fake, false, &mut |_| {}).unwrap();
        assert_eq!(number(&fake, POLICY), after, "{before:?}");
    }
}

#[test]
fn el_progreso_avanza_hasta_el_final() {
    let fake = Fake::default();
    let bytes = package("0.1.0", b"host 0.1.0");
    let package = Package::open(&bytes).unwrap();
    let mut seen: Vec<Progress> = Vec::new();
    install(&fake, &package, &mut |p| seen.push(p)).unwrap();
    assert!(seen.windows(2).all(|w| w[0].percent <= w[1].percent), "{seen:?}");
    assert_eq!(seen.last().unwrap().percent, 100);
    assert!(seen.iter().filter(|p| p.step == Step::Copying).count() > 3, "avanza mientras copia");
    assert!(seen.iter().all(|p| p.step != Step::Closing), "no hay nada que cerrar la primera vez");
    seen.clear();
    uninstall(&fake, false, &mut |p| seen.push(p)).unwrap();
    assert!(seen.windows(2).all(|w| w[0].percent <= w[1].percent), "{seen:?}");
    assert_eq!(seen.last().unwrap().percent, 100);
}

/// Lo que enseña el instalador. En cada idioma, una frase entera con su dato.
#[test]
fn cada_fallo_se_dice_en_los_dos_idiomas() {
    let folder = || PathBuf::from(r"C:\Program Files\Slipcast");
    for (error, data) in [
        (SetupError::NeedsAdmin, ""),
        (SetupError::Busy, ""),
        (SetupError::Newer("0.6.0".into()), "0.6.0"),
        (SetupError::NoSpace(120), "120"),
        (SetupError::FolderTaken(folder()), r"C:\Program Files\Slipcast"),
        (SetupError::Incomplete(folder()), r"C:\Program Files\Slipcast"),
    ] {
        let [spanish, english] = Language::ALL.map(|language| error.text(language));
        assert_ne!(spanish, english);
        for text in [&spanish, &english] {
            assert!(text.ends_with('.') && text.contains(data), "{text}");
        }
        assert_eq!(error.to_string(), spanish, "nadie dijo otra cosa: el servicio sigue anotando en español");
    }
}
