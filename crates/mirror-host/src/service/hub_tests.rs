use super::super::arrivals::Place;
use super::super::consent::{Answer, Newcomer};
use super::super::files::News;
use super::super::store::tests::peer as record;
use super::super::updates::{self, tests as published, Job, Terms};
use super::*;
use mirror_core::files::FileEvent;
use mirror_core::{FrameArrival, PairingError, PathInfo};
use mirror_proto::cloud::{MemberPresence, Why};
use mirror_proto::language::both;
use mirror_setup::prepare::Errand;
use mirror_setup::state::{Change as VersionChange, State as Remembered};

/// Dos celulares emparejados, una interfaz suscrita y un agente listo.
struct Bench {
    hub: Hub,
    now: Instant,
    out: Vec<Output>,
}

const UI: UiId = 1;

fn id(n: u8) -> DeviceId {
    record(n).id
}

fn a() -> DeviceId {
    id(1)
}

fn b() -> DeviceId {
    id(2)
}

fn path(kind: PathKind) -> PathInfo {
    PathInfo { kind, remote: "192.168.1.20:47821".parse().unwrap(), local_ip: None }
}

fn view() -> ViewRequest {
    ViewRequest { max_fps: 120, ..ViewRequest::new(StreamKind::PcScreen) }
}

fn saved() -> Saved {
    let mut saved: Saved = serde_json::from_value(serde_json::json!({ "seed": vec![7u8; 32] })).unwrap();
    saved.peers = vec![record(1), record(2)];
    saved
}

fn frame(frame_id: u32, keyframe: bool) -> VideoPacket {
    VideoPacket {
        frame_id,
        codec: Codec::H264,
        keyframe,
        recovery: false,
        capture_us: 77,
        encoded_us: 77,
        data: vec![1],
    }
}

fn failure(text: &str) -> FromAgent {
    no_picture(NoPicture::Broken, text)
}

fn no_picture(why: NoPicture, text: &str) -> FromAgent {
    FromAgent::NoPicture { why, text: both(text.to_owned(), format!("{text} (en)")) }
}

/// Lo que puede una NVIDIA, y por dónde va.
fn able(via: Via, codec: Codec) -> VideoAbility {
    VideoAbility {
        codecs: vec![Codec::Hevc, Codec::H264],
        max_fps: 240,
        max_side: 8192,
        gpu: "NVIDIA GeForce RTX".into(),
        driver: "32.0.15.9000".into(),
        using: Some(VideoStep { via, codec, rate: RateMode::Driver }),
    }
}

/// Lo que puede un PC con otra tarjeta.
fn modest() -> VideoAbility {
    VideoAbility { codecs: vec![Codec::H264], max_fps: 60, max_side: 1920, ..able(Via::Vendor, Codec::H264) }
}

fn press() -> Vec<InputEvent> {
    vec![InputEvent::Key { code: KeyCode::CTRL, down: true }]
}

impl Bench {
    fn new() -> Self {
        let mut bench = Self::bare(saved());
        bench.ready();
        bench.ui(UiRequest::Subscribe);
        // Para que lo primero que se cuenta no se cruce con lo que mire cada prueba.
        bench.pass(STATE_EVERY);
        bench.out.clear();
        bench
    }

    fn bare(saved: Saved) -> Self {
        Self::with_updates(saved, None)
    }

    fn with_updates(saved: Saved, updates: Option<Updates>) -> Self {
        let setup = Setup {
            id: id(9),
            name: "PC".into(),
            version: "0.4.0".into(),
            can_suspend: false,
            official: Some("https://encuentro.ejemplo.app".into()),
            page: None,
            windows: "10.0.26200.7462 (Professional)".into(),
            port: 47820,
            development: None,
            sees_secure: false,
        };
        let now = Instant::now();
        Self { hub: Hub::new(setup, saved, now).with_updates(updates), now, out: Vec::new() }
    }

    /// Como el servicio instalado, que sabe cambiar de versión, cuando ya recogió lo que quedara del último cambio.
    fn installed(state: Remembered) -> Self {
        let terms = Terms {
            version: "0.4.0".into(),
            build: 26_200,
            keys: published::keys(),
            base: Some("https://descargas.ejemplo.app".into()),
            forced: None,
        };
        let updates = Updates::new(terms, state.clone(), Instant::now(), unix_ms());
        let mut bench = Self::with_updates(saved(), Some(updates));
        bench.core(Event::Listening { port: 47_820 });
        bench.ready();
        bench.ui(UiRequest::Subscribe);
        bench.pass(Duration::from_secs(2));
        assert!(bench.jobs().iter().any(|job| matches!(job, Job::Finish { proven: false })));
        bench.updates(updates::News::Finished(Ok(Box::new(state))));
        bench.pass(STATE_EVERY);
        bench.out.clear();
        bench
    }

    /// Se le ofrece la 0.5.0.
    fn offered() -> Self {
        let mut bench = Self::installed(Remembered::default());
        bench.ui(UiRequest::Update(UpdateOrder::Check));
        let notice = published::notice(7, unix_ms(), vec![published::release("0.5.0", b"paquete")]);
        bench.updates(updates::News::Asked(Ok(published::sign(&notice, 1))));
        assert_eq!(bench.update_step(), UpdateStep::Available);
        bench.out.clear();
        bench
    }

    fn updates(&mut self, news: updates::News) {
        self.give(Input::Update(news));
    }

    fn update_step(&self) -> UpdateStep {
        self.hub.updates.as_ref().unwrap().shown().step
    }

    /// La persona pulsa una vez, y la descarga termina bien.
    fn install(&mut self) {
        self.ui(UiRequest::Update(UpdateOrder::Install));
        assert!(self.jobs().iter().any(|job| matches!(job, Job::Bring { .. })));
        let errand = Errand { exe: "x".into(), arguments: Vec::new() };
        self.updates(updates::News::Brought(Ok(errand)));
    }

    /// Lo que se le encargó al actualizador. Olvida lo demás.
    fn jobs(&mut self) -> Vec<Job> {
        self.pick(|output| match output {
            Output::Update(job) => Some(job),
            _ => None,
        })
    }

    /// Si se mandó poner la versión nueva, y con qué anotado.
    fn changes(&mut self) -> Option<VersionChange> {
        self.jobs().into_iter().find_map(|job| match job {
            Job::Change(state, _) => state.change,
            _ => None,
        })
    }

    fn goes_back(&mut self) -> bool {
        self.jobs().iter().any(|job| matches!(job, Job::GoBack(_)))
    }

    fn ready(&mut self) {
        self.ready_in(1);
    }

    /// Otro agente está listo, en esa sesión de Windows.
    fn ready_in(&mut self, session: u32) {
        let monitors = vec![MonitorInfo {
            index: 0,
            name: "Pantalla".into(),
            width: 1920,
            height: 1080,
            refresh_hz: 165,
            primary: true,
        }];
        self.agent(FromAgent::Ready { pid: 1, session, monitors });
        self.agent(FromAgent::Ability(able(Via::Nvenc, Codec::Hevc)));
    }

    /// El agente se cierra solo.
    fn falls(&mut self) {
        self.give(Input::AgentGone { by_itself: true });
    }

    /// El agente sigue vivo, pero no manda ni un cuadro. Quien lo vigila lanza otro cuando se le pide.
    /// Devuelve cuántas veces se le pidió.
    fn blind(&mut self, seconds: u32) -> usize {
        let asked =
            |bench: &Self| bench.out.iter().filter(|output| matches!(output, Output::RestartAgent)).count();
        let before = asked(self);
        for n in 0..seconds * 10 {
            let known = asked(self);
            self.pass(Duration::from_millis(100));
            self.agent(FromAgent::Pong(n.into()));
            if asked(self) > known {
                self.give(Input::AgentGone { by_itself: false });
                self.ready();
            }
        }
        asked(self) - before
    }

    fn give(&mut self, input: Input) {
        self.hub.handle(input, self.now);
        self.out.extend(self.hub.take_outputs());
    }

    fn core(&mut self, event: Event) {
        self.give(Input::Core(event));
    }

    fn agent(&mut self, message: FromAgent) {
        self.give(Input::Agent(message));
    }

    fn ui(&mut self, request: UiRequest) {
        self.give(Input::Ui(UI, request));
    }

    fn says(&mut self, peer: DeviceId, msg: CtlMsg) {
        self.core(Event::Ctl { peer, msg });
    }

    fn call(&mut self, peer: DeviceId, view: Option<ViewRequest>) {
        let want = SessionWant { view_pc: view.is_some(), view_phone: false };
        self.core(Event::Connecting { peer, want, view, asked: true });
    }

    fn connect(&mut self, peer: DeviceId, view: Option<ViewRequest>) {
        self.call(peer, view);
        self.core(Event::Connected { peer, path: path(PathKind::Local) });
    }

    /// La app vuelve por su cuenta tras un corte.
    fn return_alone(&mut self, peer: DeviceId) {
        let want = SessionWant { view_pc: true, view_phone: false };
        self.core(Event::Connecting { peer, want, view: Some(view()), asked: false });
        self.core(Event::Connected { peer, path: path(PathKind::Local) });
    }

    /// Un celular que mira el PC, y nada pendiente de comprobar.
    fn viewing(peer: DeviceId) -> Self {
        let mut bench = Self::new();
        bench.connect(peer, Some(view()));
        bench.out.clear();
        bench
    }

    /// Avanza el tiempo atendiendo los plazos, como el hilo de verdad.
    fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        for _ in 0..100_000 {
            let Some(due) = self.hub.deadline().filter(|due| *due <= end) else {
                self.now = end;
                return;
            };
            self.now = self.now.max(due);
            self.hub.review(self.now);
            self.out.extend(self.hub.take_outputs());
            assert_ne!(self.hub.deadline(), Some(due), "un plazo sin atender haría girar el hilo");
        }
        panic!("no para de despertar");
    }

    fn take(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    fn agent_orders(&mut self) -> Vec<ToAgent> {
        self.pick(|output| match output {
            Output::Agent(message) if !matches!(message, ToAgent::Ping(_)) => Some(message),
            _ => None,
        })
    }

    fn told_ui(&mut self) -> Vec<UiEvent> {
        self.pick(|output| match output {
            Output::Ui(UI, event) => Some(event),
            _ => None,
        })
    }

    fn told(&mut self, id: DeviceId) -> Vec<CtlMsg> {
        self.pick(|output| match output {
            Output::Core(Command::Ctl { peer, msg }) if peer == id => Some(msg),
            _ => None,
        })
    }

    fn commands(&mut self) -> Vec<Command> {
        self.pick(|output| match output {
            Output::Core(command) => Some(command),
            _ => None,
        })
    }

    /// Saca de lo pendiente lo que interesa y olvida el resto de ese tipo.
    fn pick<T>(&mut self, mut pick: impl FnMut(Output) -> Option<T>) -> Vec<T> {
        self.take().into_iter().filter_map(&mut pick).collect()
    }

    fn state(&mut self) -> UiState {
        self.pass(STATE_EVERY);
        self.hub.state()
    }
}

fn starts(messages: &[ToAgent]) -> usize {
    messages.iter().filter(|message| matches!(message, ToAgent::Start(_))).count()
}

// ---------------------------------------------------------------- Ver el PC

#[test]
fn la_captura_empieza_antes_de_terminar_de_conectar() {
    let mut bench = Bench::new();
    bench.call(a(), Some(view()));
    let early = bench.agent_orders();
    assert!(matches!(early[..], [ToAgent::Start(params)] if params.fps == 120 && params.audio));
    bench.agent(FromAgent::Video(frame(1, true)));
    assert!(bench.commands().is_empty(), "todavía no hay a quién enviarle nada");
    bench.core(Event::Input { peer: a(), events: press() });
    assert!(bench.agent_orders().is_empty(), "ni nadie que maneje");

    bench.core(Event::Connected { peer: a(), path: path(PathKind::Local) });
    let out = bench.take();
    let started = out.iter().any(|output| matches!(output, Output::Agent(ToAgent::Start(_))));
    assert!(started, "al conectar se repite todo, con un cuadro clave");
    assert!(out
        .iter()
        .any(|o| matches!(o, Output::Core(Command::BitrateLimits { peer, .. }) if *peer == a())));
    bench.agent(FromAgent::Video(frame(2, true)));
    let sent = bench.commands();
    assert!(
        matches!(&sent[..], [Command::Video { peer, packet, .. }] if *peer == a() && packet.frame_id == 2)
    );
}

/// Empezar con lo que no va a ser obliga a empezar dos veces.
#[test]
fn quien_viene_de_fuera_se_prepara_para_fuera() {
    let mut bench = Bench::new();
    bench.call(a(), Some(view()));
    bench.core(Event::Connected { peer: a(), path: path(PathKind::Direct) });
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    bench.out.clear();
    bench.call(a(), Some(view()));
    assert!(matches!(bench.agent_orders()[..], [ToAgent::Start(params)] if params.fps == 60));
}

#[test]
fn si_nunca_conecta_se_deja_de_capturar() {
    let mut bench = Bench::new();
    bench.call(a(), Some(view()));
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Unreachable });
    assert_eq!(bench.agent_orders().last(), Some(&ToAgent::Stop));

    // Aunque el núcleo no avise.
    bench.call(a(), Some(view()));
    bench.agent_orders();
    bench.pass(EARLY_PATIENCE);
    assert_eq!(bench.agent_orders().last(), Some(&ToAgent::Stop));
}

#[test]
fn quien_no_pide_ver_el_pc_no_enciende_la_captura() {
    let mut bench = Bench::new();
    bench.connect(a(), None);
    assert_eq!(bench.agent_orders(), []);
    bench.says(a(), CtlMsg::StartView(view()));
    assert_eq!(starts(&bench.agent_orders()), 1);
    bench.says(a(), CtlMsg::StopView { stream: StreamKind::PcScreen });
    let out = bench.take();
    assert!(out.iter().any(|output| matches!(output, Output::Agent(ToAgent::Stop))));
    let ended = CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::Requested };
    assert!(out
        .iter()
        .any(|output| matches!(output, Output::Core(Command::Ctl { msg, .. }) if *msg == ended)));
}

#[test]
fn corte_suelta_la_entrada() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Input { peer: a(), events: press() });
    assert_eq!(bench.agent_orders(), [ToAgent::Input(press())]);

    bench.core(Event::Interrupted { peer: a() });
    assert_eq!(bench.agent_orders(), [ToAgent::ReleaseInput, ToAgent::Stop]);
    let state = bench.state();
    let device = state.devices.iter().find(|device| device.id == a()).unwrap();
    assert!(device.viewing_pc && device.path.is_none(), "así sabe la interfaz que se cortó");
    bench.out.clear();
    bench.core(Event::Input { peer: a(), events: press() });
    bench.agent(FromAgent::Video(frame(5, false)));
    assert!(bench.take().is_empty(), "durante el corte no entra ni sale nada");

    // Vuelve: la imagen sigue sola.
    bench.connect(a(), Some(view()));
    assert_eq!(starts(&bench.agent_orders()), 1);
    bench.core(Event::Input { peer: a(), events: press() });
    assert_eq!(bench.agent_orders(), [ToAgent::Input(press())]);

    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Lost });
    assert_eq!(bench.agent_orders(), [ToAgent::ReleaseInput, ToAgent::Stop]);
}

#[test]
fn si_la_misma_conexion_revive_tambien_vuelve_la_imagen() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Interrupted { peer: a() });
    bench.out.clear();
    bench.core(Event::PathChanged { peer: a(), path: path(PathKind::Direct) });
    let messages = bench.agent_orders();
    assert_eq!(starts(&messages), 2, "vuelve, y fuera de casa baja a 60: {messages:?}");
    assert!(matches!(messages.last(), Some(ToAgent::Start(params)) if params.fps == 60));
}

// ---------------------------------------------------------------- Un solo espectador

#[test]
fn el_ultimo_que_entra_se_queda_con_la_imagen() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Input { peer: a(), events: press() });
    bench.out.clear();

    bench.call(b(), Some(view()));
    assert!(bench.agent_orders().is_empty(), "hasta que conecte, el primero sigue viendo");
    bench.core(Event::Input { peer: a(), events: press() });
    assert_eq!(bench.agent_orders().len(), 1);

    bench.core(Event::Connected { peer: b(), path: path(PathKind::Local) });
    let out = bench.take();
    let ended = CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::StoppedLocally };
    let told = |output: &Output| matches!(output, Output::Core(Command::Ctl { peer, msg }) if *peer == a() && *msg == ended);
    assert!(out.iter().any(told), "al primero hay que explicárselo");
    let agent: Vec<_> =
        out.iter().filter_map(|o| if let Output::Agent(m) = o { Some(m) } else { None }).collect();
    assert!(matches!(agent[..], [ToAgent::ReleaseInput, ToAgent::Start(_)]), "{agent:?}");

    // Desde ahora solo cuenta el segundo.
    bench.agent(FromAgent::Video(frame(3, true)));
    assert!(matches!(&bench.commands()[..], [Command::Video { peer, .. }] if *peer == b()));
    bench.core(Event::Input { peer: a(), events: press() });
    bench.core(Event::KeyframeNeeded { peer: a(), stream: StreamKind::PcScreen });
    bench.core(Event::BitrateTarget { peer: a(), bps: 400_000 });
    bench.core(Event::Pointer { peer: a(), pointer: PointerState { seq: 1, pos: Point::default() } });
    assert!(bench.take().is_empty(), "quien no mira, no maneja");
    let state = bench.state();
    let viewing: Vec<_> = state.devices.iter().filter(|d| d.viewing_pc).map(|d| d.id).collect();
    assert_eq!(viewing, [b()]);
}

/// Si no, dos celulares se quitarían la imagen el uno al otro con cada corte de red.
#[test]
fn reconectar_solo_no_le_quita_la_imagen_a_otro() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Interrupted { peer: a() });
    bench.connect(b(), Some(view()));
    bench.out.clear();

    bench.return_alone(a());
    let ended = CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::StoppedLocally };
    assert_eq!(bench.told(a()), [ended]);
    assert!(bench.hub.shows(b()));

    bench.says(a(), CtlMsg::StartView(view()));
    assert!(bench.hub.shows(a()), "si la pide, sí");
}

#[test]
fn el_ultimo_es_quien_termina_de_conectar_mas_tarde() {
    let mut bench = Bench::new();
    bench.call(a(), Some(view()));
    bench.connect(b(), Some(view()));
    assert!(bench.told(a()).is_empty(), "todavía no había visto nada");
    bench.core(Event::Connected { peer: a(), path: path(PathKind::Local) });
    assert!(bench.hub.shows(a()));
}

/// Otro le quitó la imagen, su app murió sin despedirse y el usuario la abre otra vez. El PC
/// aún no ha notado el silencio, pero eso no es una reconexión.
#[test]
fn una_app_reabierta_recupera_la_imagen_aunque_la_anterior_parezca_viva() {
    for silent in [false, true] {
        let mut bench = Bench::viewing(a());
        bench.connect(b(), Some(view()));
        if silent {
            bench.core(Event::Interrupted { peer: a() });
        }
        bench.out.clear();
        bench.connect(a(), Some(view()));
        assert!(bench.hub.shows(a()));
        assert!(bench.told(a()).iter().all(|msg| !matches!(msg, CtlMsg::StreamEnded { .. })));
    }
}

#[test]
fn quien_vuelve_a_entrar_de_cero_recupera_la_imagen() {
    let mut bench = Bench::viewing(a());
    bench.connect(b(), Some(view()));
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    bench.connect(a(), Some(view()));
    assert!(bench.hub.shows(a()));
}

// ---------------------------------------------------------------- Permisos

#[test]
fn sin_permiso_para_manejar_solo_se_mira() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Input { peer: a(), events: press() });
    bench.agent(FromAgent::Cursor(CursorPos {
        seq: 9,
        pos: Point { x: 5, y: 6 },
        visible: true,
        shape: 2,
        echo: 0,
    }));
    bench.out.clear();

    bench.ui(UiRequest::SetSettings(Settings { allow_control: false, ..Settings::default() }));
    assert_eq!(bench.agent_orders(), [ToAgent::ReleaseInput], "suelta lo que tuviera pulsado");
    bench.core(Event::Input { peer: a(), events: press() });
    bench.says(a(), CtlMsg::TypeText { text: "x".into() });
    bench.says(a(), CtlMsg::SecureAttention);
    assert!(bench.take().is_empty());

    // El cursor que dibuja el celular tiene que volver a donde está el de verdad.
    bench
        .core(Event::Pointer { peer: a(), pointer: PointerState { seq: 31, pos: Point { x: 900, y: 900 } } });
    let commands = bench.commands();
    let Command::Cursor { cursor, .. } = &commands[0] else { panic!("{commands:?}") };
    assert_eq!((cursor.pos, cursor.echo), (Point { x: 5, y: 6 }, 31));
}

