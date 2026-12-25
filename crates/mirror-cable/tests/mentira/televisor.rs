//! Un televisor, al que se llega por la red con la depuración inalámbrica. Contesta por mDNS en
//! 127.0.0.1 y en un puerto propio: nada de esto sale del equipo.

use super::*;
use mirror_cable::Television;
use std::net::{Ipv4Addr, UdpSocket};

const PAIRING: &str = "127.0.0.1:37205";
const ADDRESS: &str = "127.0.0.1:41235";
const CODE: &str = "482924";
const NAME: &str = "adb-G0K1-AbCdEf";

/// Con un celular enchufado por USB, que no es asunto suyo.
fn living_room(phone: Phone) -> Bench {
    let bench = Bench::one(Phone::new(34));
    let [pairing, address, code, name] = [PAIRING, ADDRESS, CODE, NAME].map(String::from);
    let wireless = Some(Wireless { pairing, code, address, name, trusted: false, phone });
    save(&bench.0.join(WORLD), &World { wireless, ..bench.world() });
    bench
}

fn seen(address: &str, code: Option<&str>) -> Television {
    Television::parse(address, code).unwrap()
}

/// Dice en la red por dónde se le conecta. Al soltarlo, calla.
struct Announcer {
    port: u16,
    quiet: std::sync::Arc<AtomicBool>,
}

impl Announcer {
    fn new() -> Self {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let port = socket.local_addr().unwrap().port();
        let quiet = std::sync::Arc::new(AtomicBool::new(false));
        let ending = quiet.clone();
        std::thread::spawn(move || {
            let mut answer = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
            for label in format!("{NAME}._adb-tls-connect._tcp.local").split('.') {
                answer.push(label.len() as u8);
                answer.extend(label.as_bytes());
            }
            answer.extend([0, 0, 33, 0, 1, 0, 0, 0, 10, 0, 7, 0, 0, 0, 0]);
            answer.extend(41235u16.to_be_bytes());
            answer.push(0);
            while !ending.load(Relaxed) {
                if let Ok((_, from)) = socket.recv_from(&mut [0; 512]) {
                    socket.send_to(&answer, from).unwrap();
                }
            }
        });
        Self { port, quiet }
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.quiet.store(true, Relaxed);
    }
}

impl Bench {
    /// `mdns`: el puerto donde preguntar por dónde se conecta.
    fn air(&self, mdns: u16) -> Cable {
        let (adb, data) = (self.0.join("adb.exe"), self.0.join("datos"));
        Cable::open_by_network(&adb, &data, &NEVER).unwrap().asking_at(mdns)
    }

    /// Todo lo que hace la ventana con lo que copió la persona.
    fn prepare_television(&self, tv: &Television, mdns: u16) -> Result<Report, CableError> {
        let cable = self.air(mdns);
        let name = cable.accept(tv, &NEVER)?;
        let found = cable.reach(tv, name.as_deref(), &NEVER)?;
        let apk = self.0.join("Slipcast.apk");
        let order =
            Order { serial: &found.serial, apk: &apk, replace: false, role: Role::Helper, cancel: &NEVER };
        cable.prepare(&order, || Ok(invitation()), |_| {})
    }

    fn television(&self) -> Phone {
        self.world().phones.into_iter().find(|phone| phone.serial == ADDRESS).expect("no llegó a conectar")
    }
}

#[test]
fn un_televisor_queda_de_ayudante_con_lo_que_ensena_en_su_pantalla() {
    // Los de Xiaomi llevan el Android de los televisores: lo que hace falta en sus celulares, aquí no.
    for (sdk, maker) in [(30, "onn"), (34, "Xiaomi")] {
        let television = Phone::television(sdk).of(maker, maker);
        let (bench, announcer) = (living_room(television), Announcer::new());
        let report = bench.prepare_television(&seen(PAIRING, Some(CODE)), announcer.port).unwrap();
        assert!(report.ready(), "Android {sdk}: {report:?}");
        assert!(bench.count("appops set") == 1 && bench.count("pm grant") == 0);
        assert_eq!((report.phone.model.as_str(), report.phone.serial.as_str()), ("onn. Full HD", ADDRESS));
        let items: Vec<Item> = report.checks.iter().map(|check| check.item).collect();
        assert_eq!(items, [Item::Helper, Item::Standby, Item::Battery, Item::Unused, Item::Pairing]);

        let television = bench.television();
        let app = television.app.as_ref().unwrap();
        assert_eq!(app.paired, [pc_id()]);
        assert!(television.battery && television.unused_exempt && app.crashes == 0);
        // Para encender un PC no hace falta ver ni manejar el televisor.
        assert!(!app.capture && !app.secure_settings && television.accessibility.is_none());
        assert!(!television.keyboards.contains(&component(KEYBOARD)));
        assert_eq!(bench.failed(), Vec::<String>::new());

        // El celular enchufado, como si no estuviera: puede estar usándolo otro programa.
        assert!(bench.phone().app.is_none());
        for call in bench.calls() {
            let Call::Started { args, env, console, .. } = call else { continue };
            assert!(env.contains(&("ADB_USB".into(), "0".into())), "miraría el USB: {args:?}");
            assert!(env.contains(&("ADB_MDNS".into(), "0".into())), "saltaría el firewall: {args:?}");
            assert!(!console, "se vería una consola: {args:?}");
        }
    }
}

