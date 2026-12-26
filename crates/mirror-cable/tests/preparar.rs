//! La preparación completa contra un adb de mentira (`mentira/adb.rs`) y un celular simulado
//! (`mentira/mundo.rs`). Ninguna prueba usa un celular ni el adb del equipo.
#![cfg(windows)]

#[path = "mentira/mundo.rs"]
mod mundo;
#[path = "mentira/televisor.rs"]
mod televisor;

use mirror_cable::{
    Absent, Brand, Cable, CableError, Connected, Detection, Door, Item, News, Order, Progress, Report, Role,
    Step,
};
use mirror_proto::pairing::PairInvite;
use mirror_proto::DeviceId;
use mundo::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

static NEVER: AtomicBool = AtomicBool::new(false);

/// Una carpeta propia con su adb de mentira, su celular y su APK. Lleva espacio y eñe a propósito.
struct Bench(PathBuf);

impl Bench {
    fn new(phones: Vec<Phone>) -> Self {
        static HOSTILE: Once = Once::new();
        HOSTILE.call_once(|| {
            // Lo que otras herramientas pueden dejar puesto y desviaría las órdenes a otro servidor o celular.
            for (name, value) in [
                ("ADB_SERVER_SOCKET", "tcp:5037"),
                ("ANDROID_ADB_SERVER_PORT", "5037"),
                ("ANDROID_SERIAL", "OTRO"),
                ("ADB_TRACE", "all"),
            ] {
                std::env::set_var(name, value);
            }
        });
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("cable ñ {}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&folder).unwrap();
        let fake = env!("CARGO_BIN_EXE_adb-de-mentira");
        fs::hard_link(fake, folder.join("adb.exe"))
            .or_else(|_| fs::copy(fake, folder.join("adb.exe")).map(drop))
            .unwrap();
        fs::write(folder.join("Slipcast.apk"), apk("propia", 1)).unwrap();
        save(&folder.join(WORLD), &World { phones, ..World::default() });
        Self(folder)
    }

    fn one(phone: Phone) -> Self {
        Self::new(vec![phone])
    }

    fn rules(self, rules: impl IntoIterator<Item = Rule>) -> Self {
        let mut world = self.world();
        world.rules.extend(rules);
        save(&self.0.join(WORLD), &world);
        self
    }

    fn cable(&self) -> Cable {
        Cable::open(&self.0.join("adb.exe"), &self.0.join("datos"), &NEVER).unwrap()
    }

    /// Lo prepara entero con una invitación correcta.
    fn prepare(&self) -> Result<Report, CableError> {
        self.prepare_with(false, invitation())
    }

    fn prepare_with(&self, replace: bool, invite: String) -> Result<Report, CableError> {
        let apk = self.0.join("Slipcast.apk");
        let role = Role::Phone;
        let order = Order { serial: "ZY22FAKE01", apk: &apk, replace, role, cancel: &AtomicBool::new(false) };
        self.cable().prepare(&order, || Ok(invite.clone()), |_| {})
    }

    fn world(&self) -> World {
        load(&self.0.join(WORLD))
    }

    fn phone(&self) -> Phone {
        self.world().phones.remove(0)
    }

    fn app(&self) -> App {
        self.phone().app.expect("la app debería seguir instalada")
    }

    fn calls(&self) -> Vec<Call> {
        let text = fs::read_to_string(self.0.join(CALLS)).unwrap_or_default();
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    /// Lo que se le pidió a la consola del celular, en orden.
    fn orders(&self) -> Vec<String> {
        let line = |call: Call| match call {
            Call::Started { args, .. } => {
                args.join(" ").split_once(" shell ").map(|(_, line)| line.to_owned())
            }
            _ => None,
        };
        self.calls().into_iter().filter_map(line).collect()
    }

    /// Cuántas órdenes contenían este fragmento.
    fn count(&self, fragment: &str) -> usize {
        self.pids(fragment).len()
    }

    /// Procesos iniciados con este fragmento en su orden.
    fn pids(&self, fragment: &str) -> Vec<u32> {
        let matching = |call: Call| match call {
            Call::Started { pid, args, .. } if args.join(" ").contains(fragment) => Some(pid),
            _ => None,
        };
        self.calls().into_iter().filter_map(matching).collect()
    }

    /// Las que acabaron mal. Windows repite los números de proceso: cada final es de la última que empezó con el
    /// suyo.
    fn failed(&self) -> Vec<String> {
        let (mut running, mut failed) = (HashMap::new(), Vec::new());
        for call in self.calls() {
            match call {
                Call::Started { pid, args, .. } => _ = running.insert(pid, args.join(" ")),
                Call::Ended { pid, code } => failed.extend(running.remove(&pid).filter(|_| code != 0)),
            }
        }
        failed
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Cada invitación sirve una sola vez, así que cada prueba y cada repetición usan una nueva.
fn invitation() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mut secret = [4; 16];
    secret[..4].copy_from_slice(&NEXT.fetch_add(1, Relaxed).to_le_bytes());
    let DeviceId(id) = DeviceId::from_public_key(&PC_KEY);
    let invite = PairInvite {
        cable: true,
        secret,
        pc: std::array::from_fn(|i| id[i]),
        ips: vec!["192.168.1.10".parse().unwrap()],
        port: mirror_proto::PC_PORT,
    };
    invite.to_text()
}

fn pc_id() -> String {
    DeviceId::from_public_key(&PC_KEY).to_string()
}

fn installed(phone: Phone, signer: &str, version: u32) -> Phone {
    let app = App {
        signer: signer.into(),
        version,
        notifications: true,
        paired: vec!["viejo".into()],
        ..App::default()
    };
    Phone { app: Some(app), ..phone }
}

fn problem(report: &Report, item: Item) -> Option<&str> {
    let check = report.checks.iter().find(|c| c.item == item).unwrap_or_else(|| panic!("falta {item:?}"));
    check.problem.as_deref()
}

/// Espera a que el proceso termine. No existe: ya terminó.
fn is_gone(pid: u32, wait: Duration) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
        let gone = WaitForSingleObject(process, wait.as_millis() as u32).0 == 0;
        let _ = CloseHandle(process);
        gone
    }
}

fn kill(pid: u32) {
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, false, pid).unwrap();
        TerminateProcess(process, 9).unwrap();
        let _ = CloseHandle(process);
    }
}

/// La ventana lo usa desde un hilo de trabajo y lo suelta desde otro.
const _: fn() = || {
    fn shareable<T: Send + Sync>() {}
    shareable::<Cable>();
};

#[test]
fn queda_listo_a_la_primera_en_cada_android() {
    for (sdk, release) in [(30, "11"), (31, "12"), (34, "14"), (36, "16")] {
        let bench = Bench::one(Phone::new(sdk));
        let report = bench.prepare().unwrap();
        assert!(report.ready(), "Android {release}: {report:?}");
        assert_eq!((report.phone.model.as_str(), report.phone.android.as_str()), ("moto g(60)", release));
        assert_eq!(report.app_version, "0.1.1");
        assert_eq!(report.checks.len(), 7, "se informa de cada permiso y del emparejamiento");

        let app = bench.app();
        assert_eq!(app.crashes, 0, "Android {release} cerró la app por iniciar su servicio antes de tiempo");
        assert_eq!(app.paired, [pc_id()]);
        assert_eq!(bench.failed(), Vec::<String>::new(), "Android {release}");
        // El teclado propio solo hace falta hasta Android 12.
        assert_eq!(bench.phone().keyboards.contains(&component(KEYBOARD)), sdk < 33);
    }
}

#[test]
fn repetirlo_no_dana_nada() {
    let bench = Bench::one(Phone::new(31));
    assert!(bench.prepare().unwrap().ready());
    let before = bench.phone();
    assert!(bench.prepare().unwrap().ready());
    let after = bench.phone();
    assert_eq!(after.accessibility, before.accessibility);
    assert_eq!(after.keyboards, before.keyboards);
    assert_eq!(after.app.unwrap().paired, before.app.unwrap().paired);
    assert_eq!(bench.count("uninstall"), 0);
}

