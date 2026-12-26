//! Todo junto y en procesos separados, como lo usaría cualquiera: `slipcast-host consola`,
//! `slipcast-host emparejar`, un cliente de la tubería de la interfaz y el celular simulado.
//! Nada toca el teclado, el ratón, el portapapeles ni el escritorio.
#![cfg(windows)]

mod service_util;

use mirror_core::DisconnectReason;
use mirror_proto::ipc::*;
use mirror_proto::pairing::PairInvite;
use mirror_proto::session::*;
use mirror_proto::{DeviceKind, Language};
use mirror_sim::{script, Phone, Plan, Report};
use service_util::{free_port, Console, Joining, Place, LONG};
use std::time::Duration;

/// Imagen íntegra, a su ritmo y pronto. El margen de tiempo es para un equipo ocupado.
fn check(report: &Report) {
    println!(
        "conectar {:.0} ms, primer cuadro {:.0} ms, {} cuadros a {:.1}, {:?}",
        report.connect_ms,
        report.first_frame_ms.unwrap_or(f64::NAN),
        report.frames,
        report.fps,
        report.latency_us
    );
    assert_eq!((report.ended, report.interruptions, report.decode_errors), (None, 0, 0), "{report:?}");
    assert_eq!(report.path, Some(PathKind::Local));
    assert!(report.first_frame_ms.is_some_and(|ms| ms < 3_000.0), "{report:?}");
    assert!((50.0..70.0).contains(&report.fps) && report.pictures == report.frames, "{report:?}");
    assert_eq!(report.picture_size, (1920, 1080));
}

#[test]
fn de_emparejar_a_volver_a_conectar() {
    let place = Place::new();
    let port = free_port();
    let console = Console::start(&place, port, &["--sintetico"]);
    let joining = Joining::open(&place, &[]);
    let data = place.folder.join("celular");
    let mut phone = Phone::open(Some(&data), true).unwrap();
    let pc = phone.pair(&joining.code()).unwrap();
    assert!(joining.joined(), "la orden de emparejar no se enteró");

    // Ver y manejar. El agente solo anota lo que haría.
    let mut plan = Plan::seconds(3);
    plan.script = script::parse(
        "esperar 500\npuntero 0.25 0.5\nclic izquierdo\nrueda 0 -120\nbajar 0x1D\nesperar 100\ntexto ñandú\nsubir 0x1D",
    )
    .unwrap();
    check(&phone.watch(pc, &plan).unwrap());
    // Lo último, al desconectar, es soltarlo todo otra vez.
    place.wait_log("agente", "soltar una tecla");
    std::thread::sleep(Duration::from_millis(200));
    let log = place.log("agente");
    let done: Vec<&str> = log.lines().filter_map(|line| line.split("solo anotada: ").nth(1)).collect();
    let expected = [
        // Al arrancar, por si el servicio anterior se cayó con algo pulsado.
        "soltar todo",
        "pulsar Left en (16384, 32768)",
        "soltar Left en (16384, 32768)",
        "rueda (0, -120)",
        "pulsar una tecla",
        "texto de 5 caracteres",
        "soltar una tecla",
        "soltar todo",
    ];
    assert_eq!(done.len(), expected.len(), "{done:#?}");
    assert!(done.iter().zip(expected).all(|(done, expected)| done.starts_with(expected)), "{done:#?}");
    assert!(!log.contains("ñandú"), "lo escrito no se anota");

    // Volver sin emparejar: la misma app, la app reabierta y el PC reiniciado.
    check(&phone.watch(pc, &Plan::seconds(1)).unwrap());
    drop(phone);
    let mut phone = Phone::open(Some(&data), true).unwrap();
    assert_eq!(phone.pcs(), [pc]);
    check(&phone.watch(pc, &Plan::seconds(1)).unwrap());
    drop(console);
    let _console = Console::start(&place, port, &["--sintetico"]);
    drop(place.ui());
    // Con margen: Windows tarda a veces un segundo en crear el proceso del agente.
    check(&phone.watch(pc, &Plan::seconds(4)).unwrap());
}

