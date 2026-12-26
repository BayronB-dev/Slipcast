//! Los equipos se actualizan de uno en uno: el servicio de esta versión con el celular de la anterior, y al revés.
//! Cada uno en su proceso y por 127.0.0.1. Nada toca el teclado, el ratón, el portapapeles ni el escritorio.
//!
//! El servicio de la anterior sale del paquete que se entregó. Su celular simulado no se entrega: se compila una vez
//! desde su etiqueta, y se dice dónde quedó.
//!
//! ```bash
//! git archive v0.4.4 | tar -x -C <carpeta>     # y en ella: cargo build -p mirror-sim
//! MIRROR_SIM_ANTERIOR=<ruta/mirror-sim.exe> \
//!   bash scripts/turno.sh cargo cargo test -p mirror-host --test versions -j 2 -- --ignored
//! ```
#![cfg(windows)]

mod service_util;

use mirror_core::sending::SendEnd;
use mirror_core::{Command, Event};
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::DeviceId;
use mirror_setup::package::Package;
use mirror_sim::{script, Plan};
use serde_json::Value;
use service_util::*;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command as Program, Stdio};
use std::time::Duration;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Fuera del proyecto: es lo que tienen puesto las personas, no algo que se pueda volver a compilar.
const OLD: &str = "D:/dev/entregas/0.4.4/slipcast.paquete";
const TYPED: &str = "esperar 300\npuntero 0.25 0.5\nclic izquierdo\ntexto ñandú";

/// El servicio de la anterior, sacado del paquete a la carpeta de la prueba.
fn old_host(place: &Place) -> PathBuf {
    let bytes = std::fs::read(OLD).expect("falta el paquete de la versión anterior");
    let package = Package::open(&bytes).unwrap();
    let program = place.folder.join("anterior").join("slipcast-host.exe");
    if !program.exists() {
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(&program).unwrap();
        std::io::copy(&mut package.host().unwrap(), &mut file).unwrap();
    }
    program
}

fn old_version() -> String {
    Package::open(&std::fs::read(OLD).unwrap()).unwrap().version().to_owned()
}

/// El `mirror-sim.exe` de la anterior, que recuerda quién es en esa carpeta.
struct OldPhone(PathBuf);

impl OldPhone {
    fn start(&self, args: &[&str]) -> Child {
        let sim = std::env::var_os("MIRROR_SIM_ANTERIOR").expect("falta MIRROR_SIM_ANTERIOR: ver arriba");
        let mut program = Program::new(sim);
        program.arg("--datos").arg(&self.0).args(args);
        program.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        program.creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap()
    }

    /// Lo que cuenta al terminar.
    fn result(running: Child) -> Value {
        let output = running.wait_with_output().unwrap();
        serde_json::from_slice(&output.stdout).expect("el celular no contó nada")
    }

    fn run(&self, args: &[&str]) -> Value {
        Self::result(self.start(args))
    }
}

/// Lo que hizo el agente, que solo lo anota.
fn check_input(place: &Place) {
    let log = place.wait_log("agente", "texto de 5 caracteres");
    assert!(log.contains("pulsar Left en (16384, 32768)"), "{log}");
}

fn content() -> Vec<u8> {
    (0..3_000_000u32).map(|i| (i * 7 % 253) as u8).collect()
}

/// La ventana ve el celular, y a la vez hace `meanwhile`.
fn show_phone(ui: &Ui, id: DeviceId, meanwhile: impl FnOnce()) {
    ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
    let mut decoder = openh264::decoder::Decoder::new().unwrap();
    for i in 0..30 {
        let frame = ui.find(|event| match event {
            UiEvent::PhoneFrame { frame, .. } => Some(frame),
            _ => None,
        });
        assert!(decoder.decode(&frame.data).unwrap().is_some(), "cuadro {i}");
    }
    meanwhile();
    ui.ask(UiRequest::PhoneInput { id, events: vec![InputEvent::Global(GlobalAction::Home)] });
    ui.ask(UiRequest::ClosePhone { id });
}