#[test]
fn un_dedo_mueve_el_raton_sin_estropear_el_eco() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Pointer { peer: a(), pointer: PointerState { seq: 40, pos: Point::default() } });
    let (one, two) = (Point { x: 1, y: 1 }, Point { x: 2, y: 2 });
    let touches = vec![TouchPoint { id: 3, pos: one }, TouchPoint { id: 4, pos: two }];
    bench.core(Event::TouchMove { peer: a(), touches });
    bench.core(Event::TouchMove { peer: a(), touches: Vec::new() });
    let expected = [
        ToAgent::Pointer(PointerState { seq: 40, pos: Point::default() }),
        ToAgent::Pointer(PointerState { seq: 40, pos: one }),
    ];
    assert_eq!(bench.agent_orders(), expected);
}

#[test]
fn ctrl_alt_supr_y_texto_largo_llegan() {
    let mut bench = Bench::viewing(a());
    bench.says(a(), CtlMsg::SecureAttention);
    bench.says(a(), CtlMsg::TypeText { text: "hola".into() });
    let out = bench.take();
    assert!(matches!(&out[..], [Output::SecureAttention, Output::Agent(ToAgent::TypeText(_))]));
}

#[test]
fn bloquear_al_terminar_no_es_bloquear_al_pausar() {
    let mut bench = Bench::viewing(a());
    bench.ui(UiRequest::SetSettings(Settings { lock_after_session: true, ..Settings::default() }));
    bench.says(a(), CtlMsg::StopView { stream: StreamKind::PcScreen });
    assert!(!bench.agent_orders().contains(&ToAgent::Lock), "solo se fue a otra aplicación un momento");
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    assert_eq!(bench.agent_orders(), [ToAgent::Lock]);

    bench.connect(a(), None);
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    assert_eq!(bench.agent_orders(), [], "esta vez no miró nada");
}

/// Con algo en camino, salir de la sesión no cuelga: la conexión sigue hasta que llegue, y puede ser media hora.
#[test]
fn bloquear_al_terminar_no_espera_a_que_llegue_lo_que_se_envia() {
    let stop = || CtlMsg::StopView { stream: StreamKind::PcScreen };
    let left = |bench: &mut Bench| {
        bench.ui(UiRequest::SetSettings(Settings { lock_after_session: true, ..Settings::default() }));
        bench.receiving(a(), FIRST);
        bench.says(a(), stop());
        bench.out.clear();
    };
    let locks = |bench: &mut Bench| bench.agent_orders().contains(&ToAgent::Lock);
    let moment = Duration::from_millis(1);

    let mut bench = Bench::viewing(a());
    left(&mut bench);
    bench.pass(LEFT_PATIENCE / 2);
    // Primero fue a otra aplicación, y ahora la app se da por cerrada: el plazo no empieza otra vez.
    bench.says(a(), stop());
    bench.pass(LEFT_PATIENCE / 2 - moment);
    assert!(!locks(&mut bench), "todavía puede volver");
    bench.pass(moment);
    assert!(locks(&mut bench));
    // Para entonces puede haber alguien trabajando en este PC.
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST, ok: true });
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    bench.pass(LEFT_PATIENCE);
    assert!(!locks(&mut bench), "una sola vez");

    // Si vuelve a tiempo, no se fue.
    let mut bench = Bench::viewing(a());
    left(&mut bench);
    bench.pass(LEFT_PATIENCE / 2);
    bench.says(a(), CtlMsg::StartView(view()));
    bench.agent(FromAgent::Video(frame(1, true)));
    bench.pass(LEFT_PATIENCE);
    assert!(!locks(&mut bench));

    // Al irse de casa se corta el Wi-Fi, y la app vuelve por la red móvil sin pedir ya la pantalla ni despedirse de ella.
    let mut bench = Bench::viewing(a());
    bench.ui(UiRequest::SetSettings(Settings { lock_after_session: true, ..Settings::default() }));
    bench.receiving(a(), FIRST);
    bench.core(Event::Interrupted { peer: a() });
    bench.core(Event::Connecting { peer: a(), want: SessionWant::default(), view: None, asked: false });
    bench.core(Event::Connected { peer: a(), path: path(PathKind::Relay) });
    bench.out.clear();
    bench.pass(LEFT_PATIENCE - moment);
    assert!(!locks(&mut bench));
    bench.pass(moment);
    assert!(locks(&mut bench));

    // Quien lo está viendo desde este PC está sentado delante: solo se bloquea al colgar, como siempre.
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    bench.says(a(), CtlMsg::StreamInfo(phone_info()));
    left(&mut bench);
    bench.pass(LEFT_PATIENCE);
    assert!(!locks(&mut bench));
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    assert!(locks(&mut bench));
}

// ---------------------------------------------------------------- Agente

#[test]
fn si_el_agente_cae_la_sesion_sigue() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::Input { peer: a(), events: press() });
    bench.out.clear();
    bench.falls();
    bench.pass(Duration::from_secs(2));
    assert!(bench.told(a()).is_empty(), "al celular no hay nada que contarle");

    bench.ready();
    let messages = bench.agent_orders();
    assert!(matches!(messages[..], [ToAgent::ReleaseInput, ToAgent::Start(_)]), "{messages:?}");
}

/// Si el servicio se cayó en plena sesión, su agente murió con él sin soltar nada, y el
/// siguiente no puede saberlo.
#[test]
fn al_arrancar_se_suelta_lo_que_quedara_pulsado_y_no_se_captura() {
    let mut bench = Bench::bare(saved());
    bench.ready();
    assert_eq!(bench.agent_orders(), [ToAgent::ReleaseInput]);
    bench.falls();
    bench.ready();
    assert_eq!(bench.agent_orders(), [], "sin nadie mirando no pudo quedar nada");
}

#[test]
fn un_agente_colgado_se_reinicia() {
    let mut bench = Bench::viewing(a());
    let restarts = |out: Vec<Output>| out.iter().filter(|o| matches!(o, Output::RestartAgent)).count();
    // Contesta y manda imagen: todo bien.
    for n in 0..20 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
        bench.agent(FromAgent::Video(frame(n as u32, false)));
    }
    assert_eq!(restarts(bench.take()), 0);

    // Contesta, pero el video se quedó colgado en el controlador.
    for n in 0..8 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
    }
    assert_eq!(restarts(bench.take()), 1);

    // Tras volver, si ni siquiera contesta, se espera un poco más.
    bench.ready();
    bench.pass(Duration::from_secs(20));
    assert_eq!(restarts(bench.take()), 0);
    bench.pass(Duration::from_secs(20));
    assert_eq!(restarts(bench.take()), 1);
}

/// El PC de otra persona se duerme a los quince minutos, y el reloj de Windows cuenta también lo dormido: a
/// nadie le dio tiempo de contestar.
#[test]
fn al_despertar_el_pc_no_se_reinicia_un_agente_sano() {
    let restarts = |out: Vec<Output>| out.iter().filter(|o| matches!(o, Output::RestartAgent)).count();
    let mut bench = Bench::new();
    for _ in 0..6 {
        for n in 0..5 {
            bench.pass(Duration::from_secs(1));
            bench.agent(FromAgent::Pong(n));
        }
        // Dormido no se atiende ningún plazo.
        bench.now += Duration::from_secs(3600);
        bench.hub.review(bench.now);
        bench.out.extend(bench.hub.take_outputs());
        assert_eq!(restarts(bench.take()), 0);
    }
    // Uno colgado de verdad se reinicia a su hora: la espera no creció con cada sueño.
    bench.pass(PONG_PATIENCE);
    assert_eq!(restarts(bench.take()), 1);
}

#[test]
fn una_averia_que_no_se_pasa_reinicia_el_agente_con_calma() {
    let mut bench = Bench::viewing(a());
    let (mut restarts, mut told) = (0, 0);
    for n in 0..1200 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
        if n % 5 == 0 {
            bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
        }
        for output in bench.take() {
            match output {
                Output::RestartAgent => {
                    restarts += 1;
                    bench.give(Input::AgentGone { by_itself: false });
                    bench.ready();
                }
                Output::Core(Command::Ctl { msg: CtlMsg::NoPicture { why }, .. }) => {
                    assert_eq!(why, NoPicture::NoScreen);
                    told += 1;
                }
                Output::Ui(_, UiEvent::Error { text }) => panic!("la ventana lo cuenta a su manera: {text}"),
                Output::Avoid(steps) => panic!("el codificador no tiene la culpa: {steps:?}"),
                _ => {}
            }
        }
    }
    assert!((3..=7).contains(&restarts), "{restarts} reinicios en 20 minutos con el monitor apagado");
    assert_eq!(told, 1, "se explica una vez, no cada cinco segundos");
    assert_eq!(bench.hub.state().no_picture, None, "quien lee la ventana tiene la pantalla encendida");
}

#[test]
fn sin_permiso_para_ver_la_pantalla_no_se_reinicia_nada() {
    let mut bench = Bench::viewing(a());
    bench.agent(FromAgent::Desktop(DesktopState { secure: true, locked: true, user_session: true }));
    assert!(matches!(bench.told(a())[..], [CtlMsg::Desktop(state)] if state.secure));
    for n in 0..60 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
    }
    assert!(!bench.take().iter().any(|output| matches!(output, Output::RestartAgent)));
}

#[test]
fn las_perdidas_y_la_tasa_llegan_al_codificador() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::FramesLost { peer: a(), stream: StreamKind::PcScreen, first: 5, last: 7 });
    bench.core(Event::KeyframeNeeded { peer: a(), stream: StreamKind::PcScreen });
    bench.core(Event::BitrateTarget { peer: a(), bps: 25_000_000 });
    let expected =
        [ToAgent::Invalidate { first: 5, last: 7 }, ToAgent::Keyframe, ToAgent::Bitrate { bps: 25_000_000 }];
    assert_eq!(bench.agent_orders(), expected);
    // Una red que se hunde acaba bajando el tamaño, sin que llegue ningún aviso más.
    bench.core(Event::BitrateTarget { peer: a(), bps: 1_000_000 });
    bench.agent(FromAgent::Video(frame(8, false)));
    bench.pass(Duration::from_secs(3));
    assert!(bench
        .agent_orders()
        .iter()
        .any(|m| matches!(m, ToAgent::Start(params) if params.max_width < 1920)));
}

// ---------------------------------------------------------------- Sin imagen

/// Lo que recibe el celular: por qué, y que se acabó.
fn dark(why: NoPicture) -> [CtlMsg; 2] {
    let ended = CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason: StreamEndReason::Failed };
    [CtlMsg::NoPicture { why }, ended]
}

#[test]
fn lo_que_no_se_va_a_pasar_se_dice_en_el_acto_y_no_reinicia_nada() {
    for why in [NoPicture::NoEncoder, NoPicture::MissingComponent, NoPicture::OtherGpu] {
        let mut bench = Bench::viewing(a());
        bench.agent(no_picture(why, "0x887A0004"));
        assert_eq!(bench.told(a()), dark(why));
        let state = bench.state();
        assert_eq!(state.no_picture, Some(why));
        let host = bench.hub.host_state();
        assert!(host.codecs.is_empty() && host.remote_ready, "así lo sabe el celular antes de entrar");

        // Lo repite, y después se calla: ni otro aviso ni otro agente.
        for n in 0..600 {
            bench.pass(Duration::from_secs(1));
            bench.agent(FromAgent::Pong(n));
            if n < 60 && n % 5 == 0 {
                bench.agent(no_picture(why, "0x887A0004"));
            }
        }
        let out = bench.take();
        assert!(!out.iter().any(|output| matches!(output, Output::RestartAgent | Output::Avoid(_))));
        assert!(!out.iter().any(|output| matches!(output, Output::Core(Command::Ctl { .. }))));

        // Pero si no contesta, está colgado como cualquier otro.
        bench.pass(PONG_PATIENCE);
        assert!(bench.take().iter().any(|output| matches!(output, Output::RestartAgent)));
    }
}

/// Quedarse sin codificadores ya es un motivo, aunque el agente no diga otro.
#[test]
fn sin_nada_con_que_codificar_no_hay_imagen() {
    let mut bench = Bench::viewing(a());
    let nothing = VideoAbility { codecs: Vec::new(), max_fps: 0, max_side: 0, using: None, ..modest() };
    bench.agent(FromAgent::Ability(nothing));
    let out = bench.take();
    assert!(!out.iter().any(|output| matches!(output, Output::Agent(_))), "no se le pide una imagen de 0x0");
    bench.out = out;
    assert_eq!(bench.told(a()), dark(NoPicture::NoEncoder));
    assert!(bench.hub.host_state().codecs.is_empty());
    bench.agent(FromAgent::Video(frame(1, true)));
    bench.agent(FromAgent::Video(frame(2, false)));
    assert_eq!(bench.told(a()), [], "si llega, es que sí se puede");
    assert!(!bench.hub.host_state().codecs.is_empty());
}

/// Sin nadie mirando, el agente vuelve a probar cada minuto: quizá ya instalaron el controlador. Quien entre
/// después no puede encontrarse con lo de antes.
#[test]
fn lo_que_se_arregla_solo_deja_de_decirse() {
    let mut bench = Bench::new();
    let nothing = VideoAbility { codecs: Vec::new(), ..able(Via::Vendor, Codec::H264) };
    bench.agent(no_picture(NoPicture::NoEncoder, "ninguno abre"));
    bench.agent(FromAgent::Ability(VideoAbility { using: None, ..nothing.clone() }));
    // Lo cuenta antes de probarlo, y mientras no sepa si funciona sigue diciendo que no puede.
    bench.agent(FromAgent::Ability(nothing));
    assert_eq!(bench.state().no_picture, Some(NoPicture::NoEncoder));
    assert!(bench.hub.host_state().codecs.is_empty());

    bench.agent(FromAgent::Ability(modest()));
    assert_eq!(bench.state().no_picture, None);
    assert_eq!(bench.hub.host_state().codecs, [Codec::H264]);
    bench.connect(a(), Some(view()));
    assert_eq!(bench.told(a()), []);
}

/// En un portátil de dos gráficas, la pantalla de una puede no dejarse capturar y la de la otra sí.
#[test]
fn lo_que_le_pasa_a_una_pantalla_no_se_dice_de_las_demas() {
    let mut bench = Bench::viewing(a());
    let screen = |monitor| CtlMsg::StartView(ViewRequest { monitor, ..view() });
    // Lo dice con lo que está probando en cada momento.
    let unable = |via| FromAgent::Ability(VideoAbility { codecs: Vec::new(), ..able(via, Codec::H264) });
    bench.agent(FromAgent::Video(frame(1, true)));
    bench.says(a(), screen(1));
    bench.agent(no_picture(NoPicture::OtherGpu, "0x887A0004"));
    bench.agent(unable(Via::Nvenc));
    assert_eq!(bench.told(a()), dark(NoPicture::OtherGpu));
    assert_eq!(bench.state().no_picture, None, "la de siempre se ve");
    assert!(!bench.hub.host_state().codecs.is_empty(), "y se puede entrar a ella");

    // Al volver a la primera no se le corta con lo de la otra.
    bench.says(a(), screen(0));
    bench.agent(unable(Via::Vendor));
    bench.out.clear();
    bench.blind(5);
    assert_eq!(bench.told(a()), []);
    // Y si a esta le pasa lo mismo, el agente lo vuelve a decir.
    bench.agent(no_picture(NoPicture::OtherGpu, "0x887A0004"));
    assert_eq!(bench.told(a()), dark(NoPicture::OtherGpu));
    assert_eq!(bench.state().no_picture, Some(NoPicture::OtherGpu));
    assert!(bench.hub.host_state().codecs.is_empty());

    // Quien pide otra vez la que no se puede ver no tiene que esperar para saberlo.
    bench.says(a(), screen(0));
    assert_eq!(bench.told(a()), dark(NoPicture::OtherGpu));
}

/// Al arrancar el PC con el monitor apagado, el agente ya lo cuenta. Quien se conecta horas después no puede
/// pagar esa espera con un reinicio nada más entrar.
#[test]
fn una_averia_sin_nadie_mirando_no_cuenta_para_reiniciar() {
    let mut bench = Bench::new();
    bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    for n in 0..60 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
    }
    let restarts = |out: Vec<Output>| out.iter().filter(|o| matches!(o, Output::RestartAgent)).count();
    bench.connect(a(), Some(view()));
    bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    for n in 0..11 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
        bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    }
    assert_eq!(restarts(bench.take()), 0, "todavía puede encenderse");
    bench.pass(Duration::from_secs(2));
    assert_eq!(restarts(bench.take()), 1);
}

/// Desde fuera, lo normal es encontrar el PC bloqueado. El agente del servicio ve también esa pantalla, así que
/// callar ahí es la misma avería que en cualquier otra.
#[test]
fn con_el_pc_bloqueado_tambien_se_dice_por_que_no_llega_la_imagen() {
    let locked = || FromAgent::Desktop(DesktopState { secure: true, locked: true, user_session: true });
    let viewing = || {
        let mut bench = Bench::bare(saved());
        bench.hub.setup.sees_secure = true;
        bench.ready();
        bench.connect(a(), Some(view()));
        bench.agent(locked());
        bench.out.clear();
        bench
    };
    let mut bench = viewing();
    bench.agent(no_picture(NoPicture::NoEncoder, "ninguno abre"));
    assert_eq!(bench.told(a()), dark(NoPicture::NoEncoder), "en el acto");

    let mut bench = viewing();
    for _ in 0..2 {
        // Lo repite cada cinco segundos.
        bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
        assert_eq!(bench.told(a()), []);
        bench.blind(5);
    }
    assert_eq!(bench.told(a()), dark(NoPicture::NoScreen));

    // Y uno colgado en el controlador se releva como con el PC abierto.
    let mut bench = viewing();
    for n in 0..7 {
        bench.pass(Duration::from_secs(1));
        bench.agent(FromAgent::Pong(n));
    }
    assert!(bench.take().iter().any(|output| matches!(output, Output::RestartAgent)));
}

/// Un controlador colgado no cuenta nada, y a los seis segundos se reinicia el agente: eso no alarga la espera.
#[test]
fn a_los_ocho_segundos_sin_un_cuadro_se_dice_aunque_el_agente_calle() {
    let mut bench = Bench::viewing(a());
    let told = |out: &[Output]| {
        let ctl = |output: &Output| match output {
            Output::Core(Command::Ctl { peer, msg }) if *peer == a() => Some(msg.clone()),
            _ => None,
        };
        out.iter().filter_map(ctl).collect::<Vec<_>>()
    };
    assert_eq!(bench.blind(7), 1, "a los seis segundos se reinicia");
    assert_eq!(told(&bench.out), []);
    bench.blind(1);
    assert_eq!(told(&bench.out), dark(NoPicture::Broken));
    assert_eq!(bench.state().no_picture, Some(NoPicture::Broken));
    bench.blind(60);
    assert_eq!(told(&bench.take()).len(), 2, "una sola vez");

    // Vuelve la imagen: si se pierde otra vez, se puede decir otra vez.
    bench.agent(FromAgent::Video(frame(1, true)));
    assert_eq!(bench.state().no_picture, None);
    bench.blind(9);
    assert_eq!(told(&bench.take()), dark(NoPicture::Broken));
}

/// Dormido no llega nada, y al despertar la imagen tarda un momento.
#[test]
fn el_tiempo_dormido_no_cuenta_como_a_oscuras() {
    let mut bench = Bench::viewing(a());
    bench.agent(FromAgent::Video(frame(1, true)));
    bench.now += Duration::from_secs(3600);
    bench.hub.review(bench.now);
    bench.out.extend(bench.hub.take_outputs());
    bench.blind(5);
    assert_eq!(bench.told(a()), []);
}

/// Mientras el agente explique por qué, se da ese motivo.
#[test]
fn el_celular_sabe_que_el_monitor_esta_apagado() {
    let mut bench = Bench::viewing(a());
    bench.pass(Duration::from_secs(1));
    bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    assert_eq!(bench.told(a()), [], "puede tardar en encenderse");
    bench.blind(4);
    bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    bench.blind(4);
    assert_eq!(bench.told(a()), dark(NoPicture::NoScreen));
}

#[test]
fn el_plazo_solo_corre_para_quien_podria_estar_viendo() {
    // Durante un corte no llega nada, y no es por la imagen.
    let mut bench = Bench::viewing(a());
    bench.core(Event::Interrupted { peer: a() });
    bench.blind(20);
    bench.core(Event::PathChanged { peer: a(), path: path(PathKind::Local) });
    bench.blind(7);
    assert_eq!(bench.told(a()), []);
    bench.blind(1);
    assert_eq!(bench.told(a()), dark(NoPicture::Broken));

    // Con la pantalla de permisos de Windows a la vista, en la consola es normal que no llegue.
    let mut bench = Bench::viewing(a());
    let secure = |secure| FromAgent::Desktop(DesktopState { secure, ..DesktopState::default() });
    bench.agent(secure(true));
    bench.out.clear();
    bench.blind(30);
    bench.agent(secure(false));
    bench.out.clear();
    bench.blind(7);
    assert_eq!(bench.told(a()), []);
    bench.blind(1);
    assert_eq!(bench.told(a()), dark(NoPicture::Broken));
    // Eso lo dijo un agente que ya no está. Si el que lo releva calla, no es por eso, y tiene su tiempo.
    bench.agent(FromAgent::Video(frame(1, true)));
    bench.agent(secure(true));
    bench.blind(30);
    bench.out.clear();
    bench.falls();
    bench.ready();
    bench.blind(7);
    assert_eq!(bench.told(a()), []);
    bench.blind(1);
    assert_eq!(bench.told(a()), dark(NoPicture::Broken));
}