/// Si no, Android la optimiza por la noche, y hasta entonces abre más despacio.
#[test]
fn recien_instalada_queda_compilada_antes_de_abrirla() {
    for phone in [Phone::new(34), installed(Phone::new(34), "propia", 1)] {
        let bench = Bench::one(phone);
        assert!(bench.prepare().unwrap().ready());
        assert!(bench.app().compiled);
        let position = |fragment| {
            let has =
                |call: &Call| matches!(call, Call::Started { args, .. } if args.join(" ").contains(fragment));
            bench.calls().iter().position(has).unwrap()
        };
        assert!(position("package compile") < position("am start"));
    }
}

/// Hay fabricantes que quitan esa orden, y celulares que tardan mucho: no es motivo para no terminar.
#[test]
fn si_el_celular_no_la_compila_todo_sigue_igual() {
    let refused = Rule {
        err: "cmd: Can't find service: package\n".into(),
        code: 20,
        ..Rule::always("package compile")
    };
    let endless = Rule { delay_ms: 60_000, ..Rule::always("package compile") };
    for rule in [refused, endless] {
        let bench = Bench::one(Phone::new(31)).rules([rule]);
        let start = Instant::now();
        assert!(bench.prepare().unwrap().ready());
        assert!(!bench.app().compiled && start.elapsed() < Duration::from_secs(40));
    }
}

#[test]
fn los_pasos_se_anuncian_en_orden() {
    let bench = Bench::one(Phone::new(31));
    let steps = RefCell::new(Vec::new());
    let apk = bench.0.join("Slipcast.apk");
    let order = Order {
        serial: "ZY22FAKE01",
        apk: &apk,
        replace: false,
        role: Role::Phone,
        cancel: &AtomicBool::new(false),
    };
    bench.cable().prepare(&order, || Ok(invitation()), |p| steps.borrow_mut().push(p.step)).unwrap();
    assert_eq!(steps.into_inner(), [Step::Find, Step::Install, Step::Grant, Step::Pair]);
}

/// Vence a los 120 s: pedirla antes de instalar la gastaría esperando.
#[test]
fn la_invitacion_se_pide_cuando_la_app_ya_contesta() {
    let bench = Bench::one(Phone::new(34));
    let apk = bench.0.join("Slipcast.apk");
    let order = Order {
        serial: "ZY22FAKE01",
        apk: &apk,
        replace: false,
        role: Role::Phone,
        cancel: &AtomicBool::new(false),
    };
    let ask = || {
        let app = bench.app();
        assert!(app.visible && app.secure_settings && app.capture);
        assert_eq!(app.binding, 0, "la accesibilidad todavía no estaba en marcha");
        assert!(bench.count("dev.mirror.REPARAR") > 0);
        assert_eq!(bench.count("dev.mirror.EMPAREJAR"), 0);
        Ok(invitation())
    };
    assert!(bench.cable().prepare(&order, ask, |_| {}).unwrap().ready());
}

#[test]
fn la_invitacion_llega_intacta() {
    for text in [
        r#"comi'lla "doble" $(reboot) `id` ; rm -rf /sdcard && echo $HOME \ fin\"#,
        "ñandú 🙂 *?[a] %PATH% ^ | < > ~ #",
        "línea1\nlínea2",
        "--es otra cosa",
        "'; am force-stop dev.mirror.app; '",
        r#"\"\\"#,
        // Con todas las letras raras que puede llevar una de verdad, salvo que a esta le falta algo.
        "SLIPCAST1:0 $%*+-./:Z",
    ] {
        let bench = Bench::one(Phone::new(31));
        let report = bench.prepare_with(false, text.into()).unwrap();
        assert_eq!(bench.app().invite.as_deref(), Some(text));
        assert_eq!(
            problem(&report, Item::Pairing),
            Some("No se pudo unir. El celular no entendió el código de este PC. Repite.")
        );
        assert_eq!(bench.failed(), Vec::<String>::new(), "nada más debe ejecutarse");
    }
}

/// Lleva la clave para emparejar. No debe quedar escrita ni si el celular la repite al quejarse.
#[test]
fn la_invitacion_nunca_se_registra() {
    struct Notes(Mutex<Vec<String>>);
    impl log::Log for Notes {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            self.0.lock().unwrap().push(record.args().to_string());
        }
        fn flush(&self) {}
    }
    static NOTES: Notes = Notes(Mutex::new(Vec::new()));
    log::set_logger(&NOTES).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let secret = "SECRETO'1234";
    let complaint = |code| Rule {
        out: format!("Broadcasting: {secret}\n"),
        err: format!("\njava.lang.IllegalArgumentException: Unknown option: {secret}\n"),
        code,
        ..Rule::always("dev.mirror.EMPAREJAR")
    };
    for code in [0, 255] {
        let bench = Bench::one(Phone::new(31)).rules([complaint(code)]);
        let report = bench.prepare_with(false, secret.into()).unwrap();
        assert!(problem(&report, Item::Pairing).is_some());
        assert_eq!(bench.count("SECRETO"), 1);
        let log = fs::read_to_string(bench.0.join("datos").join("adb.log")).unwrap();
        assert!(!log.contains("SECRETO"));
    }
    let notes = NOTES.0.lock().unwrap();
    assert!(notes.iter().any(|note| note.contains("am broadcast")), "no se está mirando el registro");
    assert!(!notes.iter().any(|note| note.contains("SECRETO")), "{notes:#?}");
}

#[test]
fn la_accesibilidad_se_amplia_sin_tocar_la_de_otros() {
    let ours = component(INPUT_SERVICE);
    // Ya estaba, escrito de la otra forma que admite Android.
    let already = format!("{PACKAGE}/dev.mirror.app.{INPUT_SERVICE}:com.a/.B");
    for (before, after) in [
        (Some("com.a/.B$C:com.d/com.d.E"), format!("com.a/.B$C:com.d/com.d.E:{ours}")),
        (Some(""), ours.clone()),
        (None, ours),
        (Some(&already), already.clone()),
    ] {
        let bench = Bench::one(Phone { accessibility: before.map(Into::into), ..Phone::new(31) });
        assert!(bench.prepare().unwrap().ready());
        assert_eq!(bench.phone().accessibility, Some(after));
    }
}

/// Escribir sin saber lo que había apagaría los servicios de accesibilidad de la persona.
#[test]
fn si_no_se_puede_leer_la_lista_no_se_escribe() {
    for (out, code) in [("", 255), ("cmd: Failure calling service settings: Broken pipe (32)\n", 0)] {
        let read = Rule {
            out: out.into(),
            code,
            ..Rule::always("settings get secure enabled_accessibility_services")
        };
        // Ni la app puede: si no, lo haría ella, que sí la lee.
        let powerless = Rule::always("WRITE_SECURE_SETTINGS");
        let phone = Phone { accessibility: Some("com.a/.B".into()), ..Phone::new(31) };
        let bench = Bench::one(phone).rules([read, powerless]);
        let report = bench.prepare().unwrap();
        assert_eq!(bench.phone().accessibility.as_deref(), Some("com.a/.B"));
        assert_eq!(bench.count("settings put"), 0);
        assert!(problem(&report, Item::Accessibility).unwrap().contains("Accesibilidad"));
    }
}