/// Las otras dos vías, y lo que se le dice a quien está delante del PC.
#[test]
fn de_cerca_y_por_cable_tambien_se_une() {
    let place = Place::new();
    let port = free_port();
    let console = Console::start(&place, port, &["--sintetico"]);
    let mut joining = Joining::open(&place, &[]);
    joining.code();
    let near = std::thread::spawn(move || {
        let mut phone = Phone::open(None, true).unwrap();
        phone.use_digits("048291").unwrap();
        phone.pair_near(([127, 0, 0, 1], port).into(), |_, _| {}).unwrap()
    });
    assert!(joining.wait_note("Escribe el número").contains("intentos: 3"));
    joining.write("048292");
    joining.wait_note("intentos: 2");
    joining.write("048291");
    joining.wait_note("aceptes en Windows");
    let pc = near.join().unwrap();
    assert!(joining.joined());

    let joining = Joining::open(&place, &["--cable"]);
    let code = joining.code();
    assert!(PairInvite::from_text(&code).unwrap().cable);
    // Leída con la cámara no vale.
    let mut phone = Phone::open(None, true).unwrap();
    assert!(phone.pair(&code).is_err());
    assert_eq!(phone.pair_by_cable(&code).unwrap(), pc);
    assert!(joining.joined());
    check(&phone.watch(pc, &Plan::seconds(1)).unwrap());

    // Quien dice que no en Windows no deja entrar a nadie.
    drop(console);
    let _console = Console::start(&place, port, &["--sintetico", "--al-unir", "no"]);
    let joining = Joining::open(&place, &[]);
    let mut stranger = Phone::open(None, true).unwrap();
    let refused = stranger.pair(&joining.code()).unwrap_err().to_string();
    assert!(refused.contains("no se aceptó"), "{refused}");
    joining.wait_note("se contestó que no");
    assert_ne!(joining.code(), code, "y enseña otro código");
    assert_eq!(place.ui().state().devices.len(), 2);
}

/// El servicio presenta al celular y al que se queda en casa. Después, sin él, se entienden solos.
#[test]
fn con_el_pc_apagado_el_ayudante_atiende_al_celular() {
    let place = Place::new();
    let console = Console::start(&place, 0, &["--sintetico"]);
    let ui = place.ui();
    let mut helper = Phone::open_helper(None, true).unwrap();
    let mut phone = Phone::open(None, true).unwrap();
    let pc = helper.pair(&ui.invite()).unwrap();
    ui.joined();
    assert_eq!(phone.pair(&ui.invite()).unwrap(), pc);
    let helping = std::thread::spawn(move || helper.help(Duration::from_secs(5)).unwrap());
    assert_eq!(phone.wake(pc).unwrap(), ["Ayudante simulado"]);
    let kinds: Vec<_> = ui.state().devices.iter().map(|device| device.kind).collect();
    assert!(kinds.len() == 2 && kinds.contains(&DeviceKind::Watcher), "{kinds:?}");
    drop(console);
    assert_eq!(phone.wake(pc).unwrap(), ["Ayudante simulado"]);
    assert_eq!(helping.join().unwrap().len(), 2);
}

/// Un PC sin ningún codificador que funcione. La sesión sigue abierta: la imagen puede volver, y lo demás va.
#[test]
fn el_celular_y_la_ventana_saben_por_que_no_hay_imagen() {
    let place = Place::new();
    let broken = ["--sintetico", "--codificador", "tarjeta", "--romper", "tarjeta:0"];
    let _console = Console::start(&place, 0, &broken);
    let ui = place.ui();
    let mut phone = Phone::open(None, true).unwrap();
    let pc = phone.pair(&ui.invite()).unwrap();
    let seen = phone.watch(pc, &Plan::seconds(2)).unwrap();
    let told = (seen.no_picture, seen.stream_ended);
    assert_eq!(told, (Some(NoPicture::NoEncoder), Some(StreamEndReason::Failed)));
    assert_eq!((seen.pictures, seen.ended, seen.interruptions), (0, None, 0));
    assert_eq!(ui.state().no_picture, Some(NoPicture::NoEncoder));
}