/// La captura se adelanta: el motivo puede llegar antes que el celular.
#[test]
fn quien_todavia_no_conecto_se_entera_al_conectar() {
    let mut bench = Bench::new();
    bench.call(a(), Some(view()));
    bench.agent(no_picture(NoPicture::NoEncoder, "ninguno abre"));
    assert_eq!(bench.told(a()), []);
    bench.core(Event::Connected { peer: a(), path: path(PathKind::Local) });
    assert_eq!(bench.told(a()), dark(NoPicture::NoEncoder));
    // Se intenta igual: quizá la persona ya lo arregló, y entonces la imagen llega sola.
    bench.agent(FromAgent::Video(frame(1, true)));
    assert!(matches!(&bench.commands()[..], [Command::Video { .. }]));
    assert!(!bench.hub.host_state().codecs.is_empty());
}

#[test]
fn cada_celular_se_entera_de_lo_suyo() {
    let mut bench = Bench::viewing(a());
    bench.blind(8);
    assert_eq!(bench.told(a()), dark(NoPicture::Broken));
    bench.connect(b(), Some(view()));
    bench.out.clear();
    bench.blind(7);
    assert_eq!(bench.told(b()), []);
    bench.blind(1);
    let out = bench.take();
    let to = |id| {
        let told = |o: &&Output| matches!(o, Output::Core(Command::Ctl { peer, msg: CtlMsg::NoPicture { .. } }) if *peer == id);
        out.iter().filter(told).count()
    };
    assert_eq!((to(a()), to(b())), (0, 1), "el primero ya no mira");
}

// ---------------------------------------------------------------- Un codificador que falla

/// Lo que se le dice a quien lanza los agentes, como lo leerán ellos.
fn avoided(bench: &mut Bench) -> Vec<String> {
    bench.pick(|output| match output {
        Output::Avoid(steps) => Some(names_of(&steps)),
        Output::Save(_) => panic!("un mal día del controlador no se guarda"),
        _ => None,
    })
}

#[test]
fn a_la_segunda_caida_el_siguiente_agente_no_prueba_ese_codificador() {
    let mut bench = Bench::viewing(a());
    bench.falls();
    bench.ready();
    bench.agent(FromAgent::Video(frame(1, true)));
    assert_eq!(avoided(&mut bench), [""; 0], "a cualquiera le pasa una vez");
    bench.falls();
    assert_eq!(avoided(&mut bench), ["nvenc:hevc"]);

    // El siguiente peldaño también falla, y se suma al anterior.
    for _ in 0..2 {
        bench.ready();
        bench.agent(FromAgent::Ability(able(Via::Vendor, Codec::H264)));
        bench.falls();
    }
    assert_eq!(avoided(&mut bench), ["nvenc:hevc,vendor:h264"]);
    // Detrás del de Windows no hay nada: sin él tampoco habría imagen.
    for _ in 0..6 {
        bench.ready();
        bench.agent(FromAgent::Ability(able(Via::Windows, Codec::H264)));
        bench.falls();
    }
    assert_eq!(avoided(&mut bench), [""; 0]);
}

#[test]
fn quedarse_mudo_cuenta_como_caerse() {
    let mut bench = Bench::viewing(a());
    let mut steps = Vec::new();
    for _ in 0..3 {
        bench.agent(FromAgent::Video(frame(1, true)));
        assert!((0..60).any(|_| bench.blind(1) > 0), "nadie lo reinicia");
        steps.extend(avoided(&mut bench));
    }
    assert_eq!(steps, ["nvenc:hevc"]);
}

/// Un controlador que tira el agente lo hace al preparar el primero, antes de que nadie mire. Uno que se cae
/// llevando horas sin codificar nada, no.
#[test]
fn solo_se_culpa_al_codificador_que_se_estaba_usando() {
    let mut bench = Bench::new();
    bench.falls();
    // Este ni siquiera llegó a decir que estaba listo.
    bench.agent(FromAgent::Ability(able(Via::Nvenc, Codec::Hevc)));
    bench.falls();
    assert_eq!(avoided(&mut bench), ["nvenc:hevc"], "recién arrancado");

    let mut bench = Bench::new();
    for _ in 0..5 {
        for n in 0..60 {
            bench.pass(Duration::from_secs(1));
            bench.agent(FromAgent::Pong(n));
        }
        bench.falls();
        bench.ready();
    }
    assert_eq!(avoided(&mut bench), [""; 0], "nadie miraba");

    // Ni cuando lo cierra el servicio o Windows cambia de sesión, ni si aún no dijo por dónde va.
    let mut bench = Bench::viewing(a());
    for _ in 0..5 {
        bench.give(Input::AgentGone { by_itself: false });
        bench.falls();
        bench.ready();
    }
    assert_eq!(avoided(&mut bench), [""; 0]);
}

/// Al cerrar la sesión, Windows termina todo lo que corre en ella, también el agente, y puede hacerlo antes de que se
/// note que la sesión cambió. Eso lo cuenta el siguiente agente, que está en otra.
#[test]
fn cerrar_la_sesion_de_windows_no_es_culpa_del_codificador() {
    let mut bench = Bench::viewing(a());
    for session in 2..8 {
        bench.agent(FromAgent::Video(frame(1, true)));
        bench.falls();
        bench.ready_in(session);
    }
    assert_eq!(avoided(&mut bench), [""; 0]);

    // Una caída de verdad, y después esas dos cosas a la vez: el siguiente agente ya salió sin ese codificador, y el
    // que venga detrás lo vuelve a tener.
    bench.falls();
    bench.ready_in(7);
    bench.falls();
    assert_eq!(avoided(&mut bench), ["nvenc:hevc"]);
    bench.ready_in(8);
    assert_eq!(avoided(&mut bench), [""]);
    // La de verdad sigue contando, también si después se cambia de sesión sin que nada se caiga.
    bench.give(Input::AgentGone { by_itself: false });
    bench.ready_in(9);
    bench.falls();
    assert_eq!(avoided(&mut bench), ["nvenc:hevc"]);
}

/// Pedirle a una tarjeta lo que no puede acaba sin imagen, o empezando dos veces.
#[test]
fn se_pide_lo_que_este_pc_puede() {
    let mut bench = Bench::bare(saved());
    let request = ViewRequest { codecs: vec![Codec::Hevc, Codec::H264], max_width: 2460, ..view() };
    bench.connect(a(), Some(request));
    let started = |bench: &mut Bench| match bench.agent_orders().pop() {
        Some(ToAgent::Start(params)) => (params.codec, params.fps, params.max_width),
        other => panic!("{other:?}"),
    };
    assert_eq!(started(&mut bench), (Codec::H264, 60, 1920), "hasta saberlo, lo que puede cualquiera");
    assert_eq!(bench.hub.host_state().codecs, [Codec::H264]);
    bench.ready();
    assert_eq!(started(&mut bench), (Codec::Hevc, 120, 2460));
    assert_eq!(bench.hub.host_state().codecs, [Codec::Hevc, Codec::H264]);

    // Falla en marcha y el agente sigue por otro camino: la tasa y el tamaño son los de ese.
    bench.agent(FromAgent::Ability(modest()));
    let out = bench.take();
    let limits = |o: &Output| matches!(o, Output::Core(Command::BitrateLimits { .. }));
    assert!(out.iter().any(limits), "H.264 necesita más tasa");
    bench.out = out;
    assert_eq!(started(&mut bench), (Codec::H264, 60, 1920));
    // Que lo repita no empieza nada.
    bench.agent(FromAgent::Ability(modest()));
    assert_eq!(bench.agent_orders(), []);
    // Y quien entra después ya lo encuentra sabido.
    bench.connect(b(), Some(view()));
    assert_eq!(started(&mut bench).1, 60);
}

// ---------------------------------------------------------------- Portapapeles

#[test]
fn el_portapapeles_no_rebota() {
    let mut bench = Bench::viewing(a());
    bench.connect(b(), None);
    bench.out.clear();
    bench.agent(FromAgent::Clipboard("del PC".into()));
    assert!(bench.commands().iter().all(|c| matches!(c, Command::Ctl { peer, .. } if *peer == a())));

    bench.says(a(), CtlMsg::Clipboard { text: "del celular".into() });
    assert_eq!(bench.agent_orders(), [ToAgent::Clipboard("del celular".into())]);
    bench.agent(FromAgent::Clipboard("del celular".into()));
    assert!(bench.told(a()).is_empty(), "alguien lo volvió a poner en el PC: no debe volver al celular");
    bench.agent(FromAgent::Clipboard("del celular".into()));
    assert_eq!(bench.told(a()).len(), 1, "copiarlo después a mano sí es una copia");

    bench.ui(UiRequest::SetSettings(Settings { share_clipboard: false, ..Settings::default() }));
    bench.take();
    bench.says(a(), CtlMsg::Clipboard { text: "privado".into() });
    bench.agent(FromAgent::Clipboard("privado".into()));
    assert!(bench.take().is_empty());
}

// ---------------------------------------------------------------- Ver el celular

fn phone_info() -> StreamInfo {
    StreamInfo {
        stream: StreamKind::PhoneScreen,
        codec: Codec::H264,
        width: 720,
        height: 1640,
        fps: 60,
        source_width: 1080,
        source_height: 2460,
        monitor: 0,
    }
}

fn phone_frame(peer: DeviceId, frame_id: u32, keyframe: bool, captured: Option<u64>) -> Event {
    let arrival = FrameArrival { first_packet_us: 500, complete_us: 600, captured_local_us: captured };
    Event::Video { peer, stream: StreamKind::PhoneScreen, packet: frame(frame_id, keyframe), arrival }
}

fn open(bench: &mut Bench, id: DeviceId) {
    bench.ui(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
}

#[test]
fn abrir_el_celular_lo_llama_y_al_conectar_pide_su_imagen() {
    let mut bench = Bench::new();
    open(&mut bench, a());
    let commands = bench.commands();
    let called = |c: &Command| matches!(c, Command::Call { peer, want } if *peer == a() && want.view_phone);
    assert!(commands.iter().any(called), "{commands:?}");

    bench.connect(a(), None);
    assert!(matches!(&bench.told(a())[..], [CtlMsg::StartView(v)] if v.stream == StreamKind::PhoneScreen));
    bench.says(a(), CtlMsg::StreamInfo(phone_info()));
    bench.core(phone_frame(a(), 1, true, Some(450)));
    bench.core(phone_frame(a(), 2, false, None));
    let told = bench.told_ui();
    let frames: Vec<_> = told
        .iter()
        .filter_map(|event| match event {
            UiEvent::PhoneFrame { frame, .. } => Some((frame.frame_id, frame.capture_us, frame.encoded_us)),
            _ => None,
        })
        .collect();
    assert!(told.contains(&UiEvent::PhoneStream { id: a(), info: phone_info() }));
    assert_eq!(frames, [(1, 450, 600), (2, 500, 600)], "las horas, en el reloj del PC");
    assert!(bench.state().devices.iter().any(|device| device.id == a() && device.viewed_from_pc));

    bench.ui(UiRequest::ClosePhone { id: a() });
    let commands = bench.commands();
    assert!(matches!(&commands[0], Command::Input { events, .. } if events[..] == [InputEvent::ReleaseAll]));
    assert!(matches!(&commands[1], Command::Ctl { msg: CtlMsg::StopView { .. }, .. }));
    assert!(matches!(&commands[2], Command::Disconnect { .. }), "se conectó solo para esto: {commands:?}");
}

#[test]
fn con_sesion_abierta_no_hace_falta_llamar_ni_se_corta_al_cerrar() {
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    assert!(matches!(&bench.told(a())[..], [CtlMsg::StartView(_)]));
    bench.ui(UiRequest::ClosePhone { id: a() });
    assert!(!bench.commands().iter().any(|c| matches!(c, Command::Disconnect { .. } | Command::Call { .. })));
    assert!(bench.hub.shows(a()), "sigue viendo el PC");
}

/// En la consola de desarrollo el agente no puede ver los avisos de administrador, y cuenta que no hay imagen.
#[test]
fn un_aviso_de_administrador_largo_no_reinicia_al_agente() {
    let mut bench = Bench::viewing(a());
    let at_sight = |secure| FromAgent::Desktop(DesktopState { secure, locked: false, user_session: true });
    bench.agent(at_sight(true));
    for _ in 0..12 {
        bench.agent(no_picture(NoPicture::Broken, "sin acceso"));
        assert_eq!(bench.blind(5), 0, "otro agente tampoco lo vería");
    }
    bench.agent(at_sight(false));
    assert_eq!(bench.blind(5), 0, "vuelve a contar desde aquí");
}

#[test]
fn la_entrada_de_la_interfaz_va_al_celular_que_se_ve() {
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    bench.out.clear();
    bench.ui(UiRequest::PhoneInput { id: a(), events: press() });
    bench.ui(UiRequest::PhoneTouchMove { id: a(), touches: Vec::new() });
    bench.ui(UiRequest::PhoneReport { id: a(), report: RxReport::default() });
    bench.ui(UiRequest::PhoneNeedsKeyframe { id: a() });
    let commands = bench.commands();
    assert!(matches!(
        &commands[..],
        [
            Command::Input { .. },
            Command::TouchMove { .. },
            Command::Report { .. },
            Command::RequestKeyframe { stream: StreamKind::PhoneScreen, .. }
        ]
    ));
    bench.ui(UiRequest::PhoneInput { id: b(), events: press() });
    assert!(bench.commands().is_empty(), "ese no se está viendo");
}

#[test]
fn el_sonido_del_celular_va_a_la_ventana_que_lo_pide() {
    let audio = |peer| Event::Audio { peer, packet: AudioPacket { seq: 3, capture_us: 9, data: vec![1] } };
    let want = |enabled| UiRequest::PhoneSound { id: a(), enabled };
    let mut bench = Bench::viewing(a());
    bench.ui(want(true));
    bench.core(audio(a()));
    assert!(bench.take().is_empty(), "nadie está viendo el celular");

    open(&mut bench, a());
    assert!(matches!(&bench.told(a())[..], [CtlMsg::StartView(view)] if !view.audio));
    bench.core(audio(a()));
    assert_eq!(bench.told_ui(), [], "no se pidió");
    bench.give(Input::Ui(UI + 1, want(true)));
    assert_eq!(bench.told(a()), [], "lo está viendo otra ventana");
    bench.ui(want(true));
    assert_eq!(bench.told(a()), [CtlMsg::SetAudio { enabled: true }]);
    bench.pass(STATE_EVERY);
    bench.out.clear();
    bench.says(a(), CtlMsg::PhoneSound(PhoneSound::On));
    bench.core(audio(a()));
    bench.core(audio(b()));
    let packet = AudioPacket { seq: 3, capture_us: 9, data: vec![1] };
    let told =
        [UiEvent::PhoneSound { id: a(), state: PhoneSound::On }, UiEvent::PhoneAudio { id: a(), packet }];
    assert_eq!(bench.told_ui(), told);
    assert!(!bench.hub.dirty, "el sonido no cambia el estado");
    assert!(bench.hub.watches[&a()].until.is_some(), "ni cuenta como imagen");

    // Tras un corte se pide otra vez con lo último que se quiso, también si se cambió durante él.
    let returns = |bench: &mut Bench| {
        bench.core(Event::Connected { peer: a(), path: path(PathKind::Local) });
        bench.told(a()).into_iter().find_map(|msg| match msg {
            CtlMsg::StartView(view) => Some(view.audio),
            _ => None,
        })
    };
    bench.core(Event::Interrupted { peer: a() });
    assert_eq!(returns(&mut bench), Some(true));
    bench.core(Event::Interrupted { peer: a() });
    bench.out.clear();
    bench.ui(want(false));
    assert_eq!(bench.told(a()), [CtlMsg::SetAudio { enabled: false }], "puede volver sin conectar de nuevo");
    assert_eq!(returns(&mut bench), Some(false));
    bench.out.clear();
    bench.core(audio(a()));
    assert_eq!(bench.told_ui(), [], "venía de camino");
}

#[test]
fn si_la_interfaz_se_atasca_espera_a_un_cuadro_clave() {
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    bench.core(phone_frame(a(), 1, true, None));
    bench.out.clear();
    bench.give(Input::PhoneVideoDropped(UI));
    bench.give(Input::PhoneVideoDropped(UI));
    let asked = |out: &[Command]| out.iter().filter(|c| matches!(c, Command::RequestKeyframe { .. })).count();
    assert_eq!(asked(&bench.commands()), 1);
    bench.core(phone_frame(a(), 2, false, None));
    assert!(bench.take().is_empty(), "sin el anterior no se puede decodificar");
    bench.now += REPEAT;
    bench.core(phone_frame(a(), 3, false, None));
    assert_eq!(asked(&bench.commands()), 1, "insiste si no llega");
    bench.core(phone_frame(a(), 4, true, None));
    bench.core(phone_frame(a(), 5, false, None));
    assert_eq!(bench.told_ui().len(), 2);
}

#[test]
fn un_celular_que_no_aparece_se_da_por_perdido() {
    let mut bench = Bench::new();
    open(&mut bench, a());
    bench.out.clear();
    bench.pass(PHONE_PATIENCE);
    let out = bench.take();
    let ended = UiEvent::PhoneEnded { id: a(), reason: StreamEndReason::Failed };
    assert!(out.iter().any(|output| matches!(output, Output::Ui(UI, event) if *event == ended)));
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Disconnect { .. }))), "deja de llamarlo");

    // O antes, si el núcleo ya se rindió.
    open(&mut bench, a());
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Unreachable });
    assert!(bench.told_ui().contains(&ended));
}

#[test]
fn si_se_pierde_la_conexion_con_el_celular_se_le_llama_otra_vez() {
    let mut bench = Bench::new();
    open(&mut bench, a());
    bench.connect(a(), None);
    bench.core(phone_frame(a(), 1, true, None));
    bench.core(Event::Interrupted { peer: a() });
    bench.out.clear();
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Lost });
    let out = bench.take();
    assert!(out.iter().any(|output| matches!(output, Output::Core(Command::Call { .. }))));
    assert!(!out.iter().any(|output| matches!(output, Output::Ui(_, UiEvent::PhoneEnded { .. }))));

    bench.connect(a(), None);
    assert!(matches!(&bench.told(a())[..], [CtlMsg::StartView(_)]));
    // Cortar desde el celular es una decisión.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    let ended = UiEvent::PhoneEnded { id: a(), reason: StreamEndReason::StoppedLocally };
    assert!(bench.told_ui().contains(&ended));
}

/// Android pudo cerrar la app durante el corte, y al volver espera a que alguien le dé permiso otra vez. Mientras tanto,
/// la última imagen no puede pasar por buena.
#[test]
fn si_tras_un_corte_no_vuelve_la_imagen_se_dice() {
    let mut bench = Bench::new();
    open(&mut bench, a());
    bench.connect(a(), None);
    bench.core(phone_frame(a(), 1, true, None));
    let seen = |bench: &mut Bench| bench.state().devices.iter().any(|device| device.viewed_from_pc);
    assert!(seen(&mut bench));
    for back in [true, false] {
        bench.core(Event::Interrupted { peer: a() });
        bench.connect(a(), None);
        assert!(!seen(&mut bench), "lo que hay en el visor es de antes del corte");
        if back {
            bench.core(phone_frame(a(), 2, true, None));
            assert!(seen(&mut bench));
        }
        bench.out.clear();
        bench.pass(PHONE_PATIENCE);
        let ended = UiEvent::PhoneEnded { id: a(), reason: StreamEndReason::Failed };
        assert_eq!(bench.told_ui().contains(&ended), !back);
    }
}

#[test]
fn si_la_interfaz_se_cierra_el_celular_queda_suelto() {
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    bench.ui(UiRequest::BeginPairing { cable: false });
    bench.out.clear();
    bench.give(Input::UiGone(UI));
    let commands = bench.commands();
    assert!(commands.iter().any(|c| matches!(c, Command::CancelPairing)));
    assert!(commands
        .iter()
        .any(|c| matches!(c, Command::Input { events, .. } if events[..] == [InputEvent::ReleaseAll])));

    // Se cerró durante un corte: el celular sigue mandando y hay que decírselo.
    bench.core(phone_frame(a(), 9, true, None));
    bench.core(phone_frame(a(), 10, false, None));
    assert_eq!(bench.told(a()), [CtlMsg::StopView { stream: StreamKind::PhoneScreen }]);
}

// ---------------------------------------------------------------- Las notificaciones de los celulares

fn alert(key: u64, text: &str) -> Alert {
    let (package, app, title) = ("com.x".into(), "Mensajes".into(), "Ana".into());
    Alert { key, package, app, title, text: text.into() }
}

impl Bench {
    /// Con alguien delante, o con Windows bloqueado.
    fn desk(&mut self, locked: bool) {
        self.give(Input::Desktop { user_session: true, locked });
    }