#[test]
fn detecta_cada_estado() {
    let in_state = |state: &str| Phone { state: state.into(), ..Phone::new(31) };
    let detect = |phones: Vec<Phone>| Bench::new(phones).cable().detect(&NEVER).unwrap();

    let Detection::None(_) = detect(vec![]) else { panic!() };
    for state in ["unauthorized", "authorizing"] {
        let found = detect(vec![in_state(state)]);
        assert_eq!(found, Detection::One(Connected::Unauthorized { serial: "ZY22FAKE01".into() }));
        assert!(found.help().unwrap().text.contains("«Permitir»"));
    }
    for state in ["offline", "connecting", "recovery", "no permissions; see [http://x]"] {
        let found = detect(vec![in_state(state)]);
        assert_eq!(found, Detection::One(Connected::Offline { serial: "ZY22FAKE01".into() }));
        assert!(found.help().is_some());
    }

    let found = detect(vec![in_state("device")]);
    let Detection::One(Connected::Ready(phone)) = &found else { panic!("{found:?}") };
    assert_eq!((phone.serial.as_str(), phone.model.as_str()), ("ZY22FAKE01", "moto g(60)"));
    assert_eq!((phone.android.as_str(), phone.sdk), ("12", 31));
    assert_eq!(found.help(), None);

    let other = Phone { serial: "R58M".into(), model: "SM-G991B".into(), ..Phone::new(34) };
    let locked = Phone { serial: "0123456789ABCDEF".into(), ..in_state("unauthorized") };
    let found = detect(vec![in_state("device"), other, locked]);
    let Detection::Several(phones) = &found else { panic!("{found:?}") };
    assert_eq!(phones.len(), 3);
    assert!(matches!(&phones[1], Connected::Ready(p) if p.model == "SM-G991B" && p.android == "14"));
    assert!(matches!(&phones[2], Connected::Unauthorized { serial } if serial == "0123456789ABCDEF"));
    assert!(found.help().unwrap().text.contains("más de un celular"));
}

/// Visto con un moto g60: no contestaba hasta que se le reinició la conexión, y entonces pidió permiso.
#[test]
fn a_un_celular_que_se_quedo_a_medias_se_le_reinicia_la_conexion() {
    let bench = Bench::one(Phone { state: "offline".into(), ..Phone::new(34) });
    let cable = bench.cable();
    let start = Instant::now();
    while let Detection::One(Connected::Offline { .. }) = cable.detect(&NEVER).unwrap() {
        assert!(start.elapsed() < Duration::from_secs(8), "nadie lo reinició");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(matches!(cable.detect(&NEVER).unwrap(), Detection::One(Connected::Unauthorized { .. })));
    assert!(start.elapsed() > Duration::from_secs(2), "primero se le da tiempo");
    assert_eq!(bench.count("reconnect offline"), 1);
}

/// El modelo lo pone el fabricante: se muestra, nunca se ejecuta ni descuadra la ventana.
#[test]
fn el_modelo_es_solo_texto() {
    let model = "moto\u{1b}[2J\u{7} $(reboot) <b>".to_owned() + &"x".repeat(500);
    let bench = Bench::one(Phone { model, ..Phone::new(31) });
    let Detection::One(Connected::Ready(phone)) = bench.cable().detect(&NEVER).unwrap() else { panic!() };
    assert!(phone.model.starts_with("moto[2J $(reboot) <b>xxx"), "{}", phone.model);
    assert!(phone.model.chars().count() <= 64);
    assert!(bench.prepare().unwrap().ready());
    assert_eq!(bench.failed(), Vec::<String>::new());
}

#[test]
fn con_firma_distinta_no_desinstala_sin_confirmacion() {
    for sdk in [30, 31, 34, 36] {
        let bench = Bench::one(installed(Phone::new(sdk), "ajena", 1));
        assert_eq!(bench.prepare().unwrap_err(), CableError::SignatureMismatch);
        assert_eq!(bench.count("uninstall"), 0);
        assert_eq!(bench.app().paired, ["viejo"], "nada debe haberse borrado");

        let report = bench.prepare_with(true, invitation()).unwrap();
        assert!(report.ready(), "{report:?}");
        assert_eq!(bench.count("uninstall"), 1);
        assert_eq!(bench.app().signer, "propia");
    }
}

/// Con la confirmación dada, si la firma coincide se actualiza y se conserva todo.
#[test]
fn reemplazar_solo_desinstala_si_hace_falta() {
    let bench = Bench::one(installed(Phone::new(31), "propia", 1));
    assert!(bench.prepare_with(true, invitation()).unwrap().ready());
    assert_eq!(bench.count("uninstall"), 0);
    assert_eq!(bench.app().paired.len(), 2);
}

/// Quien ya tenía la app pudo haberle negado las notificaciones; desde Android 13 son un permiso.
#[test]
fn concede_las_notificaciones_que_se_habian_negado() {
    let mut phone = installed(Phone::new(34), "propia", 1);
    phone.app.as_mut().unwrap().notifications = false;
    let bench = Bench::one(phone);
    assert!(bench.prepare().unwrap().ready());
    assert!(bench.app().notifications);
}

#[test]
fn una_version_mas_nueva_se_conserva() {
    let bench = Bench::one(installed(Phone::new(34), "propia", 7));
    let report = bench.prepare().unwrap();
    assert!(report.ready());
    assert_eq!(report.app_version, "0.1.7");
}

#[test]
fn cada_fallo_de_instalacion_se_explica() {
    let failure = |why: &str| Rule {
        out: format!("Performing Push Install\nFailure [{why}]\n"),
        code: 1,
        ..Rule::once("install")
    };
    let thrown = |what: &str| {
        Rule {
        out: "Performing Push Install\n".into(),
        err: format!("\nException occurred while executing 'install':\n{what}\n\tat android.util.ExceptionUtils.wrap(ExceptionUtils.java:34)\n"),
        code: 255,
        ..Rule::once("install")
    }
    };
    let no_space =
        "android.os.ParcelableException: java.io.IOException: Requested internal only, but not enough space";
    let upgrade = "android.os.ParcelableException: java.io.IOException: Not enough space on existing volume null for com.getslipcast.app upgrade";
    let blocked = CableError::InstallBlocked(Brand::named("motorola").unwrap());
    let copy = "adb: error: failed to copy 'D:\\Slipcast.apk' to '/data/local/tmp/Slipcast.apk': remote write failed: No space left on device\n";
    for (rule, expected) in [
        (thrown(no_space), CableError::NoSpace),
        (thrown(upgrade), CableError::NoSpace),
        (
            failure("INSTALL_FAILED_INSUFFICIENT_STORAGE: Failed to override installation location"),
            CableError::NoSpace,
        ),
        (Rule { err: copy.into(), code: 1, ..Rule::once("install") }, CableError::NoSpace),
        (failure("INSTALL_FAILED_USER_RESTRICTED: Install canceled by user"), blocked.clone()),
        (failure("INSTALL_FAILED_VERIFICATION_FAILURE"), blocked.clone()),
        (failure("INSTALL_FAILED_ABORTED: User rejected permissions"), blocked.clone()),
        (thrown("java.lang.SecurityException: User restriction prevents installing"), blocked),
        (
            failure("INSTALL_FAILED_NO_MATCHING_ABIS: Failed to extract native libraries, res=-113"),
            CableError::Not64Bits,
        ),
        (
            failure("INSTALL_PARSE_FAILED_NOT_APK: Failed to parse /data/app/vmdl1.tmp/base.apk"),
            CableError::ApkDamaged,
        ),
        (
            failure("INSTALL_FAILED_INTERNAL_ERROR: Session relinquished"),
            CableError::InstallFailed("INSTALL_FAILED_INTERNAL_ERROR".into()),
        ),
    ] {
        let bench = Bench::one(Phone::new(31)).rules([rule.clone()]);
        assert_eq!(bench.prepare().unwrap_err(), expected, "{rule:?}");
        assert!(bench.phone().app.is_none());
        assert!(bench.prepare().unwrap().ready(), "resuelto el motivo, repetir debe bastar");
    }

    let bench = Bench::one(Phone::new(29));
    assert_eq!(bench.prepare().unwrap_err(), CableError::AndroidTooOld("10".into()));
}

/// Xiaomi, OPPO y otros quitan a adb permisos que en Android sí tiene.
fn refusals() -> [Rule; 3] {
    let refuse = |order: &str, command: &str, what: &str| {
        Rule {
        err: format!("\nException occurred while executing '{command}':\njava.lang.SecurityException: {what}\n\tat android.app.ContextImpl.enforce(ContextImpl.java:2102)\n"),
        code: 255,
        ..Rule::always(order)
    }
    };
    [
        refuse("pm grant", "grant", "grantRuntimePermission: Neither user 2000 nor current process has android.permission.GRANT_RUNTIME_PERMISSIONS."),
        refuse("appops set", "set", "uid 2000 does not have android.permission.MANAGE_APP_OPS_MODES."),
        refuse("settings put", "put", "Permission denial: writing to settings requires:android.permission.WRITE_SECURE_SETTINGS"),
    ]
}

/// En un Motorola, con las palabras de siempre.
#[test]
fn lo_que_el_fabricante_no_deja_se_explica_y_lo_demas_sigue() {
    let bench = Bench::one(Phone::new(31)).rules(refusals());
    let report = bench.prepare().unwrap();
    assert!(!report.ready());
    assert!(report.blocked().is_empty());
    for (item, by_hand) in [
        (
            Item::SecureSettings,
            "Falta el permiso para que Slipcast se repare solo: si el celular apaga la accesibilidad, habrá que volver a activarla a mano.",
        ),
        (
            Item::Capture,
            "Falta el permiso para mostrar la pantalla sin preguntar: el celular pedirá aceptarlo cuando quieras verlo desde el PC.",
        ),
        (
            Item::Accessibility,
            "Falta el permiso para manejar el celular. En el celular, abre Ajustes > Accesibilidad > Slipcast y actívalo; si ya lo está, apágalo y enciéndelo otra vez.",
        ),
    ] {
        let again = "Este celular no dejó concederlo por cable; para intentarlo otra vez, en Opciones para desarrolladores activa «Depuración USB (ajustes de seguridad)» o desactiva «Supervisión de permisos».";
        assert_eq!(problem(&report, item), Some(format!("{by_hand} {again}").as_str()));
    }
    for item in [Item::Battery, Item::Notifications, Item::Keyboard, Item::Pairing] {
        assert_eq!(problem(&report, item), None);
    }
}

/// Con una sola causa, una sola explicación: la de su marca, o la general si la suya no dice nada de esto.
#[test]
fn si_un_celular_con_guia_se_niega_se_explica_una_vez() {
    for (manufacturer, brand, how) in [
        ("Xiaomi", "POCO", "activa «Depuración USB (ajustes de seguridad)»"),
        ("OnePlus", "OnePlus", "activa «Desactivar supervisión de permisos»"),
        ("vivo", "iQOO", "la que aparezca"),
        ("HMD Global", "Nokia", "la que aparezca"),
    ] {
        let bench = Bench::one(Phone::new(34).of(manufacturer, brand)).rules(refusals());
        let start = Instant::now();
        let report = bench.prepare().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "esperó a lo que el celular ya había negado");
        assert!(!report.ready());
        let steps = report.blocked();
        assert!(steps.len() == 2 && steps[0].contains(how) && steps[1].contains("Reintentar"), "{steps:?}");
        let missing = report.checks.iter().filter(|check| check.problem.is_some());
        assert!(missing.clone().count() >= 3 && missing.clone().all(|check| check.refused), "{report:?}");
        for check in missing {
            let text = check.problem.as_deref().unwrap();
            assert!(!text.contains("Supervisión") && !text.contains("por cable"), "{text}");
        }
    }
    // Lo que falta por otra causa se sigue contando aparte.
    let ignored = Rule { out: format!("Added: {PACKAGE}\n"), ..Rule::always("whitelist +") };
    let bench = Bench::one(Phone::new(34).of("Xiaomi", "Redmi")).rules(refusals()).rules([ignored]);
    let report = bench.prepare().unwrap();
    let battery = report.checks.iter().find(|check| check.item == Item::Battery).unwrap();
    assert!(battery.problem.is_some() && !battery.refused);
}

