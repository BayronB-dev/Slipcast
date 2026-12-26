//! El servicio entero con un agente de verdad en otro proceso y un núcleo de mentira.
//!
//! El agente transmite un texto sintético: no captura el escritorio, no toca el teclado,
//! el ratón ni el portapapeles, y solo anota lo que haría.
#![cfg(windows)]

mod service_util;

use crossbeam_channel::{unbounded, Receiver, Sender};
use mirror_core::sending::SendEnd;
use mirror_core::{Command, DisconnectReason, Event, PathInfo, PeerRecord};
use mirror_host::service::orders::Input;
use mirror_host::service::store::Store;
use mirror_host::service::supervisor::Supervisor;
use mirror_host::service::{run, Core, Events, Notice, RECEIVED};
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, DeviceKind};
use service_util::*;
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

struct FakeCore(Sender<Command>);

impl Core for FakeCore {
    fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}

struct Bench {
    events: Mutex<Events>,
    commands: Receiver<Command>,
    notify: Sender<Notice>,
    service: Option<JoinHandle<anyhow::Result<()>>>,
    place: Place,
}

fn phone() -> PeerRecord {
    PeerRecord {
        id: DeviceId::from_public_key(&[5; 32]),
        kind: DeviceKind::Phone,
        name: "Celular de prueba".into(),
        public_key: [5; 32],
        pair_key: [6; 32],
        paired_at_ms: 1,
        known_addrs: Vec::new(),
        macs: Vec::new(),
        cloud_url: None,
        cloud_pass: None,
        via: None,
    }
}

impl Bench {
    fn start() -> Self {
        Self::with(&[])
    }

    /// Con algo más en la línea de órdenes del agente.
    fn with(more: &[&str]) -> Self {
        let place = Place::new();
        let store = Store::open(&place.folder, false).unwrap();
        let mut saved = store.load().unwrap();
        saved.peers.push(phone());
        store.save(&saved).unwrap();
        let mut options = place.options();
        options.agent.args.extend(more.iter().map(|arg| (*arg).to_owned()));
        let (notify, notices) = unbounded();
        let (sent, commands) = unbounded();
        let (give, given) = unbounded::<Events>();
        let service = std::thread::spawn(move || {
            run(options, &notices, move |config, events| {
                assert_eq!(config.peers.len(), 1, "el núcleo recibe lo guardado");
                give.send(events).unwrap();
                Ok(Box::new(FakeCore(sent)))
            })
        });
        let events = Mutex::new(given.recv_timeout(LONG).expect("el servicio no arrancó"));
        Self { events, commands, notify, service: Some(service), place }
    }

    fn tell(&self, event: Event) {
        (self.events.lock().unwrap())(event);
    }

    fn connect(&self) {
        let view = ViewRequest { max_fps: 60, ..ViewRequest::new(StreamKind::PcScreen) };
        let (peer, want) = (phone().id, SessionWant { view_pc: true, view_phone: false });
        self.tell(Event::Connecting { peer, want, view: Some(view), asked: true });
        self.tell(self.connected());
    }

    fn connected(&self) -> Event {
        let remote = "127.0.0.1:47821".parse().unwrap();
        Event::Connected {
            peer: phone().id,
            path: PathInfo { kind: PathKind::Local, remote, local_ip: None },
        }
    }

    /// Espera la primera orden que cumpla la condición. Ninguna puede cortar la sesión.
    fn find<T>(&self, mut pick: impl FnMut(Command) -> Option<T>) -> T {
        let deadline = Instant::now() + LONG;
        loop {
            let command = self.commands.recv_deadline(deadline).expect("no llegó lo que se esperaba");
            let cuts = matches!(command, Command::Disconnect { .. })
                || matches!(&command, Command::Ctl { msg: CtlMsg::StreamEnded { .. }, .. });
            assert!(!cuts, "se cortó la sesión: {command:?}");
            if let Some(found) = pick(command) {
                return found;
            }
        }
    }

    fn frame(&self, keyframe: bool) -> VideoPacket {
        self.find(|command| match command {
            Command::Video { packet, .. } if packet.keyframe || !keyframe => Some(packet),
            _ => None,
        })
    }

    /// Lo que dice de eso Diagnóstico.
    fn row(&self, name: &str) -> Option<String> {
        let ui = self.place.ui();
        ui.ask(UiRequest::Diagnostics);
        let lines = ui.find(|event| match event {
            UiEvent::Diagnostics(told) => Some(told.lines),
            _ => None,
        });
        lines.into_iter().find(|(found, _)| found == name).map(|(_, value)| value)
    }