    fn alerts(&mut self, peer: DeviceId, alert: Alert) {
        self.core(Event::Signal { peer, msg_id: 1, body: SignalBody::Alert(alert) });
    }

    /// Lo que se manda a enseñar: qué dice, y si va sin cartel. De la que se quita, su clave.
    fn shown_alerts(&mut self) -> Vec<(String, bool)> {
        let sent = self.pick(|output| match output {
            Output::Attended { uis, events } => {
                assert_eq!(uis, [UI], "solo a las que pidieron estar al tanto");
                Some(events)
            }
            Output::Ui(_, UiEvent::PhoneAlert { .. }) => panic!("sin mirar quién está delante"),
            _ => None,
        });
        let told = |event| match event {
            UiEvent::PhoneAlert { alert, quiet, .. } => (alert.text, quiet),
            UiEvent::PhoneAlertGone { key, .. } => (format!("se quita la {key}"), true),
            other => panic!("{other:?}"),
        };
        sent.into_iter().flatten().map(told).collect()
    }
}

fn loud(text: &str) -> (String, bool) {
    (text.into(), false)
}

fn quiet(text: &str) -> (String, bool) {
    (text.into(), true)
}

#[test]
fn una_notificacion_del_celular_se_ve_y_se_quita_en_el_pc() {
    let mut bench = Bench::new();
    bench.desk(false);
    // Una herramienta conectada que no pidió nada no se entera.
    bench.give(Input::Ui(7, UiRequest::Diagnostics));
    bench.alerts(a(), alert(1, "Ya voy"));
    assert_eq!(bench.shown_alerts(), [loud("Ya voy")]);
    let gone = |key| Event::Signal { peer: a(), msg_id: 2, body: SignalBody::AlertGone { key } };
    bench.core(gone(1));
    assert_eq!(bench.shown_alerts(), [quiet("se quita la 1")]);
    // Tampoco el servicio recién arrancado sabe cuáles hay a la vista.
    bench.core(gone(9));
    assert_eq!(bench.shown_alerts(), [quiet("se quita la 9")]);
    assert!(bench.commands().is_empty(), "las confirma el núcleo");
}

#[test]
fn con_windows_bloqueado_las_notificaciones_esperan() {
    let mut bench = Bench::new();
    bench.alerts(a(), alert(1, "sin nadie en Windows"));
    bench.desk(true);
    bench.alerts(a(), alert(2, "bloqueado"));
    bench.alerts(b(), alert(2, "del otro celular"));
    bench.alerts(a(), alert(3, "esta se quita"));
    bench.core(Event::Signal { peer: a(), msg_id: 2, body: SignalBody::AlertGone { key: 3 } });
    bench.alerts(a(), alert(2, "bloqueado, y cambió"));
    assert_eq!(bench.shown_alerts(), [quiet("se quita la 3")], "lo que dicen no sale de aquí");
    bench.desk(false);
    let late = ["sin nadie en Windows", "del otro celular", "bloqueado, y cambió"].map(quiet);
    assert_eq!(bench.shown_alerts(), late, "sin cartel: ya pasaron");
    bench.desk(true);
    bench.desk(false);
    assert!(bench.shown_alerts().is_empty(), "una sola vez");
}

/// Al iniciar sesión, la app tarda unos segundos en abrirse. Y entre que se decide enseñar una y se enseña, alguien
/// puede bloquear el PC.
#[test]
fn la_notificacion_que_no_vio_nadie_no_se_pierde() {
    let mut bench = Bench::new();
    bench.desk(false);
    bench.give(Input::UiGone(UI));
    bench.alerts(a(), alert(1, "con la app cerrada"));
    assert!(bench.shown_alerts().is_empty());
    bench.ui(UiRequest::Subscribe);
    assert_eq!(bench.shown_alerts(), [quiet("con la app cerrada")]);

    bench.alerts(a(), alert(2, "justo al bloquear"));
    bench.alerts(a(), alert(3, "esta sí la vio"));
    assert_eq!(bench.shown_alerts(), [loud("justo al bloquear"), loud("esta sí la vio")]);
    bench.give(Input::Unseen(vec![(a(), 2)]));
    assert!(bench.shown_alerts().is_empty(), "no se insiste sin parar");
    bench.desk(true);
    bench.desk(false);
    assert_eq!(bench.shown_alerts(), [quiet("justo al bloquear")]);
}

/// El cartel saldría en la imagen que ve el otro equipo, que puede ser el mismo celular.
#[test]
fn mientras_alguien_ve_el_pc_las_notificaciones_llegan_sin_cartel() {
    let mut bench = Bench::viewing(a());
    bench.desk(false);
    bench.alerts(a(), alert(1, "Ya voy"));
    assert_eq!(bench.shown_alerts(), [quiet("Ya voy")]);
    bench.says(a(), CtlMsg::StopView { stream: StreamKind::PcScreen });
    bench.alerts(a(), alert(2, "Ya llegué"));
    assert_eq!(bench.shown_alerts(), [loud("Ya llegué")]);
}

#[test]
fn con_el_interruptor_apagado_no_se_guarda_ni_se_ve_ninguna() {
    let mut bench = Bench::new();
    bench.desk(true);
    bench.alerts(a(), alert(1, "de antes de apagarlo"));
    bench.ui(UiRequest::SetSettings(Settings { phone_alerts: false, ..Settings::default() }));
    bench.alerts(a(), alert(2, "con él apagado"));
    bench.desk(false);
    bench.alerts(a(), alert(3, "y con alguien delante"));
    bench.ui(UiRequest::SetSettings(Settings::default()));
    bench.ui(UiRequest::Subscribe);
    assert!(bench.shown_alerts().is_empty());
    bench.alerts(a(), alert(4, "al volver a encenderlo"));
    assert_eq!(bench.shown_alerts(), [loud("al volver a encenderlo")]);
}

#[test]
fn las_notificaciones_solo_son_de_los_celulares_unidos() {
    let mut saved = saved();
    saved.peers[1].kind = DeviceKind::Watcher;
    let mut bench = Bench::bare(saved);
    bench.ui(UiRequest::Subscribe);
    bench.desk(true);
    bench.alerts(b(), alert(1, "de un ayudante"));
    bench.alerts(id(5), alert(1, "de uno que no está unido"));
    bench.alerts(a(), alert(1, "del celular"));
    bench.ui(UiRequest::Forget { id: a() });
    bench.desk(false);
    assert!(bench.shown_alerts().is_empty(), "del que se olvidó, tampoco");
}

// ---------------------------------------------------------------- Archivos

/// Quien se va y deja un celular abierto en el PC no lo encuentra sin batería por la mañana.
#[test]
fn con_windows_bloqueado_el_celular_descansa() {
    let mut bench = Bench::new();
    let locked = |locked| Input::Desktop { user_session: true, locked };
    open(&mut bench, a());
    bench.connect(a(), None);
    bench.core(phone_frame(a(), 1, true, None));
    // Bloquear y volver enseguida no corta nada.
    bench.give(locked(true));
    bench.pass(UNSEEN_PATIENCE / 2);
    bench.give(locked(false));
    bench.pass(UNSEEN_PATIENCE * 2);
    bench.give(locked(true));
    bench.out.clear();
    bench.pass(UNSEEN_PATIENCE - Duration::from_millis(1));
    assert!(bench.hub.watches.contains_key(&a()));
    bench.pass(Duration::from_millis(1));
    let out = bench.take();
    let stop = CtlMsg::StopView { stream: StreamKind::PhoneScreen };
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Ctl { msg, .. }) if *msg == stop)));
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Disconnect { .. }))), "lo llamó este PC");
    let ended = |o: &Output| {
        matches!(o, Output::Ui(UI, UiEvent::PhoneEnded { reason: StreamEndReason::Requested, .. }))
    };
    assert_eq!(out.iter().filter(|o| ended(o)).count(), 1);
    // Quien ve el PC desde un celular sigue viéndolo.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Local });
    bench.connect(b(), Some(view()));
    bench.out.clear();
    bench.pass(UNSEEN_PATIENCE * 2);
    assert!(bench.hub.shows(b()));
}

#[test]
fn un_archivo_llama_al_celular_y_lo_despide_al_terminar() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::SendFile { id: a(), path: r"C:\foto.jpg".into() });
    let out = bench.take();
    let Some(Output::OpenFile { transfer, ui: UI, .. }) =
        out.iter().find(|o| matches!(o, Output::OpenFile { .. }))
    else {
        panic!("hay que abrirlo con la identidad de quien lo pide")
    };
    let transfer = *transfer;
    assert!(out.iter().any(|output| matches!(output, Output::Core(Command::Call { .. }))));
    bench.give(Input::File { transfer, news: News::Opened { size: 0 } });
    bench.connect(a(), None);
    let offer = bench
        .commands()
        .into_iter()
        .find_map(|c| match c {
            Command::Bulk { msg: BulkMsg::Offer { id, .. }, .. } => Some(id),
            _ => None,
        })
        .expect("al conectar se ofrece");
    bench.core(Event::Bulk { peer: a(), msg: BulkMsg::Accept { id: offer } });
    assert!(bench.commands().iter().any(|c| matches!(c, Command::Disconnect { .. })));
}

#[test]
fn si_el_celular_no_responde_se_explica() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::SendFile { id: a(), path: "x".into() });
    bench.give(Input::File { transfer: 1, news: News::Opened { size: 9 } });
    bench.out.clear();
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Unreachable });
    let told = bench.told_ui();
    assert!(told
        .iter()
        .any(|event| matches!(event, UiEvent::Error { text } if text.contains("no responde"))));
    assert!(told.iter().any(|event| matches!(event, UiEvent::FileProgress { failed: true, .. })));
}

#[test]
fn un_archivo_que_no_se_puede_leer_no_deja_al_celular_sonando() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::SendFile { id: a(), path: "x".into() });
    bench.give(Input::File { transfer: 1, news: News::failed(&std::io::ErrorKind::PermissionDenied.into()) });
    let out = bench.take();
    assert!(out
        .iter()
        .any(|o| matches!(o, Output::Ui(UI, UiEvent::Error { text }) if text.contains("permiso"))));
    assert!(out.iter().any(|o| matches!(o, Output::Ui(UI, UiEvent::FileProgress { failed: true, .. }))));
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Disconnect { .. }))));
}

/// El primero que envía el celular.
const FIRST: u32 = PHONE_TRANSFER | 1;

impl Bench {
    fn bulk(&mut self, peer: DeviceId, msg: BulkMsg) {
        self.core(Event::Bulk { peer, msg });
    }

    fn arrives(&mut self, event: FileEvent) {
        self.give(Input::Arriving(Effect::Event(event)));
    }

    /// El celular ofrece un archivo, y ya tiene sitio.
    fn receiving(&mut self, peer: DeviceId, id: u32) {
        self.bulk(peer, BulkMsg::Offer { id, name: "../foto.jpg".into(), size: 9 });
        self.arrives(FileEvent::Offered { peer, id, name: "foto.jpg".into(), size: 9 });
        self.give(Input::Landed { peer, id, place: Ok(place()) });
    }

    /// Llega un archivo entero, y nada más detrás.
    fn receives(&mut self, peer: DeviceId, id: u32) {
        self.receiving(peer, id);
        self.arrives(FileEvent::Ended { peer, id, ok: true });
        self.pass(Duration::from_secs(5));
    }

    /// Lo que se manda a contar a quien lo recibió. Nunca a todas las ventanas.
    fn arrived(&mut self) -> Vec<Arrived> {
        self.pick(|output| match output {
            Output::Arrived { uis, arrived } => {
                assert_eq!(uis, [UI], "solo a las que pidieron estar al tanto");
                Some(arrived)
            }
            Output::Ui(_, UiEvent::FilesReceived { .. } | UiEvent::TextReceived { .. }) => {
                panic!("sin mirar de quién es")
            }
            _ => None,
        })
    }

    /// Cómo va lo que llega: número, bytes y si falló. Solo en la sesión donde se guarda.
    fn incoming(&mut self) -> Vec<(u32, u64, bool)> {
        self.pick(|output| match output {
            Output::InSession { session, uis, event } => {
                assert_eq!((session, &uis[..]), (1, &[UI][..]));
                incoming(event)
            }
            Output::Ui(_, UiEvent::FileProgress { incoming: true, .. }) => panic!("sin mirar de quién es"),
            _ => None,
        })
    }

    /// Lo que se le contesta al celular de lo que envía.
    fn answers(&mut self) -> Vec<BulkMsg> {
        self.pick(|output| match output {
            Output::Core(Command::Bulk { msg, .. }) => Some(msg),
            _ => None,
        })
    }

    /// Si se cuelga a algún celular, o se le llama.
    fn hangs_up(&mut self) -> bool {
        let commands = self.commands();
        assert!(!commands.iter().any(|command| matches!(command, Command::Call { .. })), "nadie lo pidió");
        commands.iter().any(|command| matches!(command, Command::Disconnect { .. }))
    }
}

/// En la sesión en la que está el agente de las pruebas.
fn place() -> Place {
    Place { session: 1, path: r"D:\Descargas\Slipcast\foto.jpg".into() }
}

fn files(count: u32) -> Arrived {
    let path = r"D:\Descargas\Slipcast\foto.jpg".into();
    Arrived { session: 1, event: UiEvent::FilesReceived { id: a(), count, path } }
}

fn text() -> Arrived {
    Arrived { session: 1, event: UiEvent::TextReceived { id: a() } }
}

/// Lo que dice un avance de algo que llega: número, bytes y si falló.
fn incoming(event: UiEvent) -> Option<(u32, u64, bool)> {
    match event {
        UiEvent::FileProgress { transfer, sent, failed, incoming: true, .. } => {
            Some((transfer, sent, failed))
        }
        _ => None,
    }
}

/// Recibir no es manejar, y con la sesión bloqueada la carpeta de la persona sigue ahí.
#[test]
fn un_archivo_del_celular_llega_sin_preguntar_y_se_cuenta_una_vez() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::SetSettings(Settings { allow_control: false, ..Settings::default() }));
    bench.give(Input::Desktop { user_session: true, locked: true });
    bench.connect(a(), None);
    bench.out.clear();
    let offer = BulkMsg::Offer { id: FIRST, name: "../foto.jpg".into(), size: 9 };
    bench.bulk(a(), offer.clone());
    let out = bench.take();
    assert!(out.iter().any(|o| matches!(o, Output::Receive(peer, msg) if (*peer, msg) == (a(), &offer))));
    assert!(out.iter().any(|o| matches!(o, Output::StayAwake(true))), "a la mitad no se puede dormir");

    bench.arrives(FileEvent::Offered { peer: a(), id: FIRST, name: "foto.jpg".into(), size: 9 });
    let saves = bench.pick(|output| match output {
        Output::SaveFile { peer, id, name, size } => Some((peer, id, name, size)),
        _ => None,
    });
    assert_eq!(saves, [(a(), FIRST, "foto.jpg".to_owned(), 9)]);
    bench.give(Input::Landed { peer: a(), id: FIRST, place: Ok(place()) });
    // Lo que contesta quien los escribe sale tal cual.
    bench.give(Input::Arriving(Effect::Send(a(), BulkMsg::Accept { id: FIRST })));
    bench.arrives(FileEvent::Progress { peer: a(), id: FIRST, received: 4, size: 9 });
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST, ok: true });
    let out = bench.take();
    let accepted = BulkMsg::Accept { id: FIRST };
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Bulk { msg, .. }) if *msg == accepted)));
    bench.out = out;
    assert_eq!(bench.incoming(), [(1, 0, false), (1, 4, false), (1, 9, false)]);

    bench.pass(Duration::from_secs(5));
    let out = bench.take();
    assert!(out.iter().any(|o| matches!(o, Output::StayAwake(false))));
    bench.out = out;
    assert_eq!(bench.arrived(), [files(1)]);
}

/// La app se cerró del todo, o el PC lo tiene otra cuenta: quien lo recibió se entera al volver.
#[test]
fn el_aviso_de_que_llego_algo_espera_a_quien_lo_recibio() {
    let mut bench = Bench::new();
    bench.desk(false);
    bench.connect(a(), None);
    bench.give(Input::UiGone(UI));
    bench.receives(a(), FIRST);
    bench.bulk(a(), BulkMsg::Text { id: FIRST + 1, text: "hola".into() });
    assert!(bench.arrived().is_empty(), "no hay ninguna ventana");
    bench.ui(UiRequest::Subscribe);
    assert_eq!(bench.arrived(), [files(1), text()]);

    // La ventana que hay es de otra cuenta.
    bench.receives(a(), FIRST + 2);
    assert_eq!(bench.arrived(), [files(1)]);
    bench.give(Input::Untold(files(1).into()));
    assert!(bench.arrived().is_empty(), "no se insiste sin parar");
    bench.desk(true);
    assert_eq!(bench.arrived(), [files(1)], "puede ser que vuelva, aunque sea bloqueada");
    bench.give(Input::Untold(files(1).into()));
    // Lo que llegue mientras tanto se cuenta junto.
    bench.receives(a(), FIRST + 3);
    assert_eq!(bench.arrived(), [files(2)]);
    bench.give(Input::Untold(files(2).into()));
    // Cambiar de cuenta puede tardar menos de lo que se tarda en mirar si está bloqueado, pero el agente es otro.
    bench.ready_in(2);
    assert_eq!(bench.arrived(), [files(2)]);
    bench.give(Input::Untold(files(2).into()));
    bench.ui(UiRequest::Forget { id: a() });
    bench.give(Input::Untold(files(1).into()));
    bench.desk(false);
    assert!(bench.arrived().is_empty(), "ya no es de este PC, tampoco lo que venía de vuelta");
}

/// «Ya está copiado» tiene que seguir siendo verdad cuando se lea.
#[test]
fn el_aviso_de_un_texto_no_espera_si_se_copia_otra_cosa() {
    let mut bench = Bench::new();
    bench.desk(false);
    bench.connect(a(), None);
    let copies: [fn(&mut Bench); 2] = [
        |bench| bench.agent(FromAgent::Clipboard("copiado en el PC".into())),
        |bench| bench.says(a(), CtlMsg::Clipboard { text: "copiado en el celular".into() }),
    ];
    for copy in copies {
        bench.bulk(a(), BulkMsg::Text { id: FIRST, text: "hola".into() });
        assert_eq!(bench.arrived(), [text()]);
        bench.give(Input::Untold(text().into()));
        copy(&mut bench);
        bench.ui(UiRequest::Subscribe);
        assert!(bench.arrived().is_empty());
    }
}

#[test]
fn las_ventanas_cancelan_igual_lo_que_sale_y_lo_que_llega() {
    let mut bench = Bench::new();
    bench.connect(a(), None);
    bench.ui(UiRequest::SendFile { id: a(), path: "x".into() });
    bench.receiving(a(), FIRST);
    bench.out.clear();
    bench.ui(UiRequest::CancelFile { transfer: 2 });
    let out = bench.take();
    assert!(out.iter().any(|o| matches!(o, Output::DropFile { peer, id: FIRST } if *peer == a())));
    assert!(bench.hub.transfers.sending(a()), "el otro sigue");
    bench.ui(UiRequest::CancelFile { transfer: 1 });
    assert!(bench.take().iter().any(|o| matches!(o, Output::CloseFile { transfer: 1 })));
}

#[test]
fn solo_se_recibe_de_un_celular_y_con_sus_numeros() {
    let mut helper = saved();
    helper.peers[1].kind = DeviceKind::Watcher;
    let mut bench = Bench::bare(helper);
    bench.ready();
    bench.give(Input::Desktop { user_session: true, locked: false });
    let gifts = |id| {
        [
            BulkMsg::Offer { id, name: "a".into(), size: 1 },
            BulkMsg::OfferApp { id, version: "9.0.0".into(), size: 1 },
            BulkMsg::Text { id, text: "a".into() },
        ]
    };
    for (peer, id) in [(b(), FIRST), (a(), 1), (id(7), FIRST)] {
        bench.connect(peer, None);
        bench.out.clear();
        for gift in gifts(id) {
            let app = matches!(gift, BulkMsg::OfferApp { .. });
            bench.bulk(peer, gift);
            let out = bench.take();
            assert!(!out.iter().any(|o| matches!(o, Output::Agent(ToAgent::Clipboard(_)))));
            // Una app la rechaza quien recibe los archivos, que nunca la pidió.
            let left = out.iter().any(|o| matches!(o, Output::Receive(..)));
            assert_eq!(left, app && id == FIRST);
            let no = BulkMsg::Refuse { id };
            let refused =
                out.iter().any(|o| matches!(o, Output::Core(Command::Bulk { msg, .. }) if *msg == no));
            assert!(refused || left);
        }
        assert!(!bench.hub.arrivals.any());
    }
}