// --- Las marcas ---

#[test]
fn reconoce_la_marca_por_lo_que_dice_el_celular() {
    for (manufacturer, brand, expected) in [
        ("motorola", "motorola", Some("motorola")),
        ("Xiaomi", "Redmi", Some("xiaomi")),
        ("vivo", "iQOO", Some("vivo")),
        // Los Honor de antes de separarse llevan los menús de Huawei.
        ("HUAWEI", "HONOR", Some("huawei")),
        ("INFINIX MOBILITY LIMITED", "Infinix", Some("infinix")),
        ("unknown", "POCO", Some("poco")),
        ("HMD Global", "Nokia", None),
        ("", "", None),
    ] {
        let bench = Bench::one(Phone::new(34).of(manufacturer, brand));
        let Detection::One(Connected::Ready(phone)) = bench.cable().detect(&NEVER).unwrap() else { panic!() };
        assert_eq!(
            phone.brand,
            expected.and_then(Brand::named).unwrap_or_default(),
            "{manufacturer} {brand}"
        );
    }
}

/// Sin ellos, su sistema no deja abrir la ventana de captura y habría que tocar el celular cada vez.
#[test]
fn a_un_xiaomi_se_le_dan_sus_propios_permisos() {
    let bench = Bench::one(Phone::new(34).of("Xiaomi", "Redmi"));
    // Dos veces: se los quita en cada instalación.
    for _ in 0..2 {
        let report = bench.prepare().unwrap();
        assert!(report.ready(), "{report:?}");
        assert_eq!(report.checks.len(), 8);
        assert_eq!(problem(&report, Item::Windows), None);
        assert_eq!(bench.app().miui, [10021, 10020, 10008]);
    }
    // Este no conoce el último, que es más nuevo: no es un problema.
    assert_eq!(bench.count(" 10053 allow"), 2);
    assert!(bench.failed().iter().all(|order| order.contains("10053")), "{:?}", bench.failed());
}

#[test]
fn si_a_un_xiaomi_le_falta_el_de_abrir_ventanas_se_dice_donde_darlo() {
    let ignored = Rule::always("10021 allow");
    let bench = Bench::one(Phone::new(34).of("Xiaomi", "Xiaomi")).rules([ignored]);
    let report = bench.prepare().unwrap();
    assert_eq!(
        problem(&report, Item::Windows),
        Some("Falta un permiso para ver el celular sin tocarlo. En él, abre Slipcast > Ajustes > Permisos y toca «Verlo sin tocar el celular».")
    );
    assert_eq!(report.checks.iter().filter(|check| check.problem.is_some()).count(), 1);
}

/// Un Motorola y un Pixel siguen exactamente igual, y nadie más recibe órdenes que su Android no conoce.
#[test]
fn a_las_demas_marcas_no_se_les_envian() {
    for (manufacturer, brand) in
        [("motorola", "motorola"), ("Google", "google"), ("samsung", "samsung"), ("HMD Global", "Nokia")]
    {
        let bench = Bench::one(Phone::new(36).of(manufacturer, brand));
        let report = bench.prepare().unwrap();
        assert!(report.ready(), "{report:?}");
        assert_eq!(report.checks.len(), 7, "{brand}");
        assert_eq!(bench.failed(), Vec::<String>::new());
        let numbered = |order: &&String| order.starts_with("appops") && order.contains(" 100");
        assert_eq!(bench.orders().iter().find(numbered), None, "{brand}");
    }
}