    fn stop(&mut self) {
        let _ = self.notify.send(Notice::Stop(FarewellReason::ServiceStop));
        if let Some(service) = self.service.take() {
            service.join().unwrap().unwrap();
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.stop();
        }
    }
}

#[test]
fn matar_al_agente_recupera_la_imagen_sin_cortar_la_sesion() {
    let bench = Bench::start();
    bench.connect();
    let info = bench.find(|command| match command {
        Command::Ctl { msg: CtlMsg::StreamInfo(info), .. } => Some(info),
        _ => None,
    });
    let first = bench.frame(true);
    assert_eq!((info.width, info.height, info.fps), (1920, 1080, 60));
    (0..30).for_each(|_| _ = bench.frame(false));

    for round in 0..2 {
        let [agent] = agents()[..] else { panic!("debe haber un solo agente: {:?}", agents()) };
        kill(agent);
        while bench.commands.try_recv().is_ok() {}
        let killed = Instant::now();
        // Lo que estuviera en camino no cuenta: hace falta un cuadro clave nuevo.
        let next = bench.frame(true);
        println!("vuelta {round}: imagen de nuevo a los {:?}", killed.elapsed());
        assert!((next.frame_id.wrapping_sub(first.frame_id) as i32) > 0, "la numeración sigue creciendo");
        assert!(killed.elapsed() < Duration::from_secs(8), "{:?}", killed.elapsed());
        assert!(!agents().contains(&agent));
        (0..10).for_each(|_| _ = bench.frame(false));
    }
    // Dos caídas con el mismo codificador: el último agente ya va por otro.
    let (using, avoided) = (bench.row("Codificador en uso"), bench.row("Codificadores descartados"));
    println!("{using:?} sin {avoided:?}");
    assert_eq!(avoided.as_deref(), Some("nvenc:h264"));
    assert!(using.is_some_and(|step| step.contains("Windows")));
}

/// De eso se ocupa el agente solo. El servicio se entera de por dónde sigue, y nadie corta ni reinicia nada.
#[test]
fn un_codificador_que_se_rompe_en_marcha_no_corta_la_sesion() {
    for how in ["nvenc:20", "nvenc:20:colgado"] {
        let bench = Bench::with(&["--romper", how]);
        bench.connect();
        (0..120).for_each(|_| _ = bench.frame(false));
        let using = bench.row("Codificador en uso");
        assert_eq!(using.as_deref(), Some("H.264, de la tarjeta a través de Windows"), "{how}");
        assert_eq!(bench.row("Codificadores descartados"), None);
        assert_eq!(bench.row("Arranques del agente").as_deref(), Some("1"));
    }
}

/// Un PC que no puede codificar: lo saben el celular y la ventana, y la sesión sigue por si se arregla.
#[test]
fn sin_ningun_codificador_se_dice_en_el_acto() {
    let bench = Bench::with(&["--evitar", "nvenc:hevc,nvenc:h264,vendor:h264,windows:h264"]);
    let asked = Instant::now();
    bench.connect();
    let mut told = Vec::new();
    while told.len() < 2 {
        match bench.commands.recv_timeout(LONG).expect("nadie le dijo nada al celular") {
            Command::Ctl { msg: msg @ (CtlMsg::NoPicture { .. } | CtlMsg::StreamEnded { .. }), .. } => {
                told.push(msg);
            }
            Command::Disconnect { .. } => panic!("la sesión tiene que seguir"),
            _ => {}
        }
    }
    println!("se dijo a los {:?}", asked.elapsed());
    let ended = CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::Failed };
    assert_eq!(told, [CtlMsg::NoPicture { why: NoPicture::NoEncoder }, ended]);
    assert!(asked.elapsed() < Duration::from_secs(6), "{:?}", asked.elapsed());
    assert_eq!(bench.place.ui().until(|state| state.no_picture), NoPicture::NoEncoder);
}