/// Es un envío a propósito: no depende de que se comparta el portapapeles.
#[test]
fn un_texto_del_celular_queda_en_el_portapapeles() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::SetSettings(Settings { share_clipboard: false, ..Settings::default() }));
    bench.connect(a(), None);
    let send = |bench: &mut Bench, text: &str| {
        bench.out.clear();
        bench.bulk(a(), BulkMsg::Text { id: FIRST, text: text.into() });
        let out = bench.take();
        let copied = out.iter().any(|o| matches!(o, Output::Agent(ToAgent::Clipboard(sent)) if sent == text));
        let told =
            out.iter().any(|o| matches!(o, Output::Arrived { arrived, .. } if *arrived == self::text()));
        assert_eq!(copied, told);
        bench.out = out;
        let answer = bench.answers().remove(0);
        assert_eq!(copied, answer == BulkMsg::Accept { id: FIRST });
        answer
    };
    let no = |why| BulkMsg::Declined { id: FIRST, why };
    assert_eq!(send(&mut bench, "hola"), no(Declined::NobodyThere));
    bench.give(Input::Desktop { user_session: true, locked: true });
    let longest = "ñ".repeat(MAX_SHARED_TEXT / 2);
    for text in ["hola", &longest] {
        assert_eq!(send(&mut bench, text), BulkMsg::Accept { id: FIRST });
    }
    assert_eq!(send(&mut bench, ""), BulkMsg::Refuse { id: FIRST });
    assert_eq!(send(&mut bench, &(longest + "a")), BulkMsg::Refuse { id: FIRST });
    // Se perdería sin que nadie lo supiera.
    bench.falls();
    assert_eq!(send(&mut bench, "hola"), no(Declined::CannotWrite));
}

/// Quien llamó fue el PC, así que cuelga él: pero no con algo a medias, ni entre una foto y la siguiente.
#[test]
fn no_se_cuelga_a_un_celular_que_esta_enviando_algo() {
    let mut bench = Bench::new();
    open(&mut bench, a());
    bench.connect(a(), None);
    bench.receiving(a(), FIRST);
    bench.out.clear();
    bench.ui(UiRequest::ClosePhone { id: a() });
    assert!(!bench.hangs_up());
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST, ok: true });
    bench.pass(Duration::from_secs(1));
    bench.receiving(a(), FIRST + 1);
    bench.pass(Duration::from_secs(60));
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST + 1, ok: true });
    assert!(!bench.hangs_up());
    bench.pass(Duration::from_secs(5));
    assert!(bench.hangs_up());

    // Echar a quien usa el PC tampoco corta lo que envía. Después, se cuelga.
    let mut bench = Bench::viewing(b());
    bench.receiving(b(), FIRST);
    bench.out.clear();
    bench.ui(UiRequest::EndSession { id: b() });
    assert!(!bench.hub.shows(b()) && !bench.hangs_up());
    bench.arrives(FileEvent::Ended { peer: b(), id: FIRST, ok: false });
    bench.pass(Duration::from_secs(5));
    assert!(bench.hangs_up());

    // A quien vino por su cuenta no lo despide el PC.
    let mut bench = Bench::new();
    bench.connect(a(), None);
    bench.receiving(a(), FIRST);
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST, ok: true });
    bench.pass(Duration::from_secs(5));
    assert!(!bench.hangs_up());
}

#[test]
fn si_el_celular_se_va_no_queda_nada_llegando() {
    let mut bench = Bench::new();
    bench.connect(a(), None);
    bench.receiving(a(), FIRST);
    bench.out.clear();
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Lost });
    assert!(bench.take().iter().any(|o| matches!(o, Output::DropFiles(peer) if *peer == a())));
    bench.arrives(FileEvent::Ended { peer: a(), id: FIRST, ok: false });
    bench.pass(Duration::from_secs(5));
    assert_eq!(bench.incoming(), [(1, 0, true)]);
    assert!(!bench.hub.arrivals.any());

    // Olvidarlo a mitad de un envío tampoco deja nada en la ventana.
    bench.connect(a(), None);
    bench.receiving(a(), FIRST + 1);
    bench.out.clear();
    bench.ui(UiRequest::Forget { id: a() });
    assert_eq!(bench.incoming(), [(2, 0, true)]);
}

// ---------------------------------------------------------------- Energía

fn power(bench: &mut Bench, action: PowerAction) -> PowerResult {
    let body = SignalBody::Power { action, force: false };
    bench.core(Event::Signal { peer: a(), msg_id: 55, body });
    let answers = bench.pick(|output| match output {
        Output::Core(Command::Signal { body: SignalBody::PowerAck { request: 55, result }, .. }) => {
            Some(result)
        }
        _ => None,
    });
    answers[0]
}

#[test]
fn apagar_avisa_diez_segundos_y_se_despide() {
    let mut bench = Bench::viewing(a());
    assert_eq!(power(&mut bench, PowerAction::Restart), PowerResult::Scheduled);
    bench.pass(Duration::from_millis(9_500));
    let out = bench.take();
    let ui = out.iter().filter(|o| matches!(o, Output::Ui(UI, UiEvent::PowerCountdown { .. }))).count();
    let phone =
        |o: &&Output| matches!(o, Output::Core(Command::Ctl { msg: CtlMsg::PowerCountdown { .. }, .. }));
    assert_eq!((ui, out.iter().filter(phone).count()), (9, 9), "del 9 al 1; el 10 salió al pedirlo");
    assert!(!out.iter().any(|output| matches!(output, Output::Power { .. })));

    bench.pass(Duration::from_millis(600));
    let out = bench.take();
    let bye =
        |o: &Output| matches!(o, Output::Core(Command::Farewell { reason: FarewellReason::Restart, .. }));
    assert!(out.iter().any(bye) && !out.iter().any(|o| matches!(o, Output::Power { .. })), "primero, avisar");
    bench.pass(FAREWELL);
    let done = |o: &Output| matches!(o, Output::Power { action: PowerAction::Restart, force: false });
    assert!(bench.take().iter().any(done));

    // Windows avisa después de que se apaga, sin decir que es un reinicio.
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    assert!(bench.take().iter().any(bye));
}

#[test]
fn se_puede_cancelar_desde_ambos_lados() {
    for from_phone in [true, false] {
        let mut bench = Bench::viewing(a());
        power(&mut bench, PowerAction::Shutdown);
        bench.pass(Duration::from_secs(3));
        bench.out.clear();
        if from_phone {
            bench.says(a(), CtlMsg::CancelPower);
        } else {
            bench.ui(UiRequest::CancelPower);
        }
        let out = bench.take();
        let over = UiEvent::PowerCountdown { action: PowerAction::Shutdown, seconds: 0, firmware: false };
        assert!(out.iter().any(|output| matches!(output, Output::Ui(UI, event) if *event == over)));
        let told = |o: &Output| matches!(o, Output::Core(Command::Ctl { msg: CtlMsg::CancelPower, .. }));
        assert!(out.iter().any(told));
        bench.pass(Duration::from_secs(20));
        assert!(!bench.take().iter().any(|output| matches!(output, Output::Power { .. })));
    }
}

/// El PC hace una sola cosa, la última que le pidieron, y la cancela cualquiera.
#[test]
fn con_dos_celulares_vale_lo_ultimo_y_una_sola_vez() {
    let ask = |bench: &mut Bench, peer, body| bench.core(Event::Signal { peer, msg_id: 1, body });
    let order = |action| SignalBody::Power { action, force: false };
    let done = |bench: &mut Bench| {
        bench.pick(|output| match output {
            Output::Power { action, .. } => Some(action),
            _ => None,
        })
    };
    let mut bench = Bench::new();
    ask(&mut bench, a(), order(PowerAction::Shutdown));
    bench.pass(Duration::from_secs(9));
    ask(&mut bench, b(), order(PowerAction::Restart));
    bench.pass(Duration::from_secs(9));
    assert_eq!(done(&mut bench), []);
    bench.pass(Duration::from_secs(60));
    assert_eq!(done(&mut bench), [PowerAction::Restart]);

    ask(&mut bench, a(), order(PowerAction::Shutdown));
    bench.pass(Duration::from_secs(3));
    ask(&mut bench, b(), SignalBody::CancelPower);
    bench.pass(Duration::from_secs(60));
    assert_eq!(done(&mut bench), []);
}

/// Con la app abierta, pero sin haber entrado al PC, no hay sesión por la que pedirlo.
#[test]
fn se_puede_cancelar_sin_sesion() {
    let cancel = |bench: &mut Bench| {
        bench.out.clear();
        bench.core(Event::Signal { peer: a(), msg_id: 56, body: SignalBody::CancelPower });
        bench.pick(|output| match output {
            Output::Core(Command::Signal { peer, body: SignalBody::PowerAck { request: 56, result } }) => {
                Some((peer, result))
            }
            _ => None,
        })
    };
    let done = |bench: &mut Bench| bench.take().iter().any(|output| matches!(output, Output::Power { .. }));
    let mut bench = Bench::new();
    power(&mut bench, PowerAction::Shutdown);
    bench.pass(Duration::from_secs(3));
    assert_eq!(cancel(&mut bench), [(a(), PowerResult::Cancelled)]);
    bench.pass(Duration::from_secs(20));
    assert!(!done(&mut bench));
    assert_eq!(cancel(&mut bench), [(a(), PowerResult::Cancelled)], "nada programado, nada pendiente");

    power(&mut bench, PowerAction::Shutdown);
    bench.pass(Duration::from_secs(10));
    assert_eq!(cancel(&mut bench), [(a(), PowerResult::Failed)], "ya se está despidiendo");
    bench.pass(FAREWELL);
    assert!(done(&mut bench));
    bench.pass(Duration::from_secs(5));
    assert_eq!(cancel(&mut bench), [(a(), PowerResult::Failed)], "Windows ya se está apagando");
    // Un programa con algo sin guardar lo impidió, y se vuelve a pedir.
    power(&mut bench, PowerAction::Shutdown);
    assert_eq!(cancel(&mut bench), [(a(), PowerResult::Cancelled)]);
    bench.pass(Duration::from_secs(20));
    assert!(!done(&mut bench));
}

#[test]
fn lo_que_no_se_puede_o_no_se_permite_se_dice() {
    let mut bench = Bench::viewing(a());
    assert_eq!(power(&mut bench, PowerAction::Suspend), PowerResult::Unsupported, "este PC no lo admite");
    bench.ui(UiRequest::SetSettings(Settings { allow_power: false, ..Settings::default() }));
    assert_eq!(power(&mut bench, PowerAction::Shutdown), PowerResult::Unsupported);
    bench.says(a(), CtlMsg::Power { action: PowerAction::Lock, force: false });
    bench.pass(Duration::from_secs(20));
    assert!(!bench.take().iter().any(|output| matches!(output, Output::Power { .. })));
}

/// No se pierde nada, y quien bloquea desde lejos lo quiere ya.
#[test]
fn bloquear_es_inmediato_y_no_cancela_lo_programado() {
    let locks = |out: &[Output]| {
        out.iter().filter(|o| matches!(o, Output::Power { action: PowerAction::Lock, .. })).count()
    };
    let counts = |out: &[Output]| {
        out.iter().filter(|o| matches!(o, Output::Ui(_, UiEvent::PowerCountdown { .. }))).count()
    };
    let mut bench = Bench::viewing(a());
    bench.says(a(), CtlMsg::Power { action: PowerAction::Lock, force: false });
    let out = bench.take();
    assert_eq!((locks(&out), counts(&out)), (1, 0));
    bench.pass(Duration::from_secs(20));
    assert_eq!(locks(&bench.take()), 0, "una sola vez");
    assert_eq!(power(&mut bench, PowerAction::Lock), PowerResult::Done);

    // El reinicio que ya se había pedido sigue su curso.
    power(&mut bench, PowerAction::Restart);
    bench.says(a(), CtlMsg::Power { action: PowerAction::Lock, force: false });
    bench.pass(Duration::from_secs(20));
    let out = bench.take();
    assert_eq!(locks(&out), 1);
    assert!(out.iter().any(|o| matches!(o, Output::Power { action: PowerAction::Restart, .. })));
}

fn can_open_firmware(yes: bool) -> Input {
    Input::Wake(WakeStatus { can_open_firmware: yes, ..WakeStatus::default() })
}

fn opens_firmware(out: &[Output]) -> usize {
    out.iter().filter(|output| matches!(output, Output::OpenFirmware)).count()
}

#[test]
fn reiniciar_para_abrir_el_bios_se_anuncia_y_se_puede_cancelar() {
    let mut bench = Bench::viewing(a());
    // Quien lo pide está delante: no cuenta el permiso que tengan los dispositivos.
    bench.ui(UiRequest::SetSettings(Settings { allow_power: false, ..Settings::default() }));
    bench.out.clear();
    bench.ui(UiRequest::RestartToFirmware);
    bench.pass(Duration::from_secs(20));
    let count =
        |o: &Output| matches!(o, Output::Ui(_, UiEvent::PowerCountdown { .. }) | Output::Power { .. });
    assert!(!bench.take().iter().any(count), "este equipo no lo admite");

    bench.give(can_open_firmware(true));
    bench.ui(UiRequest::RestartToFirmware);
    let out = bench.take();
    let first = UiEvent::PowerCountdown { action: PowerAction::Restart, seconds: 10, firmware: true };
    assert!(out.iter().any(|o| matches!(o, Output::Ui(UI, event) if *event == first)));
    let phone = CtlMsg::PowerCountdown { action: PowerAction::Restart, seconds: 10 };
    let told =
        |o: &Output| matches!(o, Output::Core(Command::Ctl { peer, msg }) if *peer == a() && *msg == phone);
    assert!(out.iter().any(told), "a quien lo está usando también se le avisa");

    bench.pass(Duration::from_secs(3));
    bench.ui(UiRequest::Subscribe);
    let halfway = UiEvent::PowerCountdown { action: PowerAction::Restart, seconds: 7, firmware: true };
    assert!(bench.told_ui().contains(&halfway), "quien abre la ventana a mitad ve lo mismo");
    bench.ui(UiRequest::CancelPower);
    bench.pass(Duration::from_secs(20));
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    let out = bench.take();
    assert!(!out.iter().any(|o| matches!(o, Output::Power { .. })) && opens_firmware(&out) == 0);
}

/// Se pidió apagarlo, y alguien lo durmió antes de que se cumpliera. Quien lo despierta por la mañana no se lo puede
/// encontrar apagándose.
#[test]
fn una_orden_de_antes_de_dormir_no_se_cumple_al_despertar() {
    let mut bench = Bench::viewing(a());
    power(&mut bench, PowerAction::Shutdown);
    bench.pass(Duration::from_secs(4));
    bench.give(Input::Leaving(FarewellReason::Suspend));
    bench.now += Duration::from_secs(8 * 3600);
    bench.out.clear();
    bench.give(Input::Awake);
    bench.pass(Duration::from_secs(30));
    let out = bench.take();
    assert!(!out.iter().any(|o| matches!(o, Output::Power { .. })));
    let over = |o: &Output| matches!(o, Output::Ui(UI, UiEvent::PowerCountdown { seconds: 0, .. }));
    assert!(out.iter().any(over), "y la ventana deja de contar");
}

/// Lo durmió un celular, y quien lo despierta lo apaga al rato: en el celular, apagado no es lo mismo que dormido.
#[test]
fn al_despertar_se_olvida_por_que_se_durmio() {
    let mut bench = Bench::viewing(a());
    bench.hub.setup.can_suspend = true;
    power(&mut bench, PowerAction::Suspend);
    bench.pass(Duration::from_secs(12));
    bench.give(Input::Leaving(FarewellReason::Suspend));
    bench.now += Duration::from_secs(60);
    bench.give(Input::Awake);
    bench.out.clear();
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    let bye = |o: &Output| match o {
        Output::Core(Command::Farewell { reason, .. }) => Some(*reason),
        _ => None,
    };
    assert_eq!(bench.take().iter().find_map(bye), Some(FarewellReason::Shutdown));
}

/// Windows lo guarda en la placa hasta que se cumpla. Si un programa con algo sin guardar impidiera
/// este reinicio, el BIOS se abriría por sorpresa en el siguiente, quizá pedido desde fuera de casa:
/// el PC se quedaría ahí, sin que nadie pudiera entrar.
#[test]
fn el_bios_se_abre_solo_si_el_equipo_se_va_de_verdad() {
    let restart = |bench: &mut Bench| {
        bench.give(can_open_firmware(true));
        bench.ui(UiRequest::RestartToFirmware);
        bench.pass(Duration::from_secs(12));
        let out = bench.take();
        let done = |o: &Output| matches!(o, Output::Power { action: PowerAction::Restart, force: false });
        assert!(out.iter().any(done) && opens_firmware(&out) == 0);
    };
    let mut bench = Bench::new();
    restart(&mut bench);
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    let out = bench.take();
    assert_eq!(opens_firmware(&out), 1);
    let bye =
        |o: &Output| matches!(o, Output::Core(Command::Farewell { reason: FarewellReason::Restart, .. }));
    assert!(out.iter().any(bye), "a los demás se les dice que vuelve");

    // Un programa lo retiene hasta que quien está delante elige reiniciar de todos modos.
    let mut bench = Bench::new();
    restart(&mut bench);
    bench.pass(Duration::from_secs(60));
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    assert_eq!(opens_firmware(&bench.take()), 1);
    // O elige seguir trabajando. Cuando apague al terminar, el PC no puede quedarse en el BIOS la
    // próxima vez que lo encienda desde el celular.
    let mut bench = Bench::new();
    restart(&mut bench);
    bench.pass(Duration::from_secs(120));
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    assert_eq!(opens_firmware(&bench.take()), 0);
    // O alguien pide enseguida un reinicio corriente.
    let mut bench = Bench::viewing(a());
    restart(&mut bench);
    power(&mut bench, PowerAction::Restart);
    bench.pass(Duration::from_secs(12));
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    assert_eq!(opens_firmware(&bench.take()), 0);
    // Que se detenga el servicio no es que se vaya el equipo.
    let mut bench = Bench::new();
    restart(&mut bench);
    bench.give(Input::Leaving(FarewellReason::ServiceStop));
    assert_eq!(opens_firmware(&bench.take()), 0);
}

#[test]
fn un_reinicio_pedido_desde_un_celular_no_abre_el_bios() {
    let mut bench = Bench::viewing(a());
    bench.give(can_open_firmware(true));
    bench.ui(UiRequest::RestartToFirmware);
    bench.pass(Duration::from_secs(4));
    bench.out.clear();
    // Quien está lejos quiere que el PC vuelva.
    assert_eq!(power(&mut bench, PowerAction::Restart), PowerResult::Scheduled);
    bench.pass(Duration::from_secs(12));
    bench.give(Input::Leaving(FarewellReason::Shutdown));
    let out = bench.take();
    assert!(out.iter().any(|o| matches!(o, Output::Power { action: PowerAction::Restart, .. })));
    assert_eq!(opens_firmware(&out), 0);
}

// ---------------------------------------------------------------- Interfaz y ajustes

#[test]
fn el_estado_se_cuenta_solo_cuando_cambia() {
    let mut bench = Bench::viewing(a());
    bench.pass(Duration::from_secs(1));
    bench.out.clear();
    for n in 0..500 {
        bench.agent(FromAgent::Video(frame(n, false)));
        bench.core(Event::Pointer { peer: a(), pointer: PointerState { seq: n, pos: Point::default() } });
    }
    let stats = LinkStats { rtt_us: 4_200, ..LinkStats::default() };
    for _ in 0..20 {
        bench.core(Event::Stats { peer: a(), stats });
        bench.pass(Duration::from_millis(50));
    }
    let states = |bench: &mut Bench| {
        bench.told_ui().into_iter().filter(|event| matches!(event, UiEvent::State(_))).count()
    };
    assert_eq!(states(&mut bench), 1);
    // Y aunque no pare de cambiar, no más de diez por segundo.
    for n in 0..200 {
        let stats = LinkStats { rtt_us: n * 1000, ..LinkStats::default() };
        bench.core(Event::Stats { peer: a(), stats });
        bench.pass(Duration::from_millis(5));
    }
    let count = states(&mut bench);
    assert!((8..=11).contains(&count), "{count} estados en un segundo");
}

/// Una ventana que se abre justo cuando algo cambia y enseguida vuelve atrás no se queda con lo de en medio.
#[test]
fn quien_abre_la_ventana_en_mal_momento_no_se_queda_con_un_estado_viejo() {
    let mut bench = Bench::viewing(a());
    bench.pass(STATE_EVERY * 3);
    // El corte se cuenta en el acto; que volvió, todavía no.
    bench.core(Event::Interrupted { peer: a() });
    bench.core(Event::PathChanged { peer: a(), path: path(PathKind::Local) });
    bench.ui(UiRequest::Subscribe);
    bench.core(Event::Interrupted { peer: a() });
    bench.pass(STATE_EVERY);
    let last = bench.told_ui().into_iter().rev().find_map(|event| match event {
        UiEvent::State(state) => Some(state),
        _ => None,
    });
    assert_eq!(last, Some(bench.hub.state()));
}

#[test]
fn el_celular_sabe_como_esta_el_pc() {
    let mut bench = Bench::new();
    bench.give(Input::Desktop { user_session: true, locked: false });
    bench.connect(a(), Some(view()));
    bench.pass(STATE_EVERY);
    let states = bench.pick(|output| match output {
        Output::Core(Command::SetHostState(state)) => Some(state),
        _ => None,
    });
    let state = states.last().unwrap();
    assert!(state.user_session && state.busy && state.remote_ready && !state.locked);
}