/// Que arranque con el celular se dice antes de dárselo.
#[test]
fn del_inicio_automatico_se_avisa_antes() {
    let hint = |phone: Phone| {
        let (bench, mut told) = (Bench::one(phone), Vec::new());
        let apk = bench.0.join("Slipcast.apk");
        let role = Role::Phone;
        let order = Order { serial: "ZY22FAKE01", apk: &apk, replace: false, role, cancel: &NEVER };
        let look = |p: Progress| told.extend((p.step == Step::Grant).then_some(p.hint));
        bench.cable().prepare(&order, || Ok(invitation()), look).unwrap();
        told
    };
    let says = "Slipcast también recibe permiso para arrancar con el celular y seguir en marcha.";
    assert_eq!(hint(Phone::new(34).of("Xiaomi", "Redmi")), [Some(says)]);
    for other in ["motorola", "samsung"] {
        assert_eq!(hint(Phone::new(34).of(other, other)), [None], "ya arranca con él");
    }
}

/// Desde Android 13 hay que permitirlos, y si no la versión 15 apaga la accesibilidad nada más ponerla.
#[test]
fn los_ajustes_restringidos_se_permiten_justo_antes_de_la_accesibilidad() {
    for sdk in [30, 31, 33, 34, 36] {
        let bench = Bench::one(Phone::new(sdk));
        assert!(bench.prepare().unwrap().ready(), "API {sdk}");
        let orders = bench.orders();
        let at = |what: &str| orders.iter().position(|order| order.contains(what));
        let accessibility = at("settings get secure enabled_accessibility_services").unwrap();
        let known = sdk >= 33;
        assert_eq!(at("ACCESS_RESTRICTED_SETTINGS"), known.then(|| accessibility - 1), "{orders:#?}");
        // Android 11 cierra la app al cambiar este: tiene que ir antes de lo que la pone en marcha.
        assert_eq!(at("REQUEST_INSTALL_PACKAGES"), Some(accessibility - 1 - usize::from(known)));
        assert!(bench.app().installs);
    }
}

#[test]
fn si_android_vuelve_a_restringirlos_se_insiste_una_sola_vez() {
    for (relapses, works) in [(1, true), (99, false)] {
        let bench = Bench::one(Phone { relapses, ..Phone::new(35) });
        let report = bench.prepare().unwrap();
        assert_eq!(report.ready(), works, "{report:?}");
        assert_eq!(problem(&report, Item::Accessibility).is_none(), works);
        assert_eq!(report.checks.iter().filter(|check| check.problem.is_some()).count(), usize::from(!works));
        assert_eq!(bench.count("ACCESS_RESTRICTED_SETTINGS"), 2);
    }
}

/// Si no se deja, Slipcast seguirá actualizándose por cable: no es algo que le falte al celular.
#[test]
fn que_no_pueda_actualizarse_sola_no_es_un_problema() {
    let [_, refused, _] = refusals();
    let bench = Bench::one(Phone::new(31)).rules([Rule { on: "REQUEST_INSTALL_PACKAGES".into(), ..refused }]);
    let report = bench.prepare().unwrap();
    assert!(report.ready() && report.checks.len() == 7, "{report:?}");
}

/// Se puede ver y manejar igual: se dice cómo darlo, y nada más.
#[test]
fn sin_el_permiso_del_sonido_el_celular_esta_listo() {
    let bench = Bench::one(Phone::new(34));
    let report = bench.prepare().unwrap();
    assert!(bench.app().sound && report.limit.is_none(), "{report:?}");

    let [refused, ..] = refusals();
    for rule in [Rule::always("RECORD_AUDIO"), Rule { on: "RECORD_AUDIO".into(), ..refused }] {
        let report = Bench::one(Phone::new(34)).rules([rule]).prepare().unwrap();
        assert!(report.ready() && report.blocked().is_empty(), "{report:?}");
        assert!(report.limit.unwrap().contains("Micrófono"));
    }
    // Si los negó todos, la causa es la misma y ya se cuenta.
    let report = Bench::one(Phone::new(34).of("Xiaomi", "Redmi")).rules(refusals()).prepare().unwrap();
    assert_eq!(report.limit, None);
}

/// Lo que dicen las notificaciones es de la persona: preparar el celular no es pedir que se lean.
#[test]
fn leer_las_notificaciones_solo_se_concede_a_quien_ya_lo_encendio() {
    let prepared = |wants_alerts, terse| {
        let mut phone = installed(Phone { terse, ..Phone::new(34) }, "propia", 1);
        phone.app.as_mut().unwrap().wants_alerts = wants_alerts;
        let bench = Bench::one(phone);
        let report = bench.prepare().unwrap();
        assert!(report.ready() && report.checks.len() == 7, "no es algo que le falte al celular: {report:?}");
        (bench.count("allow_listener"), bench.app().reads_alerts)
    };
    assert_eq!(prepared(false, false), (0, false));
    assert_eq!(prepared(true, false), (1, true));
    assert_eq!(prepared(true, true), (0, false), "una app de otra versión no lo dice");
}

/// Quien la encendió no quiere que nadie maneje su celular desde fuera: no hay nada que arreglar.
#[test]
fn con_la_proteccion_avanzada_se_puede_ver_pero_no_manejar() {
    let bench = Bench::one(Phone { protected: true, ..Phone::new(37) });
    let report = bench.prepare().unwrap();
    assert!(report.ready(), "{report:?}");
    assert_eq!(
        report.limit,
        Some("Este celular tiene activada la Protección avanzada de Android: podrás verlo desde el PC, pero no manejarlo.")
    );
    assert_eq!(bench.count("ACCESS_RESTRICTED_SETTINGS"), 1, "insistir no sirve de nada");
    assert_eq!(Bench::one(Phone::new(36)).prepare().unwrap().limit, None);
}

/// La app puede ser de otra versión y no decir lo que se le pregunta: vale lo leído por adb, y sigue unida.
#[test]
fn una_app_que_cuenta_menos_se_entiende_igual() {
    let phone = || Phone { terse: true, ..Phone::new(34).of("Xiaomi", "Redmi") };
    let bench = Bench::one(phone());
    assert!(bench.prepare().unwrap().ready());
    assert_eq!(bench.app().paired, [pc_id()]);
    let report = Bench::one(phone()).rules([Rule::always("10021 allow")]).prepare().unwrap();
    assert!(problem(&report, Item::Windows).is_some());
    let bench = Bench::one(Phone { terse: true, ..Phone::new(34) });
    assert!(bench.prepare().unwrap().ready());
}

/// La orden no da error, pero tampoco surte efecto: solo se nota leyendo el estado.
#[test]
fn un_permiso_que_no_surte_efecto_no_se_da_por_hecho() {
    let ignored = Rule { out: format!("Added: {PACKAGE}\n"), ..Rule::always("whitelist +") };
    let bench = Bench::one(Phone::new(31)).rules([ignored]);
    let report = bench.prepare().unwrap();
    assert!(problem(&report, Item::Battery).unwrap().contains("«Sin restricciones»"));
    assert_eq!(problem(&report, Item::Capture), None);
}

#[test]
fn el_cable_suelto_a_mitad_se_explica() {
    let closed = Rule { err: "error: closed\n".into(), code: 1, ..Rule::always("appops set") };
    let empty = Rule { out: "List of devices attached\n\n".into(), ..Rule::always(" devices") };
    let bench = Bench::one(Phone::new(31)).rules([closed, empty]);
    assert_eq!(bench.prepare().unwrap_err(), CableError::Disconnected);

    // Vuelve cada vez, pero se corta siempre a mitad de la copia: no es culpa del instalador.
    let cut =
        Rule { err: "adb: error: connect failed: closed\n".into(), code: -1, ..Rule::always("install") };
    let bench = Bench::one(Phone::new(31)).rules([cut]);
    assert_eq!(bench.prepare().unwrap_err(), CableError::Disconnected);

    let bench = Bench::one(Phone { state: "unauthorized".into(), ..Phone::new(31) });
    let error = bench.prepare().unwrap_err();
    assert_eq!(error, CableError::NotReady(Connected::Unauthorized { serial: "ZY22FAKE01".into() }));
    assert!(error.to_string().contains("«Permitir»"));
}