#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn el_celular_de_antes_con_el_pc_de_ahora() {
    let place = Place::new();
    let _console = Console::start(&place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let phone = OldPhone(place.folder.join("celular"));
    let guide = place.folder.join("guion.txt");
    std::fs::write(&guide, TYPED).unwrap();

    // Se une, ve el PC y lo maneja.
    let guide = guide.to_string_lossy();
    let seen = phone.run(&["--invitacion", &ui.invite(), "--segundos", "3", "--entrada", &guide]);
    println!("mirando: {seen:#}");
    assert_eq!((&seen["ended"], &seen["path"]), (&Value::Null, &Value::from("local")));
    assert_eq!((&seen["interruptions"], &seen["decode_errors"]), (&0.into(), &0.into()));
    assert!(seen["pictures"].as_u64().unwrap() > 100, "{seen}");
    check_input(&place);
    // La ventana sabe qué versión lleva ese celular.
    assert_eq!(ui.until(|state| state.devices[0].version.clone()), old_version());

    // El PC ve el celular y lo toca. Es otro, porque uno que se abre de nuevo cambia de puerto y dentro de este
    // equipo no hay forma de encontrarlo.
    let other = OldPhone(place.folder.join("otro"));
    let received = place.folder.join("recibidos en el celular");
    let folder = received.to_string_lossy();
    let showing =
        other.start(&["--invitacion", &ui.invite(), "--mostrar", "--recibir", &folder, "--segundos", "30"]);
    let known = ui.state().devices[0].id;
    let id = ui.until(|state| state.devices.iter().map(|device| device.id).find(|id| *id != known));
    // Y le envía un archivo mientras lo ve.
    let sent = place.folder.join("viaje ñ.bin");
    std::fs::write(&sent, content()).unwrap();
    show_phone(&ui, id, || {
        ui.ask(UiRequest::SendFile { id, path: sent.to_string_lossy().into_owned() });
        ui.find(|event| match event {
            UiEvent::FileProgress { sent, size, failed, incoming, .. } => {
                assert!(!failed && !incoming);
                (sent == size).then_some(())
            }
            _ => None,
        });
    });
    let shown = OldPhone::result(showing);
    println!("mostrándose: {shown:#}");
    assert!(shown["frames"].as_u64().unwrap() >= 30 && shown["ended"] == "remote", "{shown}");
    assert_eq!(shown["files"], serde_json::json!(["viaje ñ.bin"]));
    assert!(std::fs::read(received.join("viaje ñ.bin")).unwrap() == content());
}

/// Al parar el servicio, como al actualizarlo, el celular no se queda esperando.
#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn el_celular_de_antes_se_entera_de_lo_que_le_pasa_al_pc() {
    let mut pc = Pc::start();
    let phone = OldPhone(pc.place.folder.join("celular"));
    let ui = pc.place.ui();
    phone.run(&["--invitacion", &ui.invite(), "--unir"]);
    let watching = phone.start(&["--segundos", "20"]);
    ui.until(|state| state.devices[0].viewing_pc.then_some(()));
    pc.stop();
    let seen = OldPhone::result(watching);
    assert_eq!(seen["ended"], "remote", "el PC se despidió: {seen}");
}

#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn el_pc_de_antes_con_el_celular_de_ahora() {
    let place = Place::new();
    let _console = Console::of(&old_host(&place), &place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let data = place.folder.join("celular");
    let mut phone = mirror_sim::Phone::open(Some(&data), true).unwrap();
    let pc = phone.pair(&ui.invite()).unwrap();
    let mut plan = Plan::seconds(3);
    plan.script = script::parse(TYPED).unwrap();
    let seen = phone.watch(pc, &plan).unwrap();
    println!("mirando: {seen:?}");
    assert_eq!((seen.ended, seen.interruptions, seen.decode_errors), (None, 0, 0));
    assert!(seen.pictures > 100 && seen.path == Some(PathKind::Local));
    check_input(&place);

    // Un archivo desde la ventana del PC.
    let (id, sent, received) = (phone.id(), place.folder.join("viaje ñ.bin"), place.folder.join("recibidos"));
    std::fs::write(&sent, content()).unwrap();
    phone.save_files_in(&received);
    let receiving = std::thread::spawn(move || {
        let shown = phone.show(LONG).unwrap();
        (phone, shown)
    });
    // Por otra ventana, que no lee nada: lo que cuenta de los envíos ha cambiado, y las dos partes de un PC son siempre de
    // la misma versión.
    let sending = place.ui();
    sending.ask(UiRequest::SendFile { id, path: sent.to_string_lossy().into_owned() });
    let (mut phone, shown) = receiving.join().unwrap();
    assert_eq!(shown.files, ["viaje ñ.bin"], "{shown:?}");
    assert!(std::fs::read(received.join("viaje ñ.bin")).unwrap() == content());

    // Y el celular en el PC.
    let showing = std::thread::spawn(move || phone.show(LONG).unwrap());
    show_phone(&ui, id, || {});
    let shown = showing.join().unwrap();
    assert_eq!(shown.input, [InputEvent::Global(GlobalAction::Home), InputEvent::ReleaseAll]);
}