// ---------------------------------------------------------------- Unirse

/// La pantalla de unir está a la vista en la ventana de siempre, y hay otra que no la tiene.
fn joining(cable: bool) -> Bench {
    let mut bench = Bench::new();
    bench.give(Input::Ui(2, UiRequest::Subscribe));
    bench.out.clear();
    bench.ui(UiRequest::BeginPairing { cable });
    let commands = bench.commands();
    assert!(matches!(commands[..], [Command::BeginPairing { cable: asked }] if asked == cable));
    bench
}

fn code(text: &str, ended: Option<PairingError>) -> Event {
    Event::Invite { text: text.into(), ttl: Duration::from_secs(120), ended }
}

/// Un celular demuestra que sabe el secreto. Devuelve lo que se decide.
fn proves(bench: &mut Bench, token: u32) -> Vec<Output> {
    let name = "moto g(60)”\u{202E}".into();
    bench.core(Event::PairingApproval { token, name, kind: DeviceKind::Phone });
    bench.take()
}

/// Lo que la persona contestó en Windows, y lo que se le dice al núcleo.
fn answers(bench: &mut Bench, token: u32, answer: Answer) -> Option<(u32, bool)> {
    bench.give(Input::Answered { token, answer });
    let commands = bench.commands();
    assert!(commands.len() <= 1, "{commands:?}");
    commands.into_iter().next().map(|command| match command {
        Command::ApprovePairing { token, yes } => (token, yes),
        other => panic!("{other:?}"),
    })
}

/// El código lleva un secreto, y se renueva sin que la ventana lo pida.
#[test]
fn unirse_solo_se_le_cuenta_a_la_ventana_que_tiene_la_pantalla() {
    let mut bench = joining(false);
    for text in ["SLIPCAST1:uno", "SLIPCAST1:dos"] {
        bench.core(code(text, None));
        let out = bench.take();
        let [Output::Ui(UI, UiEvent::Invite { text: told, ttl_secs: 120, ended: None })] = &out[..] else {
            panic!("solo a ella, y una vez")
        };
        assert_eq!(told, text);
    }
    bench.core(Event::PairingAsk { name: "moto g(60)".into(), left: 3 });
    let out = bench.take();
    let ask = UiEvent::PairingAsk { name: "moto g(60)".into(), left: 3 };
    assert!(matches!(&out[..], [Output::Ui(UI, event)] if *event == ask));

    // El número solo vale si lo escribe quien tiene la pantalla delante.
    let digits = || UiRequest::PairingNumber { digits: "048291".into() };
    bench.give(Input::Ui(2, digits()));
    bench.give(Input::Ui(2, UiRequest::CancelPairing));
    assert!(bench.commands().is_empty());
    bench.ui(digits());
    assert!(matches!(&bench.commands()[..], [Command::PairingNumber { digits }] if digits == "048291"));

    // Al cerrarla deja de atenderse, y lo que ya venía de camino no se le cuenta a nadie.
    bench.ui(UiRequest::CancelPairing);
    assert!(matches!(bench.commands()[..], [Command::CancelPairing]));
    bench.core(code("SLIPCAST1:tarde", None));
    assert!(!bench.take().iter().any(|output| matches!(output, Output::Ui(..))));
}

/// Con la cámara del celular lleva a descargar la app, y la app lo sigue entendiendo. Por el cable no lo lee ninguna cámara.
#[test]
fn el_codigo_a_la_vista_es_un_enlace_a_la_pagina_de_descarga() {
    for (cable, seen) in
        [(false, "https://descargas.ejemplo.app/#SLIPCAST1:A%20B%25"), (true, "SLIPCAST1:A B%")]
    {
        let mut bench = joining(cable);
        bench.hub.setup.page = Some("https://descargas.ejemplo.app".into());
        bench.core(code("SLIPCAST1:A B%", None));
        let told = bench.told_ui();
        assert!(matches!(&told[..], [UiEvent::Invite { text, .. }] if text == seen), "{told:?}");
    }
}

#[test]
fn quien_se_une_ya_esta_en_la_lista_cuando_se_celebra() {
    let mut bench = joining(false);
    // Acaba de salir otro estado: el siguiente aún no toca.
    bench.give(Input::Desktop { user_session: true, locked: false });
    bench.core(Event::PeerUpdated { peer: record(3), newly_paired: true });
    bench.core(Event::PairingEnded { paired: Some(id(3)), reason: None });
    let out = bench.take();
    let told = |o: &Output| matches!(o, Output::Ui(UI, UiEvent::State(state)) if state.devices.len() == 3);
    let paired = UiEvent::PairingEnded { paired: Some("Celular 3".into()), reason: None };
    let ended = |o: &Output| matches!(o, Output::Ui(UI, event) if *event == paired);
    let (told, ended) = (out.iter().position(told), out.iter().position(ended));
    assert!(told.is_some() && told < ended, "{told:?} {ended:?}");
    let saved = out.iter().find_map(|o| if let Output::Save(saved) = o { Some(saved) } else { None });
    assert_eq!(saved.unwrap().peers.len(), 3);
    // Sin la nube, hasta la próxima ronda parecería que no está, recién llegado.
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::Probe { peer }) if *peer == id(3))));
    // Ya no atiende a nadie más.
    bench.core(code("SLIPCAST1:tarde", None));
    assert!(!bench.take().iter().any(|output| matches!(output, Output::Ui(..))));
}

#[test]
fn nadie_se_une_sin_el_si_de_windows() {
    let mut bench = joining(false);
    let out = proves(&mut bench, 7);
    // El nombre lo escribe el otro equipo, y se cita en la pregunta: va limpio, y en los dos sitios igual.
    let confirm = UiEvent::PairingConfirm { name: "moto g(60)".into() };
    let phone = Newcomer {
        name: "moto g(60)".into(),
        kind: DeviceKind::Phone,
        by_cable: false,
        language: Language::Es,
    };
    let [Output::Ui(UI, told), Output::AskWindows { token: 7, newcomer }] = &out[..] else { panic!() };
    assert_eq!((told, newcomer), (&confirm, &phone));
    // La ventana no puede contestar por la persona: lo que pida no aprueba nada.
    bench.ui(UiRequest::PairingNumber { digits: "000000".into() });
    assert!(!bench.commands().iter().any(|c| matches!(c, Command::ApprovePairing { .. })));

    assert_eq!(answers(&mut bench, 7, Answer::Yes), Some((7, true)));
    assert_eq!(answers(&mut bench, 7, Answer::Yes), None, "una respuesta vale una vez");
}

#[test]
fn cada_no_se_explica() {
    let problem = |bench: &mut Bench, event| {
        bench.core(event);
        match &bench.told_ui()[..] {
            [UiEvent::Invite { ended, .. }] => *ended,
            [UiEvent::PairingEnded { paired: None, reason }] => *reason,
            other => panic!("{other:?}"),
        }
    };
    let declined = || code("SLIPCAST1:otro", Some(PairingError::Declined));

    // La persona dice que no.
    let mut bench = joining(false);
    proves(&mut bench, 1);
    assert_eq!(answers(&mut bench, 1, Answer::No), Some((1, false)));
    assert_eq!(problem(&mut bench, declined()), Some(PairingProblem::Declined));

    // No había a quién preguntar: se rechaza igual, pero no fue decisión de nadie.
    proves(&mut bench, 2);
    assert_eq!(answers(&mut bench, 2, Answer::Nobody), Some((2, false)));
    assert_eq!(problem(&mut bench, declined()), Some(PairingProblem::Unattended));
    // El administrador que la abrió cambió de usuario: a él no le falta serlo, sino volver a su sesión.
    proves(&mut bench, 6);
    assert_eq!(answers(&mut bench, 6, Answer::NotAdmin), Some((6, false)));
    assert_eq!(problem(&mut bench, declined()), Some(PairingProblem::Unattended));
    // Y eso no salpica al siguiente.
    proves(&mut bench, 3);
    answers(&mut bench, 3, Answer::No);
    assert_eq!(problem(&mut bench, declined()), Some(PairingProblem::Declined));

    // Si nadie contesta no se dice nada: el plazo lo lleva el núcleo.
    proves(&mut bench, 4);
    assert_eq!(answers(&mut bench, 4, Answer::Silence), None);
    let expired = code("SLIPCAST1:otro", Some(PairingError::Expired));
    assert_eq!(problem(&mut bench, expired), Some(PairingProblem::Expired));

    for (why, told) in [
        (PairingError::NoAnswer, PairingProblem::NoAnswer),
        (PairingError::WrongDigits, PairingProblem::WrongDigits),
        (PairingError::Reused, PairingProblem::Reused),
    ] {
        assert_eq!(problem(&mut bench, code("SLIPCAST1:otro", Some(why))), Some(told));
    }
    let closed = Event::PairingEnded { paired: None, reason: Some(PairingError::TooManyAttempts) };
    assert_eq!(problem(&mut bench, closed), Some(PairingProblem::TooManyAttempts));

    // Por cable no hay otro código: se cierra.
    let mut bench = joining(true);
    let out = proves(&mut bench, 5);
    assert!(out.iter().any(|o| matches!(o, Output::AskWindows { newcomer, .. } if newcomer.by_cable)));
    answers(&mut bench, 5, Answer::Nobody);
    let closed = Event::PairingEnded { paired: None, reason: Some(PairingError::Declined) };
    assert_eq!(problem(&mut bench, closed), Some(PairingProblem::Unattended));
}

/// El celular se cansó y vino otro. La pregunta por el primero puede seguir en la pantalla: contestarla no
/// decide nada sobre el segundo.
#[test]
fn una_respuesta_atrasada_no_es_para_otro() {
    let mut bench = joining(false);
    proves(&mut bench, 1);
    bench.core(code("SLIPCAST1:otro", Some(PairingError::NoAnswer)));
    assert_eq!(answers(&mut bench, 1, Answer::Yes), None, "ya no se está uniendo nadie");
    proves(&mut bench, 2);
    assert_eq!(answers(&mut bench, 1, Answer::Yes), None);
    assert_eq!(answers(&mut bench, 1, Answer::Nobody), None);
    assert_eq!(answers(&mut bench, 2, Answer::No), Some((2, false)));
    bench.core(code("SLIPCAST1:otro", Some(PairingError::Declined)));
    let told = bench.told_ui();
    assert!(matches!(told[..], [UiEvent::Invite { ended: Some(PairingProblem::Declined), .. }]), "{told:?}");

    // Ni para quien ya cerró la pantalla.
    proves(&mut bench, 3);
    bench.ui(UiRequest::CancelPairing);
    bench.out.clear();
    assert_eq!(answers(&mut bench, 3, Answer::Yes), None);
}

#[test]
fn la_pantalla_de_unir_esta_en_una_sola_ventana() {
    let mut bench = joining(false);
    bench.give(Input::Ui(2, UiRequest::BeginPairing { cable: false }));
    let out = bench.take();
    let lost = UiEvent::PairingEnded { paired: None, reason: None };
    assert!(out.iter().any(|output| matches!(output, Output::Ui(UI, event) if *event == lost)));
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::BeginPairing { cable: false }))));
    bench.core(code("SLIPCAST1:x", None));
    assert!(matches!(&bench.take()[..], [Output::Ui(2, UiEvent::Invite { .. })]));
    // Que se cierre la que la perdió no le quita nada a la otra.
    bench.give(Input::UiGone(UI));
    assert!(bench.commands().is_empty());
    bench.give(Input::UiGone(2));
    assert!(matches!(bench.commands()[..], [Command::CancelPairing]));
}

/// El código no iba a servir: se dice en vez de enseñarlo, y la puerta ni se abre.
#[test]
fn desde_una_cuenta_corriente_no_se_abre_la_puerta() {
    let refused = UiEvent::PairingEnded { paired: None, reason: Some(PairingProblem::NotAdmin) };
    let mut bench = Bench::new();
    bench.give(Input::NotAdmin(UI));
    assert!(matches!(&bench.take()[..], [Output::Ui(UI, event)] if *event == refused));
    // Ni se le quita a la ventana de un administrador.
    let mut bench = joining(false);
    bench.give(Input::NotAdmin(2));
    assert!(matches!(&bench.take()[..], [Output::Ui(2, event)] if *event == refused));
    bench.core(code("SLIPCAST1:x", None));
    assert!(matches!(&bench.take()[..], [Output::Ui(UI, UiEvent::Invite { .. })]));
    // Si era esa misma, no sigue valiendo el de antes.
    bench.give(Input::NotAdmin(UI));
    let out = bench.take();
    assert!(
        matches!(&out[..], [Output::Core(Command::CancelPairing), Output::Ui(UI, event)] if *event == refused)
    );
}

/// La puerta del núcleo no puede quedar abierta sin una pantalla que lo enseñe.
#[test]
fn si_nadie_mira_la_puerta_se_cierra() {
    let events = || {
        [
            code("SLIPCAST1:x", None),
            Event::PairingAsk { name: "x".into(), left: 3 },
            Event::PairingApproval { token: 1, name: "x".into(), kind: DeviceKind::Phone },
        ]
    };
    for event in events() {
        let mut bench = Bench::new();
        bench.core(event);
        let out = bench.take();
        assert!(matches!(out[..], [Output::Core(Command::CancelPairing)]), "y a Windows no se le pide nada");
    }
}

// ---------------------------------------------------------------- Dispositivos y ajustes

#[test]
fn el_nombre_que_pone_el_usuario_manda() {
    let mut bench = Bench::new();
    bench.ui(UiRequest::Rename { id: a(), name: "  El de\u{7} Ana  ".into() });
    // El celular vuelve a presentarse con el suyo.
    bench.core(Event::PeerUpdated { peer: record(1), newly_paired: false });
    assert_eq!(bench.hub.name_of(a()), "El de Ana");
    bench.ui(UiRequest::Rename { id: a(), name: "  ".into() });
    assert_eq!(bench.hub.name_of(a()), "Celular 1");
}

#[test]
fn olvidar_corta_y_borra() {
    let mut bench = Bench::viewing(a());
    bench.ui(UiRequest::Forget { id: a() });
    let out = bench.take();
    assert!(out.iter().any(|output| matches!(output, Output::Core(Command::Forget { .. }))));
    assert!(out.iter().any(|output| matches!(output, Output::Agent(ToAgent::Stop))));
    assert!(out.iter().any(|output| matches!(output, Output::Save(saved) if saved.peers.len() == 1)));
    // Lo que llegue tarde ya no cuenta.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Forgotten });
    bench.core(Event::Input { peer: a(), events: press() });
    assert!(bench.agent_orders().is_empty());
}

#[test]
fn cortar_desde_el_pc_no_deja_volver_sola_a_la_imagen() {
    let mut bench = Bench::viewing(a());
    bench.ui(UiRequest::EndSession { id: a() });
    let out = bench.take();
    assert!(out.iter().any(|output| matches!(output, Output::Core(Command::Disconnect { .. }))));
    assert!(out.iter().any(|output| matches!(output, Output::Agent(ToAgent::Stop))));

    // Si el PC también lo está viendo, solo se le quita la imagen.
    let mut bench = Bench::viewing(a());
    open(&mut bench, a());
    bench.out.clear();
    bench.ui(UiRequest::EndSession { id: a() });
    assert!(!bench.commands().iter().any(|c| matches!(c, Command::Disconnect { .. })));
    assert!(!bench.hub.shows(a()));
}

#[test]
fn los_ajustes_se_aplican_y_se_comprueban() {
    let mut bench = Bench::viewing(a());
    let settings = Settings { lan_only: true, share_audio: false, max_fps: 60, ..Settings::default() };
    bench.ui(UiRequest::SetSettings(settings));
    let out = bench.take();
    assert!(out.iter().any(|o| matches!(o, Output::Save(_))));
    assert!(out.iter().any(|o| matches!(o, Output::Core(Command::SetLanOnly(true)))));
    assert!(!out.iter().any(|o| matches!(o, Output::Core(Command::SetCloudUrl(_)))), "eso no cambió");
    assert!(out.iter().any(|o| matches!(o, Output::Agent(ToAgent::SetAudio(false)))));
    assert!(out.iter().any(|o| matches!(o, Output::Agent(ToAgent::Start(params)) if params.fps == 60)));
}

#[test]
fn el_punto_de_encuentro_se_elige_en_la_ventana() {
    let mut bench = Bench::new();
    let change = |bench: &mut Bench, change: &dyn Fn(&mut Settings)| {
        // Lo que hace la página: devolver enteros los ajustes que recibió.
        let mut settings = bench.state().settings;
        change(&mut settings);
        bench.out.clear();
        bench.ui(UiRequest::SetSettings(settings));
        let (mut kept, mut given, mut errors) = (None, None, 0);
        for output in bench.take() {
            match output {
                Output::Save(saved) => kept = Some((saved.settings.cloud, saved.settings.cloud_url)),
                Output::Core(Command::SetCloudUrl(url)) => given = Some(url),
                Output::Ui(UI, UiEvent::Error { .. }) => errors += 1,
                _ => {}
            }
        }
        (kept, given, errors)
    };
    let own = |url: &'static str| {
        move |settings: &mut Settings| {
            (settings.cloud, settings.cloud_url) = (CloudChoice::Own, Some(url.into()));
        }
    };
    let mine = Some("https://el-mio.workers.dev".to_owned());

    let changed = change(&mut bench, &|settings| settings.allow_control = false);
    assert_eq!(changed, (Some((CloudChoice::Slipcast, None)), None, 0), "el núcleo ya tiene la buena");
    for wrong in ["http://sin-cifrar.dev", "https://el-mio.workers.dev/ruta"] {
        assert_eq!(change(&mut bench, &own(wrong)), (None, None, 1), "se queda la que había");
    }
    let changed = change(&mut bench, &own(" https://el-mio.workers.dev "));
    assert_eq!(changed, (Some((CloudChoice::Own, mine.clone())), Some(mine.clone()), 0));
    assert_eq!(bench.state().settings.cloud_url, mine);
    // Dejar el campo vacío vuelve al de Slipcast.
    let changed = change(&mut bench, &|settings| {
        (settings.cloud, settings.cloud_url) = (CloudChoice::Slipcast, None);
    });
    let official = Some("https://encuentro.ejemplo.app".into());
    assert_eq!(changed, (Some((CloudChoice::Slipcast, None)), Some(official), 0));
}

#[test]
fn la_ventana_sabe_que_el_punto_de_encuentro_no_deja_entrar() {
    let mut bench = Bench::new();
    let refused = |why| Event::CloudRefused { group: id(9), why };
    let online = |online| Event::Cloud { online, members: Vec::new() };
    for (why, shown) in [
        (Why::Closed, Some(CloudRefusal::Closed)),
        (Why::Busy, Some(CloudRefusal::Closed)),
        (Why::Blocked, Some(CloudRefusal::Blocked)),
        // Se arreglan solos, y la persona no puede hacer nada.
        (Why::Limit, None),
        (Why::Clock, None),
        (Why::Auth, None),
    ] {
        bench.core(refused(why));
        assert_eq!(bench.state().cloud_refused, shown, "{why:?}");
        bench.core(online(false));
        assert_eq!(bench.state().cloud_refused, shown, "sigue sin dejar entrar");
        bench.core(online(true));
        assert_eq!(bench.state().cloud_refused, None, "ya entró");
    }
    // Con otro punto de encuentro, o sin salir de casa, lo que dijera el de antes no cuenta.
    for change in [
        Settings { lan_only: true, ..Settings::default() },
        Settings {
            cloud: CloudChoice::Own,
            cloud_url: Some("https://el-mio.dev".into()),
            ..Settings::default()
        },
    ] {
        bench.core(refused(Why::Closed));
        bench.ui(UiRequest::SetSettings(change));
        assert_eq!(bench.state().cloud_refused, None);
    }
}

// ---------------------------------------------------------------- No dormirse solo

fn stays_awake(bench: &mut Bench) -> Vec<bool> {
    bench.pick(|output| match output {
        Output::StayAwake(yes) => Some(yes),
        _ => None,
    })
}

#[test]
fn se_mantiene_disponible_solo_si_se_pidio_y_esta_enchufado() {
    let mut bench = Bench::new();
    let keep = |bench: &mut Bench, keep_available| {
        bench.ui(UiRequest::SetSettings(Settings { keep_available, ..Settings::default() }));
    };
    bench.give(Input::Mains(true));
    assert_eq!(stays_awake(&mut bench), [false; 0], "nadie lo pidió");
    keep(&mut bench, true);
    assert_eq!(stays_awake(&mut bench), [true]);
    bench.give(Input::Mains(true));
    bench.ui(UiRequest::Subscribe);
    assert_eq!(stays_awake(&mut bench), [false; 0], "ya está pedido");
    bench.give(Input::Mains(false));
    bench.give(Input::Mains(true));
    assert_eq!(stays_awake(&mut bench), [false, true]);

    // Windows olvida la petición cuando alguien lo suspende a mano: al despertar se hace otra vez.
    bench.give(Input::Awake);
    assert_eq!(stays_awake(&mut bench), [true]);
    // Con la suspensión moderna quizá ni avise: se nota en que el tiempo dio un salto.
    bench.now += Duration::from_secs(3600);
    bench.hub.review(bench.now);
    bench.out.extend(bench.hub.take_outputs());
    assert_eq!(stays_awake(&mut bench), [true]);

    keep(&mut bench, false);
    assert_eq!(stays_awake(&mut bench), [false]);
    bench.give(Input::Awake);
    assert_eq!(stays_awake(&mut bench), [false; 0]);

    // El ajuste guardado vale desde el arranque.
    let mut before = saved();
    before.settings.keep_available = true;
    let mut bench = Bench::bare(before);
    bench.give(Input::Mains(true));
    assert_eq!(stays_awake(&mut bench), [true]);
}