/// Al desbloquear el celular, su conexión USB puede reiniciarse: adb lo pierde un par de segundos.
#[test]
fn un_corte_breve_no_se_nota() {
    let closed = Rule { err: "error: closed\n".into(), code: 1, ..Rule::once("appops set") };
    let silent = Rule { code: 255, ..Rule::once("ime enable") };
    let copying = Rule {
        err: "adb: error: failed to copy 'x' to 'y': device offline\n".into(),
        code: 1,
        ..Rule::once("install")
    };
    let gone = Rule { out: "List of devices attached\n\n".into(), times: 3, ..Rule::once(" devices") };
    let bench = Bench::one(Phone::new(31)).rules([copying, closed, silent, gone]);
    let report = bench.prepare().unwrap();
    assert!(report.ready(), "{report:?}");
}

/// El celular hizo lo que se le pidió, pero el cable se soltó antes de que pudiera decirlo.
#[test]
fn perder_una_respuesta_no_estropea_nada() {
    let lost = |on: &str| Rule { err: "error: closed\n".into(), code: 1, done: true, ..Rule::once(on) };
    let bench = Bench::one(installed(Phone::new(31), "ajena", 1)).rules([
        lost("uninstall"),
        lost("whitelist +"),
        lost("pm grant"),
        lost("settings put"),
        lost("am start"),
        lost("dev.mirror.REPARAR"),
        lost("dev.mirror.EMPAREJAR"),
    ]);
    let report = bench.prepare_with(true, invitation()).unwrap();
    assert!(report.ready(), "{report:?}");
    assert_eq!(bench.count("dev.mirror.EMPAREJAR"), 2);
    assert_eq!(bench.phone().accessibility, Some(component(INPUT_SERVICE)));
}

#[test]
fn si_la_copia_vieja_no_se_deja_borrar_se_explica() {
    let refused = Rule {
        out: "Failure [DELETE_FAILED_DEVICE_POLICY_MANAGER]\n".into(),
        code: 1,
        ..Rule::always("uninstall")
    };
    let bench = Bench::one(installed(Phone::new(34), "ajena", 1)).rules([refused]);
    assert_eq!(bench.prepare_with(true, invitation()).unwrap_err(), CableError::UninstallFailed);
}

#[test]
fn cancelar_corta_lo_que_este_en_marcha() {
    let bench = Bench::one(Phone::new(31)).rules([Rule { delay_ms: 60_000, ..Rule::once("install") }]);
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            // Cuando ya gastó su regla: si se cortara antes, la siguiente instalación volvería a pararse en ella.
            while bench.world().rules[0].times > 0 {
                assert!(start.elapsed() < Duration::from_secs(20), "no llegó a instalar");
                std::thread::sleep(Duration::from_millis(20));
            }
            cancel.store(true, Relaxed);
            let start = Instant::now();
            assert!(is_gone(bench.pids("install")[0], Duration::from_secs(2)), "la orden sigue en marcha");
            assert!(start.elapsed() < Duration::from_secs(1));
        });
        let apk = bench.0.join("Slipcast.apk");
        let order =
            Order { serial: "ZY22FAKE01", apk: &apk, replace: false, role: Role::Phone, cancel: &cancel };
        assert_eq!(
            bench.cable().prepare(&order, || Ok(invitation()), |_| {}).unwrap_err(),
            CableError::Cancelled
        );
    });
    // adb deja ahí el APK mientras el celular lo instala y solo lo borra si llega al final.
    assert_eq!(bench.count("shell rm -f /data/local/tmp/Slipcast.apk"), 1);
    assert!(bench.prepare().unwrap().ready(), "después se puede repetir");
}

/// Quien repite enseguida espera a que el intento anterior suelte el celular: no puede tardar.
#[test]
fn irse_mientras_se_busca_no_espera_a_adb() {
    let bench = Bench::one(Phone::new(31)).rules([Rule { delay_ms: 60_000, ..Rule::always(" devices") }]);
    let cable = bench.cable();
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let looking = scope.spawn(|| cable.detect(&cancel));
        let start = Instant::now();
        while bench.pids(" devices").is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20), "no llegó a preguntar");
            std::thread::sleep(Duration::from_millis(20));
        }
        cancel.store(true, Relaxed);
        let start = Instant::now();
        assert_eq!(looking.join().unwrap(), Err(CableError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(1));
    });
    let Err(error) = Cable::open(&bench.0.join("adb.exe"), &bench.0, &cancel) else { panic!() };
    assert_eq!(error, CableError::Cancelled);
}

#[test]
fn si_la_app_no_contesta_se_dice() {
    let mute = "Broadcasting: Intent { act=x flg=0x400020 cmp=y }\nBroadcast completed: result=0\n";
    let bench = Bench::one(Phone::new(31)).rules([Rule { out: mute.into(), ..Rule::always("am broadcast") }]);
    let error = bench.prepare().unwrap_err();
    assert_eq!(error, CableError::AppSilent);
    assert!(error.to_string().contains("Desbloquea"));
}

/// Si no hubo forma de abrirla, sigue detenida, y Android solo entrega avisos a esas apps si se pide.
#[test]
fn una_app_que_no_se_pudo_abrir_tambien_contesta() {
    let refused = |order: &str| Rule {
        err: "\nException occurred while executing 'x':\njava.lang.SecurityException: no\n".into(),
        code: 255,
        ..Rule::always(order)
    };
    let bench = Bench::one(Phone::new(30)).rules([refused("am start"), refused("settings put")]);
    let report = bench.prepare().unwrap();
    assert!(bench.app().stopped);
    assert_eq!(report.app_version, "0.1.1");
    assert_eq!(problem(&report, Item::Pairing), None);
}

/// Una versión de la app que no informe de sus permisos: queda lo que se leyó por adb.
#[test]
fn si_la_app_no_dice_sus_permisos_vale_lo_leido_por_adb() {
    let answer = r#"Broadcast completed: result=-1, data="{"version":"0.0.9","ok":true}""#;
    let app = Rule { out: answer.into(), ..Rule::always("am broadcast") };
    let without_effect =
        ["whitelist +", "pm grant", "appops set", "ime enable", "settings put"].map(Rule::always);
    let prepare = |bench: &Bench| {
        let apk = bench.0.join("Slipcast.apk");
        let order = Order {
            serial: "ZY22FAKE01",
            apk: &apk,
            replace: false,
            role: Role::Phone,
            cancel: &AtomicBool::new(false),
        };
        bench.cable().prepare(&order, || Err("no hace falta".into()), |_| {}).unwrap()
    };

    let bench = Bench::one(Phone::new(31)).rules([app.clone()]);
    let report = prepare(&bench);
    assert_eq!(report.checks.iter().filter(|c| c.problem.is_some()).count(), 1, "{report:?}");

    let bench = Bench::one(Phone::new(31)).rules([app]).rules(without_effect);
    let report = prepare(&bench);
    for item in [Item::Battery, Item::SecureSettings, Item::Capture, Item::Keyboard, Item::Accessibility] {
        assert!(problem(&report, item).is_some(), "{item:?} se dio por hecho");
    }
}

#[test]
fn una_orden_colgada_no_espera_para_siempre() {
    let bench = Bench::one(Phone::new(31)).rules([Rule { delay_ms: 60_000, ..Rule::always("appops set") }]);
    let start = Instant::now();
    assert_eq!(bench.prepare().unwrap_err(), CableError::Timeout);
    assert!(start.elapsed() < Duration::from_secs(25));
    assert!(is_gone(bench.pids("appops set")[0], Duration::ZERO));
}