/// Lo que la 0.4.x no sabe hacer se nota enseguida, y no estropea nada de lo que sí sabe. La app ni lo intenta: mira
/// antes la versión del PC, pero puede no saberla.
#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn al_pc_de_antes_no_le_hace_dano_lo_nuevo() {
    let place = Place::new();
    let _console = Console::of(&old_host(&place), &place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    let pc = phone.pair(&ui.invite()).unwrap();
    let mine = place.folder.join("nota.txt");
    std::fs::write(&mine, "hola").unwrap();
    phone.visit(pc).unwrap();
    assert_eq!(phone.send_file(pc, &mine).unwrap(), SendEnd::Refused);
    // Un texto ni siquiera lo entiende: se calla. Y lo siguiente va igual.
    phone.share_text(pc, "un texto").unwrap();
    assert_eq!(phone.send_file(pc, &mine).unwrap(), SendEnd::Refused);
    // Lo que se copia sí sabe recibirlo.
    let text = "copiado".to_owned();
    phone.endpoint().send(Command::Ctl { peer: pc, msg: CtlMsg::Clipboard { text } });
    place.wait_log("agente", "portapapeles solo anotado");
    phone.leave(pc);

    let alert = Alert {
        key: 7,
        package: "com.whatsapp".into(),
        app: "WhatsApp".into(),
        title: "Ana".into(),
        text: "¿Vienes?".into(),
    };
    assert!(!phone.alert(pc, alert).unwrap(), "ese PC no sabe enseñarla");
    let state = phone.state_of(pc).expect("tiene que seguir contestando");
    assert_eq!(state.app_version, old_version());
    let seen = phone.watch(pc, &Plan::seconds(2)).unwrap();
    assert!(seen.pictures > 30 && seen.decode_errors == 0 && seen.interruptions == 0, "{seen:?}");
}

/// El mismo PC se actualiza y después vuelve atrás, sin que nadie tenga que unirse otra vez.
#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn los_datos_valen_al_actualizar_y_al_volver() {
    let place = Place::new();
    let port = free_port();
    let looks = |phone: &mut mirror_sim::Phone, pc| {
        // Con margen: cada vez se acaba de abrir otra consola.
        let seen = phone.watch(pc, &Plan::seconds(2)).unwrap();
        assert!(seen.pictures > 30 && seen.decode_errors == 0, "{seen:?}");
    };
    // Lo guarda un hilo aparte, y soltar la consola es matarla.
    let saved = || std::thread::sleep(Duration::from_millis(500));
    let mut first = mirror_sim::Phone::open(None, true).unwrap();
    let mut second = mirror_sim::Phone::open(None, true).unwrap();

    let console = Console::of(&old_host(&place), &place, port, &["--sintetico"]);
    let pc = first.pair(&place.ui().invite()).unwrap();
    looks(&mut first, pc);
    saved();
    drop(console);

    let console = Console::start(&place, port, &["--sintetico"]);
    let ui = place.ui();
    let state = ui.state();
    assert_eq!((state.id, state.devices.len()), (pc, 1), "es el mismo PC y no olvidó a nadie");
    looks(&mut first, pc);
    assert_eq!(second.pair(&ui.invite()).unwrap(), pc);
    saved();
    drop(console);

    let _console = Console::of(&old_host(&place), &place, port, &["--sintetico"]);
    drop(place.ui());
    looks(&mut first, pc);
    looks(&mut second, pc);
}

/// Suspenderlo desde el celular y arrepentirse, y después dejar que lo haga. En la consola el PC solo lo anota.
#[test]
#[ignore = "necesita los programas de la versión anterior"]
fn el_pc_de_antes_avisa_de_que_se_va_y_se_despide() {
    let place = Place::new();
    let _console = Console::of(&old_host(&place), &place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let phone = Phone::open(&mirror_core::identity::Identity::generate_seed(), Vec::new());
    phone.endpoint.send(Command::AcceptInvite { text: ui.invite(), cable: false });
    let pc = phone.find(|event| match event {
        Event::PeerUpdated { peer, newly_paired: true } => Some(peer.id),
        _ => None,
    });
    phone.watch(pc);
    phone.frame(true);
    let result = |phone: &Phone| {
        phone.find(|event| match event {
            Event::Signal { body: SignalBody::PowerAck { result, .. }, .. } => Some(result),
            _ => None,
        })
    };
    let suspend = || {
        let body = SignalBody::Power { action: PowerAction::Suspend, force: false };
        phone.endpoint.send(Command::Signal { peer: pc, body });
        assert_eq!(result(&phone), PowerResult::Scheduled);
    };
    suspend();
    phone.find(|event| {
        matches!(event, Event::Ctl { msg: CtlMsg::PowerCountdown { action: PowerAction::Suspend, .. }, .. })
            .then_some(())
    });
    phone.endpoint.send(Command::Signal { peer: pc, body: SignalBody::CancelPower });
    assert_eq!(result(&phone), PowerResult::Cancelled);
    suspend();
    let goodbye = phone.find(|event| match event {
        Event::Signal { body: SignalBody::Farewell { reason }, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(goodbye, FarewellReason::Suspend);
}