#[test]
fn al_despertar_se_revisa_la_red() {
    let mut bench = Bench::new();
    bench.give(Input::Awake);
    assert!(bench.commands().iter().any(|command| matches!(command, Command::NetworkChanged)));
}

fn rows(bench: &mut Bench) -> Vec<(String, String)> {
    bench.out.clear();
    bench.ui(UiRequest::Diagnostics);
    match bench.told_ui().pop() {
        Some(UiEvent::Diagnostics(Diagnostics { lines, .. })) => lines,
        other => panic!("{other:?}"),
    }
}

fn row(bench: &mut Bench, name: &str) -> Option<String> {
    rows(bench).into_iter().find(|(found, _)| found == name).map(|(_, value)| value)
}

#[test]
fn el_diagnostico_no_cuenta_nada_privado() {
    let mut bench = Bench::viewing(a());
    bench.core(Event::PortMapping { external: Some("203.0.113.9:47820".parse().unwrap()), error: None });
    bench.says(a(), CtlMsg::Clipboard { text: "contraseña".into() });
    bench.core(Event::Stats { peer: a(), stats: LinkStats::default() });
    let text = format!("{:?}", rows(&mut bench));
    assert!(text.contains("Puerto en el router") && text.contains("Celular 1"));
    assert!(!text.contains("203.0.113") && !text.contains("contraseña"));
}

#[test]
fn el_diagnostico_dice_si_este_pc_puede_mostrar_su_pantalla() {
    let shows = |bench: &mut Bench| row(bench, "Puede mostrar su pantalla").unwrap();
    assert_eq!(shows(&mut Bench::bare(saved())), "todavía no se sabe");
    let mut bench = Bench::viewing(a());
    assert_eq!(shows(&mut bench), "sí, HEVC y H.264 hasta 240 cuadros por segundo");
    bench.agent(FromAgent::Ability(modest()));
    assert_eq!(shows(&mut bench), "sí, H.264 hasta 60 cuadros por segundo");
    bench.blind(9);
    assert_eq!(shows(&mut bench), "la última vez no llegó la imagen: una avería");
    bench.agent(no_picture(NoPicture::MissingComponent, "falta mfplat.dll"));
    assert_eq!(shows(&mut bench), "no: a este Windows le falta la pieza que codifica video");
}

#[test]
fn el_diagnostico_dice_por_donde_va_el_video() {
    let mut bench = Bench::new();
    assert_eq!(row(&mut bench, "Tarjeta gráfica").as_deref(), Some("NVIDIA GeForce RTX"));
    assert_eq!(row(&mut bench, "Controlador de video").as_deref(), Some("32.0.15.9000"));
    assert_eq!(row(&mut bench, "Codificador en uso").as_deref(), Some("HEVC, directo de NVIDIA"));
    assert_eq!(row(&mut bench, "Codificadores descartados"), None);
    bench.connect(a(), Some(view()));
    for _ in 0..2 {
        bench.falls();
        bench.ready();
    }
    bench.agent(FromAgent::Ability(able(Via::Vendor, Codec::H264)));
    bench.agent(failure("0x80004005"));
    assert_eq!(row(&mut bench, "Codificadores descartados").as_deref(), Some("nvenc:hevc"));
    let using = row(&mut bench, "Codificador en uso");
    assert_eq!(using.as_deref(), Some("H.264, de la tarjeta a través de Windows"));
    assert_eq!(row(&mut bench, "Último fallo del video").as_deref(), Some("0x80004005"));
    // Quien miraba ya se fue, y lo que pasó sigue haciendo falta para entenderlo.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    assert!(row(&mut bench, "Último fallo del video").is_some());
}

#[test]
fn el_diagnostico_dice_como_esta_la_conexion_y_el_encendido() {
    let mut bench = Bench::new();
    assert_eq!(row(&mut bench, "Windows").as_deref(), Some("10.0.26200.7462 (Professional)"));
    bench.core(Event::Listening { port: 47820 });
    assert_eq!(row(&mut bench, "Puerto").as_deref(), Some("UDP 47820"));
    bench.core(Event::Listening { port: 47822 });
    let taken = "UDP 47822; el habitual, 47820, lo tiene otro programa";
    assert_eq!(row(&mut bench, "Puerto").as_deref(), Some(taken));

    let cloud = |bench: &mut Bench| row(bench, "Punto de encuentro").unwrap();
    assert_eq!(cloud(&mut bench), "sin conexión");
    bench.core(Event::CloudRefused { group: id(9), why: Why::Closed });
    assert_eq!(cloud(&mut bench), "no admite más conexiones por ahora");
    bench.core(Event::Cloud { online: true, members: Vec::new() });
    assert_eq!(cloud(&mut bench), "conectado");
    let own = Settings {
        cloud: CloudChoice::Own,
        cloud_url: Some("https://el-mio.dev".into()),
        ..Settings::default()
    };
    bench.ui(UiRequest::SetSettings(own));
    assert_eq!(cloud(&mut bench), "conectado, a uno propio");
    bench.ui(UiRequest::SetSettings(Settings { lan_only: true, ..Settings::default() }));
    assert_eq!(cloud(&mut bench), "solo se usa la red local");

    let wake = |after_s, modern, battery| {
        Input::Wake(WakeStatus {
            adapter: Some("Realtek PCIe GbE".into()),
            wired: true,
            model: "PRIME B450M-A II".into(),
            sleep: SleepPlan { after_s, modern, battery },
            ..WakeStatus::default()
        })
    };
    bench.give(wake(Some(900), false, false));
    assert_eq!(row(&mut bench, "Equipo").as_deref(), Some("PRIME B450M-A II"));
    assert_eq!(row(&mut bench, "Tarjeta de red").as_deref(), Some("Realtek PCIe GbE, por cable"));
    assert_eq!(row(&mut bench, "Se enciende estando apagado").as_deref(), Some("no se sabe"));
    assert_eq!(row(&mut bench, "Se duerme solo").as_deref(), Some("tras 15 minutos sin usarlo"));
    assert_eq!(row(&mut bench, "Tiene batería").as_deref(), Some("no"));
    bench.give(wake(Some(300), true, true));
    let modern = "tras 5 minutos sin usarlo, con suspensión moderna";
    assert_eq!(row(&mut bench, "Se duerme solo").as_deref(), Some(modern));
    assert_eq!(row(&mut bench, "Tiene batería").as_deref(), Some("sí"));
    bench.give(wake(None, true, true));
    assert_eq!(row(&mut bench, "Se duerme solo").as_deref(), Some("no"));
    let stay = |bench: &mut Bench| row(bench, "Mantenerlo disponible").unwrap();
    assert_eq!(stay(&mut bench), "no");
    bench.ui(UiRequest::SetSettings(Settings { keep_available: true, ..Settings::default() }));
    assert_eq!(stay(&mut bench), "sí, pero no está enchufado");
    bench.give(Input::Mains(true));
    assert_eq!(stay(&mut bench), "sí");
}

#[test]
fn el_diagnostico_dice_como_esta_cada_dispositivo() {
    let mut bench = Bench::new();
    let phone = |bench: &mut Bench| row(bench, "Celular 1").unwrap();
    assert_eq!(phone(&mut bench), "sin conexión");
    bench.connect(a(), None);
    assert_eq!(phone(&mut bench), "red local");
    let state = Some(host_of("0.3.9"));
    bench.core(Event::Presence { peer: a(), reachable: Reachability::Local, state });
    assert_eq!(phone(&mut bench), "red local, Slipcast 0.3.9");
    bench.core(Event::Interrupted { peer: a() });
    assert_eq!(phone(&mut bench), "se cortó y está volviendo, Slipcast 0.3.9");
}

/// Quien fuerce algo para probar tiene que poder ver que sigue forzado.
#[test]
fn el_diagnostico_dice_si_hay_ajustes_de_desarrollo() {
    assert_eq!(row(&mut Bench::new(), "Ajustes de desarrollo"), None);
    let mut bench = Bench::bare(saved());
    bench.hub.setup.development = Some("codificador windows".into());
    assert_eq!(row(&mut bench, "Ajustes de desarrollo").as_deref(), Some("codificador windows"));
}

#[test]
fn probar_el_video_contesta_ya_y_al_terminar() {
    let mut bench = Bench::new();
    bench.give(Input::Ui(2, UiRequest::Subscribe));
    assert_eq!(row(&mut bench, "Prueba de video"), None, "nadie la ha pedido");
    let shown = |out: &[Output]| {
        let row = |lines: &[(String, String)]| {
            lines
                .iter()
                .filter(|(name, _)| name == "Prueba de video")
                .map(|(_, v)| v.clone())
                .collect::<Vec<_>>()
        };
        let told = |output: &Output| match output {
            Output::Ui(ui, UiEvent::Diagnostics(told)) => Some((*ui, row(&told.lines))),
            _ => None,
        };
        out.iter().filter_map(told).collect::<Vec<_>>()
    };
    let launched = |out: &[Output]| out.iter().filter(|output| matches!(output, Output::TestVideo)).count();
    let running = || vec!["en marcha".to_owned()];

    bench.ui(UiRequest::TestVideo);
    let out = bench.take();
    assert_eq!((launched(&out), shown(&out)), (1, vec![(UI, running())]));
    // Pulsarlo otra vez, o desde otra ventana, no lanza otra.
    bench.ui(UiRequest::TestVideo);
    bench.give(Input::Ui(2, UiRequest::TestVideo));
    let out = bench.take();
    assert_eq!((launched(&out), shown(&out)), (0, vec![(UI, running()), (2, running())]));

    bench.give(Input::VideoTested(vec![Note::Unable(both("no llegó a empezar", "it didn't start"))]));
    let result = || vec!["no llegó a empezar".to_owned()];
    assert_eq!(shown(&bench.take()), [(UI, result()), (2, result())]);
    assert_eq!(row(&mut bench, "Prueba de video"), result().pop(), "se queda a la vista");
    bench.ui(UiRequest::TestVideo);
    let out = bench.take();
    assert_eq!((launched(&out), shown(&out)), (1, vec![(UI, running())]), "la de antes ya no cuenta");
}

#[test]
fn el_informe_sabe_que_nombres_tiene_que_quitar() {
    let mut before = saved();
    before.peers[1].kind = DeviceKind::Watcher;
    before.names.insert(a(), "El de Ana".into());
    let mut bench = Bench::bare(before);
    bench.ui(UiRequest::Report { window: "lo de la ventana".into() });
    let asked = bench.pick(|output| match output {
        Output::Report { ui, lines, names, window, .. } => Some((ui, lines, names, window)),
        _ => None,
    });
    let [(UI, lines, names, window)] = &asked[..] else { panic!("{asked:?}") };
    assert_eq!(window, "lo de la ventana");
    assert!(lines.iter().any(|(name, _)| name == "Versión"));
    let names: Vec<_> = names.iter().map(|(name, other)| (name.as_str(), other.as_str())).collect();
    for expected in [
        ("PC", "Este PC"),
        ("Celular 1", "Celular 1"),
        ("El de Ana", "Celular 1"),
        ("Celular 2", "Ayudante 1"),
    ] {
        assert!(names.contains(&expected), "{expected:?} en {names:?}");
    }

    // Solo lo recibe quien lo pidió.
    bench.give(Input::Reported { ui: 7, text: "limpio".into() });
    let out = bench.take();
    assert!(matches!(&out[..], [Output::Ui(7, UiEvent::Report { text })] if text == "limpio"));
}

#[test]
fn la_ventana_sabe_por_que_no_se_abrio_el_puerto() {
    let mut bench = Bench::new();
    bench.core(Event::PortMapping { external: None, error: Some(PortProblem::Shared) });
    let state = bench.state();
    assert_eq!((state.port_open, state.port_problem), (Some(false), Some(PortProblem::Shared)));
}

/// Solo cuenta como que falta lo que Windows dice que falta.
#[test]
fn lo_que_windows_no_sabe_no_impide_despertar_el_pc() {
    use mirror_proto::ipc::Answer::{No, Unknown, Yes};
    let mut bench = Bench::new();
    let mac = [2, 0, 0, 0, 0, 1];
    for (wired, armed, from_shutdown, ready, macs) in [
        (true, Yes, Yes, true, 1),
        (true, Unknown, Unknown, true, 1),
        (true, Yes, No, false, 1),
        (true, No, Yes, false, 1),
        // Por Wi-Fi casi ningún PC despierta: sin dirección, el celular no ofrece «Despertar».
        (false, Unknown, Unknown, false, 0),
        (false, No, Unknown, false, 0),
        (false, Yes, Unknown, false, 1),
    ] {
        let wake = WakeStatus {
            armed,
            from_shutdown,
            wired,
            mac: Some(mac),
            fast_startup_off: true,
            ..WakeStatus::default()
        };
        bench.give(Input::Wake(wake));
        let state = bench.hub.host_state();
        assert_eq!(
            (state.wake_ready, state.macs.len()),
            (ready, macs),
            "{wired} {armed:?} {from_shutdown:?}"
        );
    }
}

// ---------------------------------------------------------------- Las versiones nuevas

/// Con la versión nueva ya bajada, `begin` empieza a usar Slipcast y `end` lo deja.
fn waits(by: Option<&str>, begin: impl Fn(&mut Bench), end: impl Fn(&mut Bench)) {
    for cancelled in [false, true] {
        let mut bench = Bench::offered();
        begin(&mut bench);
        bench.install();
        assert_eq!(bench.update_step(), UpdateStep::Waiting { by: by.map(str::to_owned) });
        bench.pass(Duration::from_secs(3));
        assert!(bench.changes().is_none(), "con alguien usándolo no se toca nada");
        if cancelled {
            bench.ui(UiRequest::Update(UpdateOrder::Cancel));
        }
        end(&mut bench);
        assert_eq!(bench.changes().is_none(), cancelled, "una sola pulsación, o ninguna");
        let expected = if cancelled { UpdateStep::Available } else { UpdateStep::Installing };
        assert_eq!(bench.update_step(), expected);
    }
}

fn hangs_up(bench: &mut Bench) {
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
}

#[test]
fn no_se_cambia_de_version_mientras_un_celular_ve_el_pc() {
    waits(Some("Celular 1"), |bench| bench.connect(a(), Some(view())), hangs_up);
    // Tampoco mientras entra, ni si se cortó y está volviendo.
    waits(Some("Celular 1"), |bench| bench.call(a(), Some(view())), hangs_up);
    let cut = |bench: &mut Bench| {
        bench.connect(a(), Some(view()));
        bench.core(Event::Interrupted { peer: a() });
    };
    waits(Some("Celular 1"), cut, hangs_up);
    // Ni con la sesión abierta sin mirar nada, como el que viene por la app.
    waits(Some("Celular 1"), |bench| bench.connect(a(), None), hangs_up);
}

#[test]
fn no_se_cambia_de_version_mientras_se_ve_un_celular() {
    let begin = |bench: &mut Bench| {
        open(bench, a());
        bench.connect(a(), None);
        bench.core(phone_frame(a(), 1, true, None));
    };
    let end = |bench: &mut Bench| {
        bench.ui(UiRequest::ClosePhone { id: a() });
        hangs_up(bench);
    };
    waits(Some("Celular 1"), begin, end);
    // También mientras se le llama.
    waits(Some("Celular 1"), |bench| open(bench, a()), end);
}

#[test]
fn no_se_cambia_de_version_mientras_se_envia_un_archivo() {
    let begin = |bench: &mut Bench| bench.ui(UiRequest::SendFile { id: b(), path: "x".into() });
    let end = |bench: &mut Bench| {
        bench.give(Input::File { transfer: 1, news: News::failed(&std::io::ErrorKind::NotFound.into()) });
    };
    waits(Some("Celular 2"), begin, end);
}

#[test]
fn no_se_cambia_de_version_mientras_alguien_se_une() {
    let begin = |bench: &mut Bench| bench.ui(UiRequest::BeginPairing { cable: false });
    waits(None, begin, |bench| bench.ui(UiRequest::CancelPairing));
}

#[test]
fn no_se_cambia_de_version_durante_una_cuenta_atras() {
    let begin = |bench: &mut Bench| {
        assert_eq!(power(bench, PowerAction::Restart), PowerResult::Scheduled);
    };
    waits(None, begin, |bench| bench.ui(UiRequest::CancelPower));
    // Si nadie la cancela, el equipo se va: el cambio se quedaría a la mitad.
    let mut bench = Bench::offered();
    begin(&mut bench);
    bench.install();
    bench.pass(Duration::from_secs(120));
    assert!(bench.changes().is_none());
    // Algo lo retuvo y al final no se fue.
    bench.pass(DECISION_LIFE);
    assert!(bench.changes().is_some());
}

/// Al dormirse, los celulares se despiden: parece que quedó libre justo cuando ya no da tiempo.
#[test]
fn no_se_cambia_de_version_mientras_el_pc_se_duerme() {
    let mut bench = Bench::offered();
    bench.connect(a(), Some(view()));
    bench.install();
    bench.give(Input::Leaving(FarewellReason::Suspend));
    hangs_up(&mut bench);
    bench.pass(Duration::from_secs(1));
    assert!(bench.changes().is_none());
    // Despierta por la mañana. El reloj contó la noche entera.
    bench.now += Duration::from_secs(8 * 3600);
    bench.give(Input::Awake);
    assert!(bench.changes().is_some());
}

#[test]
fn no_se_cambia_de_version_mientras_se_prueba_el_video() {
    let end = |bench: &mut Bench| bench.give(Input::VideoTested(Vec::new()));
    waits(None, |bench| bench.ui(UiRequest::TestVideo), end);
}

/// La nueva tiene que seguir siendo este PC, con sus dispositivos y su agente.
#[test]
fn al_cambiar_se_anota_con_que_comparar_la_nueva() {
    let mut bench = Bench::offered();
    bench.install();
    let change = bench.changes().unwrap();
    assert_eq!((change.from.as_str(), change.to.as_str()), ("0.4.0", "0.5.0"));
    assert_eq!((change.id, change.peers, change.agent), (id(9).to_string(), 2, true));
    // Sin agente no se le puede pedir que lo tenga.
    let mut bench = Bench::offered();
    bench.give(Input::AgentGone { by_itself: false });
    bench.install();
    assert!(!bench.changes().unwrap().agent);
}

#[test]
fn la_ventana_ve_como_va_lo_de_la_version_nueva() {
    let steps = |bench: &mut Bench| -> Vec<UpdateStep> {
        let told = bench.told_ui().into_iter();
        told.filter_map(|event| if let UiEvent::Update(state) = event { Some(state.step) } else { None })
            .collect()
    };
    let mut bench = Bench::offered();
    bench.ui(UiRequest::Subscribe);
    assert_eq!(steps(&mut bench), [UpdateStep::Available], "al suscribirse");
    bench.pass(Duration::from_secs(10));
    assert_eq!(steps(&mut bench), [], "nada cambió");
    bench.ui(UiRequest::Update(UpdateOrder::Install));
    bench.updates(updates::News::Progress(3));
    let total = b"paquete".len() as u64;
    let expected = [0, 3].map(|done| UpdateStep::Downloading { done, total });
    let told = steps(&mut bench);
    assert_eq!(told, expected);

    // El servicio de la consola no sabe cambiar de versión, y pedírselo no hace nada.
    let mut bench = Bench::new();
    bench.ui(UiRequest::Subscribe);
    assert_eq!(steps(&mut bench), [UpdateStep::Unknown]);
    bench.ui(UiRequest::Update(UpdateOrder::Check));
    assert_eq!(steps(&mut bench), []);
}

/// Con «Usar solo la red de casa», o si no quiere avisos, no se sale a internet a preguntar.
#[test]
fn solo_se_pregunta_por_versiones_a_quien_lo_acepta() {
    for (settings, asks) in [
        (Settings::default(), true),
        (Settings { lan_only: true, ..Settings::default() }, false),
        (Settings { notify_updates: false, ..Settings::default() }, false),
    ] {
        let mut bench = Bench::installed(Remembered::default());
        bench.ui(UiRequest::SetSettings(settings.clone()));
        bench.pass(Duration::from_secs(3 * 3600));
        assert_eq!(bench.jobs().iter().any(|job| matches!(job, Job::Ask { .. })), asks, "{settings:?}");
    }
}

fn on_trial() -> Remembered {
    let change = VersionChange {
        from: "0.3.9".into(),
        to: "0.4.0".into(),
        agent: true,
        trial: true,
        ..VersionChange::default()
    };
    // Ya preguntó hoy: que nada se cruce con lo que mire cada prueba.
    Remembered { change: Some(change), asked_ms: Some(unix_ms()), ..Remembered::default() }
}