#[test]
fn si_la_instalacion_se_alarga_pide_mirar_el_celular() {
    let bench = Bench::one(Phone::new(31)).rules([Rule { delay_ms: 60_000, ..Rule::once("install") }]);
    let cancel = AtomicBool::new(false);
    let apk = bench.0.join("Slipcast.apk");
    let order = Order { serial: "ZY22FAKE01", apk: &apk, replace: false, role: Role::Phone, cancel: &cancel };
    let result = bench.cable().prepare(
        &order,
        || Ok(invitation()),
        |progress| {
            if let Some(hint) = progress.hint {
                assert_eq!(progress.step, Step::Install);
                assert!(hint.contains("Mira el celular"));
                cancel.store(true, Relaxed);
            }
        },
    );
    assert_eq!(result.unwrap_err(), CableError::Cancelled);
}

#[test]
fn si_no_empareja_el_resto_queda_hecho() {
    let bench = Bench::one(Phone { wifi: false, ..Phone::new(31) });
    let report = bench.prepare().unwrap();
    assert_eq!(
        problem(&report, Item::Pairing),
        Some("No se pudo unir. El celular no encontró a este PC. Conecta el celular por Wi-Fi a la misma red que este PC y repite.")
    );
    assert_eq!(report.checks.iter().filter(|c| c.problem.is_some()).count(), 1);
    // Una app 0.4 no le pone nombre: vale su frase, que ya va en español y dice lo suyo.
    let older = Bench::one(Phone { wifi: false, terse: true, ..Phone::new(31) }).prepare().unwrap();
    assert_eq!(
        problem(&older, Item::Pairing),
        Some("No se pudo unir. Este celular no encuentra el PC en la red.")
    );

    let apk = bench.0.join("Slipcast.apk");
    let order = Order {
        serial: "ZY22FAKE01",
        apk: &apk,
        replace: false,
        role: Role::Phone,
        cancel: &AtomicBool::new(false),
    };
    let report =
        bench.cable().prepare(&order, || Err("El servicio de Slipcast no responde.".into()), |_| {}).unwrap();
    assert_eq!(problem(&report, Item::Pairing), Some("El servicio de Slipcast no responde."));
}

/// Este PC cuando cuenta cómo va: cada noticia, a su hora desde que se pidió la invitación.
struct Pc {
    invited: Option<Instant>,
    news: Vec<(u64, News)>,
}

impl Pc {
    fn telling<const N: usize>(news: [(u64, News); N]) -> Self {
        Self { invited: None, news: news.into() }
    }
}

impl Door for Pc {
    fn invite(&mut self) -> Result<String, String> {
        assert!(self.invited.replace(Instant::now()).is_none(), "se pide una sola vez");
        Ok(invitation())
    }

    fn news(&mut self, limit: Duration) -> Option<News> {
        std::thread::sleep(limit);
        let now = self.invited.unwrap().elapsed().as_millis() as u64;
        (self.news.first()?.0 <= now).then(|| self.news.remove(0).1)
    }
}

/// Lo prepara contra ese PC. Devuelve también lo que se le fue pidiendo a la persona al unirse.
fn prepare_for(bench: &Bench, pc: Pc, cancel: &AtomicBool) -> (Result<Report, CableError>, Vec<bool>) {
    let apk = bench.0.join("Slipcast.apk");
    let order = Order { serial: "ZY22FAKE01", apk: &apk, replace: false, role: Role::Phone, cancel };
    let mut asks = Vec::new();
    let look = |Progress { step, hint }| {
        if step == Step::Pair {
            asks.push(hint.is_some_and(|hint| hint.contains("Windows")));
        }
    };
    (bench.cable().prepare(&order, pc, look), asks)
}

/// La app se cansa a los pocos segundos y contesta que no pudo, pero lo que falta es que la persona
/// acepte en Windows.
#[test]
fn se_espera_a_que_la_persona_acepte() {
    let bench = Bench::one(Phone { slow_pairing: 1, ..Phone::new(31) });
    let pc = Pc::telling([(100, News::Asking), (5_500, News::Joined)]);
    let (report, asks) = prepare_for(&bench, pc, &NEVER);
    assert!(report.as_ref().unwrap().ready(), "{report:?}");
    assert_eq!(asks, [false, true, false], "se le pide mientras hace falta, y ni un momento más");
    // Mientras decide no hay nada que preguntarle al celular.
    assert!(bench.count("dev.mirror.ESTADO") < 8, "{}", bench.count("dev.mirror.ESTADO"));
}

/// Salvo lo que tarde la persona, unir a uno nuevo cuesta lo mismo que cuando no se le preguntaba.
#[test]
fn esperar_a_la_persona_no_cuesta_ni_una_orden_mas() {
    let orders = |phone: Phone, news: &[(u64, News)]| {
        let bench = Bench::one(phone);
        let (report, _) = prepare_for(&bench, Pc { invited: None, news: news.into() }, &NEVER);
        assert!(report.as_ref().unwrap().ready(), "{report:?}");
        bench.count(" shell ")
    };
    let before = orders(Phone::new(31), &[]);
    let now = [(0, News::Asking), (300, News::Joined)];
    assert_eq!(orders(Phone { confirm: true, ..Phone::new(31) }, &now), before);
}

#[test]
fn si_la_persona_dice_que_no_se_cuenta_sin_culpar_a_la_red() {
    let bench = Bench::one(Phone { slow_pairing: 99, ..Phone::new(31) });
    let no = "En el aviso de Windows se contestó que no.";
    let pc = Pc::telling([(50, News::Asking), (400, News::Refused(no.into()))]);
    let start = Instant::now();
    let (report, _) = prepare_for(&bench, pc, &NEVER);
    assert_eq!(problem(&report.unwrap(), Item::Pairing), Some(no));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}

/// El PC lo dio por unido, y el celular se quedó sin batería antes de guardarlo.
#[test]
fn si_el_celular_no_lo_guardo_no_esta_unido() {
    let bench = Bench::one(Phone { slow_pairing: 999, ..Phone::new(31) });
    let (report, _) = prepare_for(&bench, Pc::telling([(0, News::Joined)]), &NEVER);
    assert!(problem(&report.unwrap(), Item::Pairing).unwrap().contains("no llegó a guardarlo"));
}

/// El celular ya tenía este PC, así que verlo en su lista no demuestra nada. Este PC sí lo sabe.
#[test]
fn si_este_pc_lo_da_por_unido_basta() {
    let mut phone = Phone { slow_pairing: 99, ..installed(Phone::new(31), "propia", 1) };
    phone.app.as_mut().unwrap().paired = vec![pc_id()];
    let (report, _) = prepare_for(&Bench::one(phone), Pc::telling([(0, News::Joined)]), &NEVER);
    assert!(report.as_ref().unwrap().ready(), "{report:?}");
}

#[test]
fn irse_mientras_se_espera_a_la_persona_no_hace_esperar() {
    let bench = Bench::one(Phone { slow_pairing: 99, ..Phone::new(31) });
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let preparing = scope.spawn(|| prepare_for(&bench, Pc::telling([(0, News::Asking)]), &cancel));
        let start = Instant::now();
        while bench.pids("dev.mirror.EMPAREJAR").is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20), "no llegó a unirse");
            std::thread::sleep(Duration::from_millis(20));
        }
        // La app ya contestó.
        std::thread::sleep(Duration::from_millis(700));
        cancel.store(true, Relaxed);
        let start = Instant::now();
        assert_eq!(preparing.join().unwrap().0, Err(CableError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    });
}

/// Un servidor adb de otro programa. Se cierra al terminar la prueba, también si falla.
struct Foreign(Child);