#[test]
fn sin_nadie_mirando_no_sale_nada_y_al_parar_no_queda_nada() {
    let mut bench = Bench::start();
    bench.find(|command| match command {
        Command::SetHostState(state) if state.remote_ready => Some(()),
        _ => None,
    });
    std::thread::sleep(Duration::from_millis(1500));
    let video = |command: Command| matches!(command, Command::Video { .. });
    assert!(!bench.commands.try_iter().any(video), "nadie pidió ver nada");

    bench.connect();
    bench.frame(true);
    bench.tell(Event::Interrupted { peer: phone().id });
    std::thread::sleep(Duration::from_millis(300));
    bench.commands.try_iter().for_each(drop);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!bench.commands.try_iter().any(video), "durante el corte tampoco");
    bench.tell(bench.connected());
    bench.frame(true);

    assert_eq!(agents().len(), 1);
    let start = Instant::now();
    bench.stop();
    println!("parar tardó {:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());
    assert!(agents().is_empty(), "el agente debe terminar con el servicio");
    let farewell =
        |command: Command| matches!(command, Command::Farewell { reason: FarewellReason::ServiceStop, .. });
    assert!(bench.commands.try_iter().any(farewell), "hay que despedirse");
}

/// Lo que llega del celular alcanza al agente, que aquí solo lo anota.
#[test]
fn la_entrada_llega_al_agente_y_el_registro_no_guarda_lo_escrito() {
    let bench = Bench::start();
    bench.connect();
    bench.frame(true);
    let peer = phone().id;
    let pos = Point { x: 1000, y: 2000 };
    bench.tell(Event::Pointer { peer, pointer: PointerState { seq: 7, pos } });
    let events = vec![
        InputEvent::Button { button: MouseButton::Left, down: true, pos },
        InputEvent::Text("contraseña-secreta".into()),
    ];
    bench.tell(Event::Input { peer, events });
    bench.tell(Event::Ctl { peer, msg: CtlMsg::Clipboard { text: "copiado-secreto".into() } });
    // El eco confirma que el agente cumplió el movimiento.
    bench.find(|command| match command {
        Command::Cursor { cursor, .. } if cursor.echo == 7 => Some(()),
        _ => None,
    });
    let deadline = Instant::now() + LONG;
    while !bench.place.log("agente").contains("portapapeles solo anotado") {
        assert!(Instant::now() < deadline, "{}", bench.place.log("agente"));
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = bench.place.log("agente");
    assert!(log.contains("pulsar Left en (1000, 2000)") && log.contains("texto de 18 caracteres"), "{log}");
    assert!(!log.contains("secret"), "{log}");
}

/// Cada estación de ventanas tiene su portapapeles: la prueba se repite en otro proceso, dentro de una propia, y el
/// agente nace en la de quien lo lanza. El de la persona no se toca nunca.
#[test]
fn lo_que_se_copia_en_un_lado_se_pega_en_el_otro() {
    const DONE: &str = "MIRROR_PRUEBA_EN_ESTACION_PROPIA";
    let Some(done) = std::env::var_os(DONE) else {
        let done = std::env::temp_dir().join(format!("mirror-portapapeles-{}", std::process::id()));
        // Lo hereda el otro proceso, y las demás pruebas no lo miran.
        std::env::set_var(DONE, &done);
        let code = run_in_own_station("lo_que_se_copia_en_un_lado_se_pega_en_el_otro");
        std::env::remove_var(DONE);
        assert!(code == 0 && std::fs::remove_file(&done).is_ok(), "falló allí, con {code}");
        return;
    };
    let bench = Bench::with(&["--portapapeles-real", "--codificador", "windows", "--grafica", "warp"]);
    bench.connect();
    bench.frame(true);
    // Primero hacia el celular: si el agente mirara otro portapapeles fallaría aquí, antes de escribir en él.
    copy("copiado en el PC");
    let copied = || {
        bench.find(|command| match command {
            Command::Ctl { msg: CtlMsg::Clipboard { text }, .. } => Some(text),
            _ => None,
        })
    };
    assert_eq!(copied(), "copiado en el PC");
    let msg = CtlMsg::Clipboard { text: "copiado en\nel celular".into() };
    bench.tell(Event::Ctl { peer: phone().id, msg });
    let deadline = Instant::now() + LONG;
    while paste() != "copiado en\r\nel celular" {
        assert!(Instant::now() < deadline, "no llegó: {:?}", paste());
    }
    // Lo del celular no se le devuelve: lo siguiente que recibe es lo que se copie después.
    copy("otra cosa");
    assert_eq!(copied(), "otra cosa");
    std::fs::write(done, "").unwrap();
}

#[test]
fn la_interfaz_ve_el_estado_y_el_celular_y_envia_archivos() {
    let bench = Bench::start();
    let (ui, peer) = (bench.place.ui(), phone().id);
    ui.ask(UiRequest::Subscribe);
    let state = ui.find(|event| match event {
        UiEvent::State(state) => Some(state),
        _ => None,
    });
    assert_eq!(state.devices[0].name, "Celular de prueba");

    // Ver el celular: se le llama, conecta y sus cuadros llegan a la interfaz.
    ui.ask(UiRequest::OpenPhone { id: peer, view: ViewRequest::new(StreamKind::PhoneScreen) });
    bench.find(|command| matches!(command, Command::Call { want, .. } if want.view_phone).then_some(()));
    let want = SessionWant { view_pc: false, view_phone: true };
    bench.tell(Event::Connecting { peer, want, view: None, asked: true });
    bench.tell(bench.connected());
    bench.find(|command| {
        matches!(command, Command::Ctl { msg: CtlMsg::StartView(view), .. } if view.stream == StreamKind::PhoneScreen)
            .then_some(())
    });
    for frame_id in 0..50 {
        let packet = VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe: frame_id == 0,
            recovery: false,
            capture_us: 0,
            encoded_us: 0,
            data: vec![frame_id as u8; 20_000],
        };
        let arrival = Default::default();
        bench.tell(Event::Video { peer, stream: StreamKind::PhoneScreen, packet, arrival });
        let seen = ui.find(|event| match event {
            UiEvent::PhoneFrame { frame, .. } => Some(frame),
            _ => None,
        });
        assert_eq!((seen.frame_id, seen.data.len()), (frame_id, 20_000));
    }
    ui.ask(UiRequest::PhoneInput { id: peer, events: vec![InputEvent::Global(GlobalAction::Home)] });
    bench.find(|command| matches!(command, Command::Input { .. }).then_some(()));

    // Un archivo, leído por el servicio con el permiso de la interfaz.
    let content: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 253) as u8).collect();
    let path = bench.place.folder.join("viaje ñ.bin");
    std::fs::write(&path, &content).unwrap();
    ui.ask(UiRequest::SendFile { id: peer, path: path.to_string_lossy().into_owned() });
    let bulk = |command| match command {
        Command::Bulk { msg, .. } => Some(msg),
        _ => None,
    };
    let BulkMsg::Offer { id, name, size } = bench.find(bulk) else { panic!() };
    assert_eq!((name.as_str(), size), ("viaje ñ.bin", 3_000_000));
    bench.tell(Event::Bulk { peer, msg: BulkMsg::Accept { id } });
    let mut received = Vec::new();
    loop {
        match bench.find(bulk) {
            BulkMsg::Chunk { offset, data, .. } => {
                assert_eq!(offset, received.len() as u64);
                received.extend(data);
                let received = received.len() as u64;
                bench.tell(Event::Bulk { peer, msg: BulkMsg::Progress { id, received } });
            }
            BulkMsg::Done { .. } => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(received == content);
    let sent = ui.find(|event| match event {
        UiEvent::FileProgress { sent, size, failed, .. } if sent == size => Some(!failed),
        _ => None,
    });
    assert!(sent);

    bench.tell(Event::Disconnected { peer, reason: DisconnectReason::Remote });
    let ended = ui.find(|event| match event {
        UiEvent::PhoneEnded { reason, .. } => Some(reason),
        _ => None,
    });
    assert_eq!(ended, StreamEndReason::StoppedLocally);
}

/// Con los núcleos de verdad en los dos lados. El celular conecta solo para enviar, sin ver nada, y se va.
#[test]
fn un_celular_deja_archivos_y_un_texto_en_el_pc() {
    let pc = Pc::start();
    let ui = pc.place.ui();
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    let id = phone.pair(&ui.invite()).unwrap();
    let mine = pc.place.folder.join("celular");
    std::fs::create_dir_all(&mine).unwrap();
    let content: Vec<u8> = (0..5_000_001u32).map(|i| (i * 7 % 253) as u8).collect();
    let [video, note, empty] = ["viaje ñ.mp4", "nota.txt", "vacio.txt"].map(|name| mine.join(name));
    std::fs::write(&video, &content).unwrap();
    std::fs::write(&note, "x").unwrap();
    std::fs::write(&empty, "").unwrap();

    ui.ask(UiRequest::Subscribe);
    phone.visit(id).unwrap();
    let started = Instant::now();
    for file in [&video, &note, &video] {
        assert_eq!(phone.send_file(id, file).unwrap(), SendEnd::Sent);
    }
    println!("10 MB en {:?}", started.elapsed());
    // El agente que pone el texto puede estar todavía arrancando.
    let deadline = Instant::now() + LONG;
    while phone.send_text(id, "texto-secreto").unwrap() != SendEnd::Sent {
        assert!(Instant::now() < deadline, "el texto no entra");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Y cuelga en cuanto se lo aceptan.
    assert_eq!(phone.send_file(id, &empty).unwrap(), SendEnd::Sent);
    phone.leave(id);

    // En cuanto el celular lo da por enviado, ya está entero y se puede abrir.
    let received = pc.place.folder.join(RECEIVED);
    for name in ["viaje ñ.mp4", "viaje ñ (2).mp4"] {
        assert!(std::fs::read(received.join(name)).unwrap() == content, "{name}");
    }
    let (mut seen, mut texts, mut told) = (Vec::new(), 0, None);
    ui.find(|event| {
        match event {
            UiEvent::FileProgress { transfer, name, sent, size, failed, incoming, .. } => {
                assert!(!failed && incoming, "{name}");
                if sent == size {
                    seen.push((transfer, name));
                }
            }
            UiEvent::TextReceived { .. } => texts += 1,
            UiEvent::FilesReceived { count, path, .. } => told = Some((count, path)),
            _ => {}
        }
        (told.is_some() && texts > 0).then_some(())
    });
    let names = [(1, "viaje ñ.mp4"), (2, "nota.txt"), (3, "viaje ñ.mp4"), (4, "vacio.txt")];
    let names = names.map(|(n, name)| (n, name.to_owned()));
    assert_eq!((seen, texts), (names.to_vec(), 1));
    let last = received.join("vacio.txt");
    assert!(std::fs::read(&last).unwrap().is_empty());
    assert_eq!(told, Some((4, last.to_string_lossy().into_owned())), "un solo aviso por todos");
    let log = pc.place.wait_log("agente", "portapapeles solo anotado");
    assert!(!log.contains("secreto"), "{log}");
}

/// Con los núcleos de verdad en los dos lados. El tono del celular simulado no suena en ningún sitio.
#[test]
fn el_sonido_del_celular_llega_mientras_se_pide() {
    let pc = Pc::start();
    let ui = pc.place.ui();
    let mut phone = mirror_sim::Phone::open(None, true).unwrap();
    phone.pair(&ui.invite()).unwrap();
    let (id, line) = (phone.id(), phone.endpoint().clone());
    let showing = std::thread::spawn(move || phone.show(LONG).unwrap());
    let ask = |enabled| ui.ask(UiRequest::PhoneSound { id, enabled });
    let state = || {
        ui.find(|event| match event {
            UiEvent::PhoneSound { state, .. } => Some(state),
            _ => None,
        })
    };
    let packet = || {
        ui.find(|event| match event {
            UiEvent::PhoneAudio { packet, .. } => Some(packet),
            _ => None,
        })
    };
    // Cuántas tramas de sonido llegan mientras pasan esos cuadros.
    let heard_during = |frames: u32| {
        let (mut seen, mut heard) = (0, 0);
        ui.find(|event| {
            seen += u32::from(matches!(event, UiEvent::PhoneFrame { .. }));
            heard += u32::from(matches!(event, UiEvent::PhoneAudio { .. }));
            (seen == frames).then_some(heard)
        })
    };

    ui.ask(UiRequest::OpenPhone {
        id,
        view: ViewRequest { audio: false, ..ViewRequest::new(StreamKind::PhoneScreen) },
    });
    assert_eq!(heard_during(20), 0, "nadie lo pidió");
    ask(true);
    assert_eq!(state(), PhoneSound::On);
    let mut decoder = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let (first, mut loudest) = (packet(), 0.0f32);
    for expected in first.seq + 1..first.seq + 40 {
        let packet = packet();
        assert_eq!(packet.seq, expected, "sin huecos ni repetidas");
        let mut sound = [0.0; 960];
        assert_eq!(decoder.decode_float(&packet.data, &mut sound, false).unwrap(), 480);
        loudest = sound.iter().fold(loudest, |peak, sample| peak.max(sample.abs()));
    }
    assert!((0.2..0.3).contains(&loudest), "{loudest}");

    ask(false);
    assert_eq!(state(), PhoneSound::Off);
    assert_eq!(heard_during(20), 0);

    // La red se corta y vuelve: nadie lo pide otra vez.
    ask(true);
    assert_eq!(state(), PhoneSound::On);
    packet();
    line.simulate_cut(true);
    ui.until(|state| state.devices[0].path.is_none().then_some(()));
    line.simulate_cut(false);
    assert_eq!(state(), PhoneSound::On);
    packet();

    ui.ask(UiRequest::ClosePhone { id });
    let shown = showing.join().unwrap();
    assert_eq!(shown.ended, Some(DisconnectReason::Remote));
    assert!(shown.audio_packets > 40, "{shown:?}");
}

/// Un emparejamiento que no llega al disco se pierde al reiniciar.
#[test]
fn lo_emparejado_y_los_ajustes_sobreviven_al_reinicio() {
    let mut bench = Bench::start();
    let ui = bench.place.ui();
    let other = PeerRecord { id: DeviceId::from_public_key(&[8; 32]), name: "Otro".into(), ..phone() };
    bench.tell(Event::PeerUpdated { peer: other, newly_paired: true });
    ui.ask(UiRequest::SetSettings(Settings { max_fps: 90, ..Settings::default() }));
    // Por la misma ventana: cuando conteste, lo anterior ya está atendido.
    ui.ask(UiRequest::Diagnostics);
    ui.find(|event| matches!(event, UiEvent::Diagnostics(_)).then_some(()));
    bench.stop();
    let saved = Store::open(&bench.place.folder, false).unwrap().load().unwrap();
    assert_eq!((saved.peers.len(), saved.settings.max_fps), (2, 90));
}

/// De un agente que se cierra solo una y otra vez se deduce que la versión nueva no vale para este PC. Que lo
/// cierre el servicio no dice nada.
#[test]
fn se_distingue_al_agente_que_se_cierra_solo() {
    let place = Place::new();
    std::fs::create_dir_all(&place.folder).unwrap();
    let (inbox, received) = unbounded();
    let supervisor = Supervisor::start(place.options().agent, inbox).unwrap();
    let next = || received.recv_timeout(LONG).expect("el agente no dio más señales");
    let ready = || loop {
        if let Input::Agent(FromAgent::Ready { pid, .. }) = next() {
            return pid;
        }
    };
    let fell = || loop {
        if let Input::AgentGone { by_itself } = next() {
            return by_itself;
        }
    };
    kill(ready());
    assert!(fell());
    ready();
    supervisor.restart();
    assert!(!fell(), "lo pidió el servicio");
    ready();
    drop(supervisor);
    assert!(!fell(), "y al terminar también");
}

/// Las filas de «Probar el video», la próxima vez que se cuenten.
fn trial_rows(ui: &Ui) -> Vec<(String, String)> {
    let told = ui.find_within(Duration::from_secs(70), |event| match event {
        UiEvent::Diagnostics(told) => Some(told.lines),
        _ => None,
    });
    told.into_iter().skip_while(|(name, _)| name != "Prueba de video").collect()
}

/// Lo hace otro proceso: un controlador que se cae no puede llevarse por delante la sesión de nadie.
#[test]
fn una_prueba_de_video_que_se_corta_no_molesta_a_quien_mira() {
    let bench = Bench::start();
    bench.connect();
    bench.frame(true);
    let (ui, agent) = (bench.place.ui(), agents());
    ui.ask(UiRequest::TestVideo);
    assert_eq!(trial_rows(&ui)[0].1, "en marcha");
    // Entera tarda medio minuto: se corta como lo haría un controlador al caerse.
    let launched = Instant::now();
    while launched.elapsed() < Duration::from_secs(2) {
        if let Some(trial) = agents().into_iter().find(|pid| !agent.contains(pid)) {
            kill(trial);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let result = &trial_rows(&ui)[0].1;
    println!("{result}");
    assert_ne!(result, "en marcha", "hay que decir hasta dónde llegó");
    (0..30).for_each(|_| _ = bench.frame(false));
    assert_eq!(agents(), agent, "nadie reinició al agente, y de la prueba no queda nada");
    let left = std::fs::read_dir(&bench.place.folder).unwrap();
    let left: Vec<_> = left.map(|file| file.unwrap().file_name()).collect();
    assert!(left.iter().all(|name| !name.to_string_lossy().starts_with("prueba")), "{left:?}");
}

/// Entera y de verdad, como al pulsar el botón. No guarda nada de lo que hay en la pantalla.
#[test]
#[ignore = "prueba todos los codificadores de este PC, y tarda medio minuto"]
fn la_prueba_de_video_entera_dice_lo_que_puede_este_pc() {
    let bench = Bench::start();
    let ui = bench.place.ui();
    let asked = Instant::now();
    ui.ask(UiRequest::TestVideo);
    assert_eq!(trial_rows(&ui)[0].1, "en marcha");
    let rows = trial_rows(&ui);
    println!("en {:?}: {rows:#?}", asked.elapsed());
    assert!(rows[0].1.contains("cuadros por segundo"), "{}", rows[0].1);
}

/// Un agente mudo se releva a los seis segundos, y al celular se le dice a los ocho que no hay imagen: el
/// nuevo tiene que llegar antes. Si no llegara, aquí se vería el aviso.
/// `cargo test -p mirror-host --test service mide_cuanto -- --ignored --nocapture`
#[test]
#[ignore = "solo mide, y tarda medio minuto"]
fn mide_cuanto_tarda_en_volver_la_imagen_de_un_agente_mudo() {
    for via in ["nvenc", "tarjeta", "windows"] {
        let bench = Bench::with(&["--codificador", via]);
        bench.connect();
        bench.frame(true);
        (0..30).for_each(|_| _ = bench.frame(false));
        let [agent] = agents()[..] else { panic!("debe haber un solo agente: {:?}", agents()) };
        freeze(agent);
        let frozen = Instant::now();
        while bench.commands.try_recv().is_ok() {}
        bench.frame(true);
        println!("{via}: imagen de nuevo a los {:?} de quedarse mudo", frozen.elapsed());
    }
}

/// Para medir, no para comprobar:
/// `cargo test -p mirror-host --test service -- --ignored --nocapture`
#[test]
#[ignore = "solo mide"]
fn mide_el_paso_entre_procesos() {
    use mirror_core::clock::mono_us;
    use mirror_host::ipc::{random_name, Access, Listener, Sender};
    use mirror_host::service::launch::Child;
    use std::sync::Arc;

    let place = Place::new();
    let launch = place.options().agent;
    let name = random_name().unwrap();
    let listener = Listener::bind(&name, Access::Private).unwrap();
    let args: Vec<String> = launch.args.into_iter().chain(["--tuberia".into(), name]).collect();
    let child = Child::launch(&launch.exe, &args, None).unwrap();
    let pipe = Arc::new(listener.accept_only(&[child.handle()], Some(LONG)).unwrap().unwrap());
    let agent = Sender::<ToAgent>::spawn(pipe.clone(), "medida").unwrap();
    std::thread::sleep(Duration::from_secs(2));

    let show = |what: &str, mut times: Vec<u64>| {
        times.sort_unstable();
        let at = |p: usize| times[(times.len() - 1) * p / 100];
        println!(
            "{what}: p50 {} us, p95 {} us, p99 {} us ({} muestras)",
            at(50),
            at(95),
            at(99),
            times.len()
        );
    };
    let mut buffer = Vec::new();
    let mut trips = Vec::new();
    while trips.len() < 3000 {
        agent.send(&ToAgent::Ping(mono_us()));
        while !matches!(pipe.read(&mut buffer).unwrap(), FromAgent::Pong(sent) if {
            trips.push(mono_us() - sent);
            true
        }) {}
        std::thread::sleep(Duration::from_millis(1));
    }
    show("ida y vuelta de un mensaje corto", trips);

    agent.send(&ToAgent::Start(EncodeParams {
        codec: Codec::Hevc,
        max_width: 1920,
        max_height: 1080,
        fps: 60,
        bitrate_bps: 30_000_000,
        monitor: 0,
        audio: false,
        quality: Quality::Auto,
    }));
    let (mut pipes, mut totals, mut bytes) = (Vec::new(), Vec::new(), 0);
    while pipes.len() < 600 {
        if let FromAgent::Video(packet) = pipe.read(&mut buffer).unwrap() {
            let now = mono_us();
            pipes.push(now - packet.encoded_us);
            totals.push(now - packet.capture_us);
            bytes += packet.data.len();
        }
    }
    println!("cuadros de {} KB de media", bytes / pipes.len() / 1024);
    show("de codificado a recibido por el servicio", pipes);
    show("de presentado a recibido por el servicio", totals);
}