/// El agente no se cierra: lo reinicia el servicio, y eso no dice nada de la versión.
#[test]
fn con_el_monitor_apagado_media_hora_no_se_vuelve_atras() {
    let mut bench = Bench::installed(on_trial());
    bench.connect(a(), Some(view()));
    bench.agent(no_picture(NoPicture::NoScreen, "no hay ninguna pantalla encendida"));
    let restarts = bench.blind(1800);
    assert!(restarts >= 5, "la prueba no aprieta: {restarts} reinicios");
    assert!(!bench.goes_back());

    // Con cinco caídas de verdad, sí.
    for _ in 0..5 {
        bench.falls();
        bench.ready();
    }
    assert!(!bench.goes_back());
    bench.blind(61);
    assert!(bench.goes_back());
}

/// Cambiar de usuario o cerrar la sesión de Windows también se lleva al agente. Mientras se cierra, además, los que
/// lo relevan se cierran en cuanto arrancan.
#[test]
fn cambiar_de_sesion_no_cuenta_como_caerse() {
    let mut bench = Bench::installed(on_trial());
    for _ in 0..20 {
        bench.give(Input::AgentGone { by_itself: false });
        bench.ready();
    }
    bench.blind(61);
    assert!(!bench.goes_back());
    (0..9).for_each(|_| bench.falls());
    bench.agent(FromAgent::Ready { pid: 2, session: 2, monitors: Vec::new() });
    bench.blind(61);
    assert!(!bench.goes_back());
}

/// Quien puso esta versión espera a que lo diga ella misma, y con todo lo que había.
#[test]
fn la_version_recien_puesta_cuenta_como_esta() {
    let terms = Terms { version: "0.4.0".into(), build: 26_200, keys: Vec::new(), base: None, forced: None };
    let updates = Updates::new(terms, on_trial(), Instant::now(), unix_ms());
    let mut bench = Bench::with_updates(saved(), Some(updates));
    let told = |bench: &mut Bench| {
        bench.jobs().into_iter().rev().find_map(|job| match job {
            Job::Tell(life) => Some(life),
            _ => None,
        })
    };
    bench.give(Input::NetworkChanged);
    let first = told(&mut bench).unwrap();
    assert_eq!((first.version.as_str(), first.id), ("0.4.0", id(9).to_string()));
    assert_eq!((first.peers, first.port, first.agent), (2, false, false));
    bench.core(Event::Listening { port: 47_820 });
    assert!(told(&mut bench).unwrap().port);
    bench.ready();
    assert!(told(&mut bench).unwrap().agent);
    // Y Diagnóstico dice que está a prueba.
    assert!(bench.hub.diagnostics(Language::Es).iter().any(|(name, _)| name == "Versión a prueba"));
}

/// El celular vio que este PC lleva una mayor.
#[test]
fn un_celular_puede_llevarse_la_app_de_este_pc() {
    let mut bench = Bench::new();
    bench.connect(a(), None);
    bench.out.clear();
    bench.core(Event::Bulk { peer: a(), msg: BulkMsg::WantApp });
    let opened = bench.pick(|output| match output {
        Output::OpenApp { transfer } => Some(transfer),
        _ => None,
    });
    let [transfer] = opened[..] else { panic!("{opened:?}") };
    bench.give(Input::File { transfer, news: News::Opened { size: 9 } });
    let offered = bench.commands().into_iter().find_map(|command| match command {
        Command::Bulk { peer, msg: BulkMsg::OfferApp { version, size, .. } } => Some((peer, version, size)),
        _ => None,
    });
    assert_eq!(offered, Some((a(), "0.4.0".into(), 9)));
    // Si se va a medias, aquí nadie envió nada que haya que contar.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Lost });
    assert!(!bench
        .told_ui()
        .iter()
        .any(|event| matches!(event, UiEvent::Error { .. } | UiEvent::FileProgress { .. })));
}

/// Nada de lo que llegue, en ningún orden, puede provocar un pánico ni dejar al hilo
/// despertando sin parar.
#[test]
fn cualquier_orden_de_avisos_se_aguanta() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move |limit: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % limit
    };
    let mut bench = Bench::installed(on_trial());
    let notice = published::notice(7, unix_ms(), vec![published::release("0.5.0", b"paquete")]);
    let notice = published::sign(&notice, 1);
    let orders = [
        UpdateOrder::Check,
        UpdateOrder::Install,
        UpdateOrder::Cancel,
        UpdateOrder::Later,
        UpdateOrder::Told,
    ];
    for _ in 0..30_000 {
        let peer = id(1 + random(3) as u8);
        let number = random(5) as u32;
        let kind = [PathKind::Local, PathKind::Direct, PathKind::Relay][random(3) as usize];
        let request = ViewRequest { max_fps: random(256) as u8, max_width: random(4000) as u16, ..view() };
        let reasons = [DisconnectReason::Lost, DisconnectReason::Remote, DisconnectReason::Local];
        let problem = [PairingError::Declined, PairingError::NoAnswer][random(2) as usize];
        let gift = PHONE_TRANSFER | number;
        let input = match random(67) {
            0 => {
                let want = SessionWant { view_pc: random(2) == 0, view_phone: random(2) == 0 };
                Input::Core(Event::Connecting { peer, want, view: Some(request), asked: random(2) == 0 })
            }
            1 | 2 => Input::Core(Event::Connected { peer, path: path(kind) }),
            3 => Input::Core(Event::PathChanged { peer, path: path(kind) }),
            4 => Input::Core(Event::Interrupted { peer }),
            5 => Input::Core(Event::Disconnected { peer, reason: reasons[random(3) as usize] }),
            6 => Input::Core(Event::Ctl { peer, msg: CtlMsg::StartView(request) }),
            7 => Input::Core(Event::Ctl { peer, msg: CtlMsg::StopView { stream: StreamKind::PcScreen } }),
            8 => Input::Core(Event::BitrateTarget { peer, bps: random(u64::from(u32::MAX)) as u32 }),
            9 => Input::Core(phone_frame(peer, number, random(4) == 0, None)),
            10 => Input::Core(Event::Input { peer, events: press() }),
            11 => Input::Core(Event::Bulk { peer, msg: BulkMsg::Accept { id: number } }),
            12 => {
                Input::Core(Event::Bulk { peer, msg: BulkMsg::Progress { id: number, received: random(9) } })
            }
            13 => Input::Core(Event::PeerGone { peer, via: None }),
            14 => Input::Core(Event::PeerUpdated {
                peer: record(1 + random(3) as u8),
                newly_paired: random(9) == 0,
            }),
            15 => Input::Core(Event::Ctl {
                peer,
                msg: CtlMsg::Power { action: PowerAction::Lock, force: true },
            }),
            16 => Input::Core(Event::Ctl { peer, msg: CtlMsg::CancelPower }),
            17 => Input::AgentGone { by_itself: random(2) == 0 },
            18 | 19 => Input::Agent(FromAgent::Ready { pid: 1, session: 1, monitors: Vec::new() }),
            20 => Input::Agent(failure("avería")),
            21 => Input::Agent(FromAgent::Video(frame(number, false))),
            22 => Input::Ui(number, UiRequest::Subscribe),
            23 => Input::UiGone(number),
            24 => Input::Ui(number, UiRequest::OpenPhone { id: peer, view: request }),
            25 => Input::Ui(number, UiRequest::ClosePhone { id: peer }),
            26 => Input::Ui(number, UiRequest::SendFile { id: peer, path: "x".into() }),
            27 => Input::File { transfer: number, news: News::Opened { size: random(3) * 99_999 } },
            28 => Input::Ui(number, UiRequest::EndSession { id: peer }),
            29 => can_open_firmware(random(2) == 0),
            30 => Input::Ui(number, UiRequest::RestartToFirmware),
            31 => Input::Ui(number, UiRequest::BeginPairing { cable: random(2) == 0 }),
            32 => Input::Ui(number, UiRequest::CancelPairing),
            33 => Input::Ui(number, UiRequest::PairingNumber { digits: "x".into() }),
            34 => Input::Core(code("x", (random(2) == 0).then_some(problem))),
            35 => Input::Core(Event::PairingAsk { name: "x".into(), left: number as u8 }),
            36 => Input::Core(Event::PairingApproval {
                token: number,
                name: "x".into(),
                kind: DeviceKind::Phone,
            }),
            37 => Input::Core(Event::PairingEnded {
                paired: (random(2) == 0).then_some(peer),
                reason: Some(problem),
            }),
            38 => Input::Answered {
                token: number,
                answer: [Answer::Yes, Answer::Nobody, Answer::NotAdmin][random(3) as usize],
            },
            39 => {
                let via = [Via::Nvenc, Via::Vendor, Via::Windows][random(3) as usize];
                Input::Agent(FromAgent::Ability(able(via, [Codec::H264, Codec::Hevc][random(2) as usize])))
            }
            40 => {
                Input::Agent(FromAgent::Ability(VideoAbility { codecs: Vec::new(), max_fps: 0, ..modest() }))
            }
            41 => {
                Input::Agent(no_picture([NoPicture::NoScreen, NoPicture::OtherGpu][random(2) as usize], ""))
            }
            42 => Input::Mains(random(2) == 0),
            43 => Input::Awake,
            44 => Input::Ui(number, UiRequest::TestVideo),
            45 => Input::VideoTested(Vec::new()),
            46 => Input::Core(Event::CloudRefused {
                group: peer,
                why: [Why::Busy, Why::Auth][random(2) as usize],
            }),
            47 => Input::Core(Event::Bulk { peer, msg: BulkMsg::WantApp }),
            48 | 49 => Input::Ui(number, UiRequest::Update(orders[random(5) as usize])),
            50 => Input::Update(updates::News::Asked(if random(2) == 0 {
                Ok(notice.clone())
            } else {
                Err(UpdateProblem::Offline)
            })),
            51 => Input::Update(updates::News::Brought(if random(2) == 0 {
                Ok(Errand { exe: "x".into(), arguments: Vec::new() })
            } else {
                Err(UpdateProblem::Damaged)
            })),
            52 => Input::Update(match random(3) {
                0 => updates::News::Ended,
                1 => updates::News::Progress(random(99)),
                _ => updates::News::Finished(Ok(Box::new(on_trial()))),
            }),
            53 => Input::NotAdmin(number),
            54 => Input::Ui(number, UiRequest::PhoneSound { id: peer, enabled: random(2) == 0 }),
            55 => Input::Core(Event::Ctl { peer, msg: CtlMsg::PhoneSound(PhoneSound::On) }),
            56 => {
                let size = [0, 9, u64::MAX][random(3) as usize];
                Input::Core(Event::Bulk { peer, msg: BulkMsg::Offer { id: gift, name: "x".into(), size } })
            }
            57 => Input::Core(Event::Bulk {
                peer,
                msg: match random(5) {
                    0 => BulkMsg::Chunk { id: gift, offset: random(9), data: vec![1] },
                    1 => BulkMsg::Done { id: gift },
                    2 => BulkMsg::Cancel { id: gift },
                    3 => BulkMsg::Text { id: gift, text: "x".into() },
                    _ => BulkMsg::Offer { id: number, name: "x".into(), size: 9 },
                },
            }),
            58 | 59 => Input::Arriving(Effect::Event(FileEvent::Offered {
                peer,
                id: gift,
                name: "x".into(),
                size: random(3) * 9,
            })),
            60 | 61 => {
                let session = random(3) as u32;
                let place = Place { session, ..place() };
                let tried = (session > 0).then_some(session);
                Input::Landed { peer, id: gift, place: if random(3) > 0 { Ok(place) } else { Err(tried) } }
            }
            62 => Input::Arriving(Effect::Event(FileEvent::Progress {
                peer,
                id: gift,
                received: random(9),
                size: 9,
            })),
            63 => Input::Arriving(Effect::Event(FileEvent::Ended { peer, id: gift, ok: random(2) == 0 })),
            64 => Input::Ui(number, UiRequest::CancelFile { transfer: random(40) as u32 }),
            65 => Input::Untold(Box::new(if random(2) == 0 { files(number) } else { text() })),
            _ => Input::PhoneVideoDropped(number),
        };
        bench.give(input);
        bench.pass(Duration::from_millis(random(1500)));
        bench.out.clear();
    }
}

fn host_of(app_version: &str) -> HostState {
    HostState {
        kind: DeviceKind::Phone,
        name: "moto g(60)".into(),
        app_version: app_version.into(),
        user_session: true,
        locked: false,
        busy: false,
        macs: Vec::new(),
        wake_ready: false,
        remote_ready: false,
        codecs: Vec::new(),
    }
}

fn asked_versions(bench: &mut Bench) -> Vec<DeviceId> {
    bench.pick(|output| match output {
        Output::Core(Command::Probe { peer }) => Some(peer),
        _ => None,
    })
}

/// Tras actualizar el PC, la ventana dice qué celulares faltan.
#[test]
fn la_ventana_sabe_que_version_lleva_cada_celular() {
    let mut bench = Bench::new();
    let shown = |bench: &mut Bench| {
        bench.state().devices.into_iter().find(|device| device.id == a()).unwrap().version
    };
    assert_eq!(shown(&mut bench), None);
    let here = |version: Option<&str>| {
        let state = version.map(host_of);
        Event::Presence { peer: a(), reachable: Reachability::Local, state }
    };
    bench.core(here(Some("0.3.9")));
    assert_eq!(shown(&mut bench).as_deref(), Some("0.3.9"));
    // Que después no conteste, o conteste a medias, no lo borra.
    bench.core(here(None));
    bench.core(Event::Presence { peer: a(), reachable: Reachability::None, state: None });
    assert_eq!(shown(&mut bench).as_deref(), Some("0.3.9"));

    // Quien conecta, o vuelve a la nube, está despierto: es el momento de preguntarle si ya se actualizó.
    bench.out.clear();
    bench.connect(a(), None);
    assert_eq!(asked_versions(&mut bench), [a()]);
    bench.core(here(Some("0.4.0")));
    assert_eq!(shown(&mut bench).as_deref(), Some("0.4.0"));
    // Que contestara estando conectado no quiere decir que siga ahí cuando se pierde.
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Lost });
    assert!(!bench.state().devices.iter().any(|device| device.id == a() && device.online));
    // La escribe otro equipo.
    let long = "0.4.0\u{202E}<b>".to_owned() + &"9".repeat(500);
    bench.core(here(Some(&long)));
    assert!(shown(&mut bench).is_some_and(|version| version.starts_with("0.4.0b9") && version.len() <= 24));
    bench.core(here(Some("")));
    assert_eq!(shown(&mut bench), None);
}

/// Contestar despierta al celular. Solo se le pregunta cuando alguien va a mirar la respuesta.
#[test]
fn a_los_celulares_solo_se_les_busca_si_la_ventana_lo_pide() {
    let mut bench = Bench::new();
    bench.pass(Duration::from_secs(8 * 3600));
    assert_eq!(asked_versions(&mut bench), []);
    for locked in [true, false] {
        bench.give(Input::Desktop { user_session: true, locked });
        bench.ui(UiRequest::Subscribe);
        assert_eq!(asked_versions(&mut bench).is_empty(), locked, "bloqueado, nadie la mira");
    }

    let online = |bench: &mut Bench| bench.state().devices.into_iter().find(|d| d.id == a()).unwrap().online;
    let here = Event::Presence { peer: a(), reachable: Reachability::Local, state: None };
    // Haber estado cerca antes no quiere decir que siga ahí cuando deja de contestar, o cuando se va.
    for gone in [DisconnectReason::Lost, DisconnectReason::Unreachable] {
        bench.core(here.clone());
        bench.connect(a(), None);
        bench.core(Event::Disconnected { peer: a(), reason: gone });
        assert!(!online(&mut bench), "{gone:?}");
    }
    bench.core(here.clone());
    bench.connect(a(), None);
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    assert!(online(&mut bench), "solo colgó");
    let body = SignalBody::Farewell { reason: FarewellReason::Shutdown };
    bench.core(Event::Signal { peer: a(), msg_id: 1, body });
    assert!(!online(&mut bench));
}

/// La ventana le pide a la persona que dé un permiso en el celular. Cuando lo da, deja de pedírselo sin tener que
/// conectar.
#[test]
fn un_permiso_que_ya_se_dio_deja_de_pedirse() {
    let mut bench = Bench::new();
    let phone =
        |bench: &mut Bench| bench.state().devices.into_iter().find(|d| d.id == a()).unwrap().phone.unwrap();
    let state = |can_control, can_capture| PhoneState {
        screen_on: true,
        locked: false,
        can_control,
        can_capture,
        can_type: false,
        battery: 50,
        charging: false,
    };
    let online =
        MemberPresence { id: a(), kind: DeviceKind::Phone, online: true, last_seen_ms: 5, farewell: None };
    let ready = || Event::Presence {
        peer: a(),
        reachable: Reachability::Cloud,
        state: Some(HostState { remote_ready: true, ..host_of("0.4.0") }),
    };
    bench.connect(a(), None);
    bench.says(a(), CtlMsg::Phone(state(false, true)));
    bench.core(ready());
    assert_eq!(phone(&mut bench), PhoneState { can_type: true, ..state(true, true) });

    bench.says(a(), CtlMsg::Phone(state(false, true)));
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Remote });
    bench.core(Event::Cloud { online: true, members: vec![online] });
    bench.out.clear();
    bench.ui(UiRequest::Subscribe);
    assert!(asked_versions(&mut bench).contains(&a()), "la nube sabe que está, pero no qué le falta");
    bench.core(Event::Presence { peer: a(), reachable: Reachability::Cloud, state: Some(host_of("0.4.0")) });
    assert!(!phone(&mut bench).can_control, "todavía no se lo dio");
    bench.core(ready());
    assert!(phone(&mut bench).can_control);
    bench.out.clear();
    bench.ui(UiRequest::Subscribe);
    assert!(!asked_versions(&mut bench).contains(&a()), "ya no hace falta despertarlo");

    // El que no deja que este PC lo maneje cuenta que no puede nada, aunque a otro sí le deje.
    bench.connect(a(), None);
    bench.says(a(), CtlMsg::Phone(state(false, false)));
    bench.core(ready());
    assert!(!phone(&mut bench).can_control);
}

/// El celular está, pero no se entienden: la ventana dice cuál actualizar hasta que se arregle.
#[test]
fn la_ventana_sabe_que_version_hay_que_actualizar() {
    let mut bench = Bench::new();
    let shown = |bench: &mut Bench| bench.state().devices.into_iter().find(|d| d.id == a()).unwrap().outdated;
    bench.core(Event::Outdated { peer: a(), which: Outdated::Other });
    assert_eq!(shown(&mut bench), Some(Outdated::Other));
    // Que después no conteste no lo arregla.
    bench.core(Event::Presence { peer: a(), reachable: Reachability::None, state: None });
    assert_eq!(shown(&mut bench), Some(Outdated::Other));
    bench.core(Event::Presence { peer: a(), reachable: Reachability::Local, state: None });
    assert_eq!(shown(&mut bench), None);

    // Quien lo actualiza quizá no abra la app del celular, que entonces solo vuelve a la nube. Se le
    // pregunta una vez: cada minuto lo tendría despierto hasta que lo actualicen.
    bench.core(Event::Outdated { peer: a(), which: Outdated::Other });
    bench.out.clear();
    let member =
        |id| MemberPresence { id, kind: DeviceKind::Phone, online: true, last_seen_ms: 5, farewell: None };
    let both = || Event::Cloud { online: true, members: vec![member(a()), member(b())] };
    bench.core(Event::Presence { peer: b(), reachable: Reachability::Local, state: Some(host_of("0.4.0")) });
    for _ in 0..2 {
        bench.core(both());
    }
    // Tampoco al abrir la ventana: la nube ya dice que están.
    bench.ui(UiRequest::Subscribe);
    bench.pass(Duration::from_secs(300));
    assert_eq!(asked_versions(&mut bench), [a()], "el otro ya lleva la de este PC");
    // Mientras no lleve la misma, se le pregunta cada vez que vuelve: quizá venga de actualizarse.
    bench.core(Event::Presence { peer: b(), reachable: Reachability::Local, state: Some(host_of("0.3.9")) });
    for _ in 0..2 {
        bench.core(Event::Cloud { online: true, members: vec![member(a())] });
        bench.core(both());
    }
    assert_eq!(asked_versions(&mut bench), [b(), b()]);
    bench.core(Event::Presence { peer: b(), reachable: Reachability::None, state: None });
    let online = |bench: &mut Bench| bench.state().devices.into_iter().find(|d| d.id == b()).unwrap().online;
    assert!(online(&mut bench));
    bench.core(Event::Cloud { online: true, members: Vec::new() });
    assert!(!online(&mut bench));
    // O se vuelve a unir por cable, y para eso ya hubo que entenderse.
    bench.core(Event::PeerUpdated { peer: record(1), newly_paired: true });
    assert_eq!(shown(&mut bench), None);
}

#[path = "hub_day_tests.rs"]
mod day;

#[path = "hub_language_tests.rs"]
mod language;