impl Drop for Foreign {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// La app contesta a los 7 s, pero el núcleo insiste hasta los 10: puede lograrlo después de decir que no.
#[test]
fn un_emparejamiento_que_llega_tarde_tambien_vale() {
    let bench = Bench::one(Phone { slow_pairing: 4, ..Phone::new(31) });
    let report = bench.prepare().unwrap();
    assert!(report.ready(), "{report:?}");

    // También si ya estaba unido a otro PC, que no dice nada de este.
    let mut phone = Phone { slow_pairing: 4, ..installed(Phone::new(31), "propia", 1) };
    phone.app.as_mut().unwrap().paired = vec![DeviceId::from_public_key(&[9; 32]).to_string()];
    let report = Bench::one(phone).prepare().unwrap();
    assert_eq!(problem(&report, Item::Pairing), None);

    // Si el celular ya tenía este PC de antes, verlo en su lista no demuestra que se haya renovado.
    let mut phone = Phone { wifi: false, ..installed(Phone::new(31), "propia", 1) };
    phone.app.as_mut().unwrap().paired = vec![pc_id()];
    let report = Bench::one(phone).prepare().unwrap();
    assert!(problem(&report, Item::Pairing).is_some());
}

#[test]
fn usa_su_propio_servidor_y_solo_cierra_ese() {
    let elsewhere = Bench::new(vec![]);
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let mut foreign = Command::new(elsewhere.0.join("adb.exe"));
    foreign
        .args(["-P", &port, "server", "nodaemon"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut foreign = Foreign(foreign.spawn().unwrap());

    let bench = Bench::one(Phone::new(31));
    let cable = bench.cable();
    cable.detect(&NEVER).unwrap();
    let own = bench.pids("server nodaemon");
    assert_eq!(own.len(), 1);
    assert!(!is_gone(own[0], Duration::ZERO));
    drop(cable);
    assert!(is_gone(own[0], Duration::ZERO), "al soltarlo, su servidor ya debe haber terminado");
    assert_eq!(bench.count("kill-server"), 1, "se cierra pidiéndoselo, para no dejar a medias el USB");
    assert!(foreign.0.try_wait().unwrap().is_none(), "el servidor de otro programa debe seguir");

    for call in bench.calls() {
        let Call::Started { args, env, console, .. } = call else { continue };
        assert!(!console, "se vería una consola: {args:?}");
        let is_server = args.ends_with(&["server".into(), "nodaemon".into()]);
        assert!(is_server || args[..2] == ["-H", "127.0.0.1"], "podría arrancar otro servidor: {args:?}");
        assert!(!args.contains(&"5037".to_owned()));
        // Sin mDNS no hay aviso del firewall de Windows; sin emuladores no aparecen celulares que no son.
        assert_eq!(env, [("ADB_EMU".to_owned(), "0".to_owned()), ("ADB_MDNS".to_owned(), "0".to_owned())]);
    }
}

/// Un servidor huérfano se quedaría con el celular y ningún otro podría usarlo.
#[test]
fn si_mirror_se_cierra_de_golpe_su_adb_tambien() {
    let bench = Bench::one(Phone::new(31));
    let mut mirror = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "abre_el_cable_y_espera", "--ignored"])
        .env("MIRROR_CABLE_BENCH", &bench.0)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while bench.count(" devices") == 0 {
        assert!(start.elapsed() < Duration::from_secs(10), "no llegó a abrir el cable");
        std::thread::sleep(Duration::from_millis(20));
    }
    let server = bench.pids("server nodaemon")[0];
    assert!(!is_gone(server, Duration::ZERO));
    mirror.kill().unwrap();
    mirror.wait().unwrap();
    let gone = is_gone(server, Duration::from_secs(2));
    if !gone {
        kill(server);
    }
    assert!(gone);
}

#[test]
fn si_su_servidor_no_obedece_lo_detiene() {
    let bench = Bench::one(Phone::new(31));
    save(&bench.0.join(WORLD), &World { deaf: true, ..bench.world() });
    drop(bench.cable());
    let server = bench.pids("server nodaemon")[0];
    let gone = is_gone(server, Duration::ZERO);
    if !gone {
        kill(server);
    }
    assert!(gone);
}

#[test]
#[ignore = "es el proceso que mata la prueba anterior"]
fn abre_el_cable_y_espera() {
    let folder = PathBuf::from(std::env::var_os("MIRROR_CABLE_BENCH").unwrap());
    let cable = Cable::open(&folder.join("adb.exe"), &folder.join("datos"), &NEVER).unwrap();
    cable.detect(&NEVER).unwrap();
    std::thread::sleep(Duration::from_secs(20));
}

#[test]
fn si_su_servidor_muere_lo_vuelve_a_arrancar() {
    // Muere entre una orden y la siguiente.
    let bench = Bench::one(Phone::new(31));
    let cable = bench.cable();
    cable.detect(&NEVER).unwrap();
    let first = bench.pids("server nodaemon")[0];
    kill(first);
    assert!(is_gone(first, Duration::from_secs(2)));
    assert!(matches!(cable.detect(&NEVER).unwrap(), Detection::One(Connected::Ready(_))));
    assert_eq!(bench.pids("server nodaemon").len(), 2);

    // Muere justo cuando una orden ya iba hacia él.
    let dead = |on: &str| {
        Rule {
        err: "* cannot start server on remote host\nadb.exe: failed to check server version: cannot connect to daemon\n".into(),
        code: 1,
        ..Rule::once(on)
    }
    };
    let bench = Bench::one(Phone::new(31)).rules([dead(" devices")]);
    assert!(matches!(bench.cable().detect(&NEVER).unwrap(), Detection::One(Connected::Ready(_))));
    let bench = Bench::one(Phone::new(31)).rules([dead("pm grant"), dead("install"), dead(" devices")]);
    assert!(bench.prepare().unwrap().ready());
}

#[test]
fn lo_que_falta_en_el_pc_se_explica() {
    let bench = Bench::one(Phone::new(31));
    let Err(error) = Cable::open(&bench.0.join("no-esta.exe"), &bench.0, &NEVER) else { panic!() };
    assert_eq!(error, CableError::AdbMissing);
    fs::remove_file(bench.0.join("Slipcast.apk")).unwrap();
    assert_eq!(bench.prepare().unwrap_err(), CableError::ApkDamaged);
}

/// Nada que diga el celular puede provocar un pánico ni una espera sin fin.
#[test]
fn las_respuestas_sin_sentido_no_rompen_nada() {
    let nested = format!("Broadcast completed: result=-1, data=\"{}\"", "[".repeat(200_000));
    std::thread::scope(|scope| {
        for text in [
            "",
            "\u{0}\u{1}\u{fffd}",
            "\t\n\t\t\n:\n/\n=",
            "Broadcast completed: result=0, data=\"",
            "Success",
            &nested,
        ] {
            scope.spawn(move || {
                let bench = Bench::one(Phone::new(31)).rules([
                    Rule {
                        out: "List of devices attached\nZY22FAKE01\tdevice\n".into(),
                        ..Rule::always(" devices")
                    },
                    Rule { out: "Success\n".into(), ..Rule::always("install") },
                    Rule { out: text.into(), ..Rule::always(" shell ") },
                ]);
                let _ = bench.cable().detect(&NEVER).unwrap();
                assert_eq!(bench.prepare().unwrap_err(), CableError::AppSilent);
            });
            let bench = Bench::one(Phone::new(31)).rules([Rule { out: text.into(), ..Rule::always("") }]);
            let _ = bench.cable().detect(&NEVER);
        }
    });
}

#[test]
fn cada_ausencia_tiene_su_explicacion() {
    let help = |why| Detection::None(why).help().unwrap();
    assert!(help(Absent::NoData).steps[0].contains("solo cargan"));
    assert!(help(Absent::Busy).text.contains("otro programa"));
    let motorola = Brand::named("motorola").unwrap();
    assert!(help(Absent::DebuggingOff(motorola)).text.contains("«Depuración por USB»"));
    assert!(help(Absent::NoDriver(motorola)).text.contains("controlador"));
    // Con guía, la frase presenta los pasos.
    let samsung = Brand::named("samsung").unwrap();
    for why in [Absent::DebuggingOff(samsung), Absent::NoDriver(samsung)] {
        let help = help(why);
        assert!(help.text.ends_with(':') && help.steps.len() >= 2, "{help:?}");
    }
}