/// Un informe hecho con registros de verdad: sirve para entender qué pasó y no dice de quién es.
#[test]
fn el_informe_cuenta_lo_que_paso_sin_decir_quien_es_nadie() {
    let place = Place::new();
    let _console = Console::start(&place, 0, &["--sintetico"]);
    let ui = place.ui();
    let mut phone = Phone::open(None, true).unwrap();
    let pc = phone.pair(&ui.invite()).unwrap();
    let id = ui.first_device();
    ui.ask(UiRequest::Rename { id, name: "El de Ximena".into() });
    check(&phone.watch(pc, &Plan::seconds(1)).unwrap());
    // Quien ya no está en la lista también sale en los registros.
    let mut helper = Phone::open_helper(None, true).unwrap();
    helper.pair(&ui.invite()).unwrap();
    ui.until(|state| state.devices.iter().any(|device| device.id == helper.id()).then_some(()));
    ui.ask(UiRequest::Forget { id: helper.id() });
    let report = || {
        ui.ask(UiRequest::Report {
            window: "2026-12-23 15:42:01 INFO  app: la ventana de El de Ximena\n".into(),
        });
        ui.find(|event| match event {
            UiEvent::Report { text } => Some(text),
            _ => None,
        })
    };
    let spanish = report();
    // Los registros son los mismos: a quien los lee en inglés solo le cambia lo que escribe el servicio.
    ui.ask(UiRequest::Language(Language::En));
    let english = report();
    let computer = std::env::var("COMPUTERNAME").unwrap();
    let account = std::env::var("USERNAME").unwrap();
    for (text, expected) in [
        (&spanish, ["Informe de Slipcast", "Versión: ", "«Celular 1» conectado", "la ventana de Celular 1"]),
        (&english, ["Slipcast report", "Version: ", "«Phone 1» conectado", "la ventana de Phone 1"]),
    ] {
        // Lo último es del registro del agente, que es otro proceso.
        let always = ["Windows: 10.0.", "«[nombre]» quiere unirse", "soltar todo"];
        for expected in expected.into_iter().chain(always) {
            assert!(text.contains(expected), "falta «{expected}» en:\n{text}");
        }
        for private in ["simulado", "Ximena", &computer, &account] {
            assert!(!text.to_lowercase().contains(&private.to_lowercase()), "«{private}» sigue en:\n{text}");
        }
    }
}

#[test]
fn el_pc_ve_y_maneja_el_celular() {
    let place = Place::new();
    let _console = Console::start(&place, 0, &["--sintetico"]);
    let ui = place.ui();
    let mut phone = Phone::open(None, true).unwrap();
    phone.pair(&ui.invite()).unwrap();
    let id = ui.first_device();

    for round in 0..2 {
        let mut app = phone;
        let showing = std::thread::spawn(move || {
            let shown = app.show(LONG).unwrap();
            (app, shown)
        });
        ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
        let info = ui.find(|event| match event {
            UiEvent::PhoneStream { info, .. } => Some(info),
            _ => None,
        });
        assert_eq!((info.width, info.height, info.codec), (540, 1230, Codec::H264));
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        for i in 0..60 {
            let frame = ui.find(|event| match event {
                UiEvent::PhoneFrame { frame, .. } => Some(frame),
                _ => None,
            });
            assert!(i > 0 || frame.keyframe, "lo primero tiene que ser una clave");
            assert!(frame.capture_us <= frame.encoded_us && frame.encoded_us < frame.capture_us + 500_000);
            assert!(decoder.decode(&frame.data).unwrap().is_some(), "cuadro {i} de la vuelta {round}");
        }
        let state = ui.find(|event| match event {
            UiEvent::State(state) if state.devices[0].viewed_from_pc => Some(state),
            _ => {
                ui.ask(UiRequest::Subscribe);
                None
            }
        });
        assert!(state.devices[0].phone.is_some_and(|phone| phone.can_control), "{state:?}");

        // Un toque, un arrastre y texto. Al cerrar, lo que quedara pulsado se suelta.
        let touch = |phase, x| InputEvent::Touch { id: 0, phase, pos: Point { x, y: 9 } };
        ui.ask(UiRequest::PhoneInput { id, events: vec![touch(TouchPhase::Down, 1)] });
        for x in 2..30 {
            ui.ask(UiRequest::PhoneTouchMove {
                id,
                touches: vec![TouchPoint { id: 0, pos: Point { x, y: 9 } }],
            });
            std::thread::sleep(Duration::from_millis(3));
        }
        let typed = InputEvent::Text("ñ".into());
        ui.ask(UiRequest::PhoneInput { id, events: vec![touch(TouchPhase::Up, 30), typed.clone()] });
        ui.ask(UiRequest::ClosePhone { id });
        let (app, shown) = showing.join().unwrap();
        println!("vuelta {round}: conectó en {:?} ms, {} cuadros", shown.connect_ms, shown.frames);
        // El PC lo llamó, así que al terminar también cuelga.
        assert_eq!(shown.ended, Some(DisconnectReason::Remote));
        let expected = [touch(TouchPhase::Down, 1), touch(TouchPhase::Up, 30), typed, InputEvent::ReleaseAll];
        assert_eq!(shown.input, expected);
        assert!(shown.touch_moves > 5, "{shown:?}");
        phone = app;
    }
}