#[test]
fn cada_fallo_al_unirse_dice_que_revisar() {
    let bench = living_room(Phone::television(34));
    let quiet = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let silent = quiet.local_addr().unwrap().port();
    let cable = bench.air(silent);
    let accept = |address, code| cable.accept(&seen(address, Some(code)), &NEVER);
    assert_eq!(accept(PAIRING, "000000"), Err(CableError::CodeRejected));
    assert_eq!(accept("127.0.0.1:37206", CODE), Err(CableError::NotReached));
    // La dirección de la pantalla principal no sirve con el código.
    assert_eq!(accept(ADDRESS, CODE), Err(CableError::NotReached));
    // Sin haberlo aceptado nunca, no deja entrar.
    assert_eq!(cable.reach(&seen(ADDRESS, None), None, &NEVER), Err(CableError::NotAccepted));

    let tv = seen(PAIRING, Some(CODE));
    let name = cable.accept(&tv, &NEVER).unwrap();
    assert_eq!(name.as_deref(), Some(NAME));
    // Aceptó, pero la red no deja que conteste: queda copiar la otra dirección, sin otro código.
    assert_eq!(cable.reach(&tv, name.as_deref(), &NEVER), Err(CableError::NoPort));
    assert!(bench.prepare_television(&seen(ADDRESS, None), silent).unwrap().ready());
}

/// Si algo falla después, el código ya no vale: no hay que volver al televisor a por otro.
#[test]
fn repetir_no_pide_otro_codigo() {
    let refused = Rule { out: "Failure [INSTALL_FAILED_X]\n".into(), code: 1, ..Rule::once("install") };
    let (bench, announcer) = (living_room(Phone::television(34)).rules([refused]), Announcer::new());
    let first = bench.prepare_television(&seen(PAIRING, Some(CODE)), announcer.port);
    assert_eq!(first, Err(CableError::InstallFailed("INSTALL_FAILED_X".into())));
    // Con la dirección del código, que ya no contesta: la buena se le pregunta otra vez.
    assert!(bench.prepare_television(&seen(PAIRING, None), announcer.port).unwrap().ready());
    assert_eq!(bench.count(" pair "), 1);
}

/// Los celulares también tienen depuración inalámbrica. Como ayudante no podría manejar el PC.
#[test]
fn un_celular_no_acaba_de_ayudante_por_error() {
    let (bench, announcer) = (living_room(Phone::new(34)), Announcer::new());
    let error = bench.prepare_television(&seen(PAIRING, Some(CODE)), announcer.port).unwrap_err();
    assert_eq!(error, CableError::NotTelevision("moto g(60)".into()));
    assert!(bench.television().app.is_none(), "no se le cambia nada");
}

#[test]
fn lo_que_le_falta_a_un_televisor_se_explica() {
    let mut phone = installed(Phone::television(34), "propia", 1);
    phone.app.as_mut().unwrap().helper = Some(false);
    let ignored = ["appops set --uid", "whitelist +"].map(Rule::always);
    let (bench, announcer) =
        (living_room(Phone { offline_standby: true, ..phone }).rules(ignored), Announcer::new());
    let report = bench.prepare_television(&seen(PAIRING, Some(CODE)), announcer.port).unwrap();
    let says = |item, text| problem(&report, item).is_some_and(|problem| problem.contains(text));
    assert!(says(Item::Standby, "modo en espera"));
    assert!(says(Item::Helper, "ayudante"));
    assert!(says(Item::Battery, "Optimización de energía"));
    assert!(says(Item::Unused, "un mes"));
    assert_eq!(problem(&report, Item::Pairing), None);
    for check in report.checks {
        assert!(!check.problem.unwrap_or_default().contains("celular está"));
    }
}

/// Un servidor de adb que tuvo que empezar de nuevo ya no sabe nada del televisor.
#[test]
fn si_adb_se_olvida_del_televisor_se_le_vuelve_a_conectar() {
    let (bench, announcer) = (living_room(Phone::television(34)), Announcer::new());
    let cable = bench.air(announcer.port);
    let tv = seen(PAIRING, Some(CODE));
    let name = cable.accept(&tv, &NEVER).unwrap();
    let found = cable.reach(&tv, name.as_deref(), &NEVER).unwrap();
    let apk = bench.0.join("Slipcast.apk");
    let order =
        Order { serial: &found.serial, apk: &apk, replace: false, role: Role::Helper, cancel: &NEVER };
    let forget = |progress: mirror_cable::Progress| {
        if progress.step == Step::Grant {
            let mut world = bench.world();
            let at = world.phones.iter().position(|phone| phone.serial == ADDRESS).unwrap();
            world.wireless.as_mut().unwrap().phone = world.phones.remove(at);
            save(&bench.0.join(WORLD), &world);
        }
    };
    let report = cable.prepare(&order, || Ok(invitation()), forget).unwrap();
    assert!(report.ready(), "{report:?}");
    assert_eq!(bench.count(" connect "), 2);
}

#[test]
fn dejarlo_mientras_se_busca_no_hace_esperar() {
    let bench = living_room(Phone::television(34));
    let quiet = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let cable = bench.air(quiet.local_addr().unwrap().port());
    let tv = seen(PAIRING, Some(CODE));
    let name = cable.accept(&tv, &NEVER).unwrap();
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reaching = scope.spawn(|| cable.reach(&tv, name.as_deref(), &cancel));
        std::thread::sleep(Duration::from_millis(400));
        cancel.store(true, Relaxed);
        let start = Instant::now();
        assert_eq!(reaching.join().unwrap(), Err(CableError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(1));
    });
}
