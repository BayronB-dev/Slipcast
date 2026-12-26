//! Días enteros al azar. Tres celulares y dos ventanas hacen de todo mientras la red se corta, el agente se cae y el
//! PC se duerme. El núcleo, los celulares y el agente contestan aquí como los de verdad, y las respuestas tardan y se
//! cruzan: cada regla que se rompe es algo que le pasaría a alguien.

use super::*;
use mirror_core::files::FileEvent;
use std::collections::BTreeSet;

const PHONES: usize = 3;
/// Un celular cierra por su cuenta la conexión que nadie usa.
const UNUSED: Duration = Duration::from_secs(60);
/// Lo que tarda en quedar todo en su sitio cuando ya nadie toca nada.
const CALM: Duration = Duration::from_secs(320);
/// Lo que puede dormir el PC de una calma a otra, en horas. A las doce se deja de esperar a quien no oyó que le llegó algo,
/// y eso ya lo prueba `untold`.
const MAX_SLEEP: u64 = 11;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    /// Una de cada tantas veces.
    fn one_in(&mut self, times: u64) -> bool {
        self.below(times) == 0
    }

    fn ms(&mut self, from: u64, to: u64) -> Duration {
        Duration::from_millis(from + self.below(to - from))
    }
}

/// Un celular con su lado del núcleo.
#[derive(Default)]
struct Phone {
    paired: bool,
    link: Link,
    /// Cambia con cada conexión: lo que venía de camino por la anterior ya no llega.
    turn: u32,
    /// La persona pidió ver el PC, y nadie le ha dicho que se acabó.
    sees: bool,
    seen_at: Option<Instant>,
    /// Lo que su núcleo vuelve a pedir tras un corte. Que el PC deje de mostrarse no lo cambia.
    wants: bool,
    /// Se le dijo que no hay imagen. Si después llega, vuelve a verla.
    dark: bool,
    /// Manda su pantalla, y si lo próximo tiene que ser un cuadro clave.
    shows: bool,
    key: bool,
    /// El PC lo está llamando.
    called: bool,
    /// La oferta que aceptó, y lo que lleva recibido.
    offer: Option<(u32, u64)>,
    /// Lo que está enviando él, y lo que mide.
    sending: Option<(u32, u64)>,
    /// Lo que se canceló durante un corte: el PC no lo sabe hasta que vuelve.
    given_up: Option<u32>,
    idle_since: Option<Instant>,
    /// Lo que el PC le dice durante un corte llega al volver.
    held: Vec<CtlMsg>,
}

/// Lo que cree una ventana, por lo que le contaron.
#[derive(Default)]
struct Window {
    state: Option<UiState>,
    phone: Option<DeviceId>,
    frame_at: Option<Instant>,
    counting: bool,
    files: BTreeSet<u32>,
    joining: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Fine,
    Mute,
    Broken,
    Secure,
}

struct Machine {
    up: bool,
    mood: Mood,
    capturing: bool,
    held: bool,
    turn: u32,
    frame: u32,
}

enum What {
    Input(Input),
    /// Si esa conexión sigue siendo la misma.
    Phone(usize, u32, Step),
    AgentReady,
    AgentFrame(u32),
    AgentGone,
    /// Ya se sabe si hay dónde dejar ese archivo.
    Landing(usize, u32),
    /// Se escribe otro trozo.
    Write(usize, u32),
}

enum Step {
    Connected,
    Unanswered,
    Answer,
    Back,
    Lost,
    ShowScreen,
    Frame,
    Say(BulkMsg),
}

struct Day {
    bench: Bench,
    random: Random,
    phones: Vec<Phone>,
    machine: Machine,
    windows: BTreeMap<UiId, Window>,
    last_ui: UiId,
    /// Hace de quien escribe los archivos que envían los celulares: los que tiene, y lo que lleva de cada uno.
    writing: BTreeMap<(usize, u32), u64>,
    last_offer: u32,
    /// Los que llegaron enteros de cada celular y todavía no se han contado.
    untold: [u32; PHONES],
    awake: bool,
    /// Las horas que lleva dormido desde la última calma.
    slept: u64,
    due: BTreeMap<(Instant, u64), What>,
    order: u64,
    /// La puerta está abierta en el núcleo, y a quién se le preguntó.
    door: bool,
    token: u32,
    joiner: Option<usize>,
    host: Option<HostState>,
    /// Ya nadie toca nada, y los celulares contestan a todo.
    calm: bool,
    seed: u64,
    /// Lo que se hizo, si se repite un solo día para entenderlo.
    story: Option<Vec<String>>,
}

impl Day {
    fn new(seed: u64) -> Self {
        let mut bench = Bench::bare(saved());
        bench.now += Duration::from_secs(1);
        let phone = |n| Phone { paired: n < 2, ..Phone::default() };
        let machine =
            Machine { up: false, mood: Mood::Fine, capturing: false, held: false, turn: 0, frame: 0 };
        let mut day = Self {
            bench,
            random: Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            phones: (0..PHONES).map(phone).collect(),
            machine,
            windows: BTreeMap::new(),
            last_ui: 0,
            writing: BTreeMap::new(),
            last_offer: PHONE_TRANSFER,
            untold: [0; PHONES],
            awake: false,
            slept: 0,
            due: BTreeMap::new(),
            order: 0,
            door: false,
            token: 0,
            joiner: None,
            host: None,
            calm: false,
            seed,
            story: None,
        };
        day.later(Duration::ZERO, What::AgentReady);
        day.open_window();
        day.pass(Duration::from_secs(1));
        day
    }

    fn id(n: usize) -> DeviceId {
        id(n as u8 + 1)
    }

    fn of(peer: DeviceId) -> usize {
        (0..PHONES).find(|n| Self::id(*n) == peer).unwrap()
    }

    fn later(&mut self, delay: Duration, what: What) {
        self.order += 1;
        self.due.insert((self.bench.now + delay, self.order), what);
    }

    fn step_later(&mut self, n: usize, delay: Duration, step: Step) {
        let turn = self.phones[n].turn;
        self.later(delay, What::Phone(n, turn, step));
    }

    // --- El tiempo

    fn pass(&mut self, time: Duration) {
        let end = self.bench.now + time;
        loop {
            let hub = self.bench.hub.deadline().filter(|at| *at <= end);
            let next = self.due.first_key_value().map(|((at, _), _)| *at).filter(|at| *at <= end);
            if next.is_some_and(|at| hub.is_none_or(|hub| at <= hub)) {
                let ((at, _), what) = self.due.pop_first().unwrap();
                self.bench.now = self.bench.now.max(at);
                self.happen(what);
            } else if let Some(at) = hub {
                self.bench.now = self.bench.now.max(at);
                self.bench.hub.review(self.bench.now);
                self.bench.out.extend(self.bench.hub.take_outputs());
                assert_ne!(self.bench.hub.deadline(), hub, "un plazo sin atender haría girar el hilo");
                self.obey();
            } else {
                self.bench.now = end;
                return;
            }
        }
    }

    fn give(&mut self, input: Input) {
        self.bench.give(input);
        self.obey();
        self.check();
    }

    fn core(&mut self, event: Event) {
        if !matches!(event, Event::Video { .. } | Event::Bulk { .. }) {
            self.note(|| format!("  llega {event:?}"));
        }
        self.give(Input::Core(event));
    }

    fn happen(&mut self, what: What) {
        match what {
            What::Input(input) => self.give(input),
            What::Phone(n, turn, step) if self.phones[n].turn == turn => self.step(n, step),
            What::Phone(..) => {}
            What::AgentReady => {
                let machine = &mut self.machine;
                (machine.up, machine.capturing, machine.turn) = (true, false, machine.turn + 1);
                self.bench.ready();
                self.obey();
                if self.machine.mood == Mood::Secure {
                    self.secure(true);
                }
                self.check();
            }
            What::AgentGone => {
                self.machine.up = false;
                self.give(Input::AgentGone { by_itself: false });
                let delay = self.random.ms(300, 3000);
                self.later(delay, What::AgentReady);
            }
            What::AgentFrame(turn) if turn == self.machine.turn && self.machine.capturing => {
                self.later(Duration::from_millis(500), What::AgentFrame(turn));
                self.machine.frame += 1;
                match self.machine.mood {
                    Mood::Fine => self.give(Input::Agent(FromAgent::Video(frame(self.machine.frame, false)))),
                    Mood::Broken => self.give(Input::Agent(failure("avería"))),
                    Mood::Mute | Mood::Secure => {}
                }
            }
            What::AgentFrame(_) => {}
            What::Landing(n, id) => self.land(n, id),
            What::Write(n, id) => self.write(n, id),
        }
    }

    // --- Los archivos que envían los celulares

    fn offer(&mut self, n: usize, size: u64) {
        self.last_offer += 1;
        let id = self.last_offer;
        self.phones[n].sending = Some((id, size));
        // Siempre el mismo nombre: así también se cruza uno con otro.
        let msg = BulkMsg::Offer { id, name: "x".into(), size };
        self.core(Event::Bulk { peer: Self::id(n), msg });
    }

    /// Lo que le llega a quien los escribe, que contesta desde otro hilo.
    fn received(&mut self, n: usize, msg: BulkMsg) {
        let peer = Self::id(n);
        match msg {
            BulkMsg::Offer { id, name, size } => {
                self.writing.insert((n, id), 0);
                self.arrives(FileEvent::Offered { peer, id, name, size });
            }
            BulkMsg::Cancel { id } => self.unwritten(n, id),
            other => panic!("{other:?}"),
        }
    }

    fn arrives(&mut self, event: FileEvent) {
        self.later(Duration::ZERO, What::Input(Input::Arriving(Effect::Event(event))));
    }

    fn answers(&mut self, n: usize, msg: BulkMsg) {
        self.later(Duration::ZERO, What::Input(Input::Arriving(Effect::Send(Self::id(n), msg))));
    }

    /// Ya no se escribe más de ese, y no está entero.
    fn unwritten(&mut self, n: usize, id: u32) {
        if self.writing.remove(&(n, id)).is_some() {
            self.arrives(FileEvent::Ended { peer: Self::id(n), id, ok: false });
        }
    }

    fn land(&mut self, n: usize, id: u32) {
        let found = !self.random.one_in(8);
        let place = if found { Ok(place()) } else { Err(Some(place().session)) };
        self.give(Input::Landed { peer: Self::id(n), id, place });
        if !self.writing.contains_key(&(n, id)) {
            // Se canceló mientras tanto.
            self.arrives(FileEvent::Ended { peer: Self::id(n), id, ok: false });
        } else if found {
            self.answers(n, BulkMsg::Accept { id });
            self.later(Duration::from_millis(5), What::Write(n, id));
        } else {
            self.answers(n, BulkMsg::Declined { id, why: Declined::NoSpace });
            self.unwritten(n, id);
        }
    }

    fn write(&mut self, n: usize, id: u32) {
        let peer = Self::id(n);
        let sending =
            self.phones[n].sending.filter(|(sent, _)| *sent == id && self.phones[n].link == Link::Up);
        let Some(received) = self.writing.get_mut(&(n, id)) else { return };
        if let Some((_, size)) = sending {
            *received = (*received + size / 3 + 1).min(size);
            let received = *received;
            if received == size {
                self.writing.remove(&(n, id));
                self.untold[n] += 1;
                self.give(Input::Arriving(Effect::Event(FileEvent::Progress { peer, id, received, size })));
                self.give(Input::Arriving(Effect::Event(FileEvent::Ended { peer, id, ok: true })));
                return self.answers(n, BulkMsg::Progress { id, received });
            }
            self.give(Input::Arriving(Effect::Event(FileEvent::Progress { peer, id, received, size })));
        }
        let delay = self.random.ms(20, 900);
        self.later(delay, What::Write(n, id));
    }

    fn secure(&mut self, secure: bool) {
        let state = DesktopState { secure, user_session: true, ..DesktopState::default() };
        self.give(Input::Agent(FromAgent::Desktop(state)));
    }

    // --- Los celulares

    fn step(&mut self, n: usize, step: Step) {
        let peer = Self::id(n);
        match step {
            Step::Connected if self.phones[n].link == Link::Connecting => self.connected(n),
            Step::Unanswered if self.phones[n].link == Link::Connecting => {
                self.drop_link(n);
                self.core(Event::Disconnected { peer, reason: DisconnectReason::Unreachable });
            }
            Step::Answer if self.phones[n].called => {
                self.phones[n].called = false;
                if self.random.one_in(5) {
                    // No contestó en los doce segundos.
                    if self.phones[n].link == Link::Down {
                        self.core(Event::Disconnected { peer, reason: DisconnectReason::Unreachable });
                    }
                } else if self.phones[n].link == Link::Down {
                    self.connecting(n, false);
                }
            }
            Step::Back if self.phones[n].link == Link::Interrupted => {
                let view = self.phones[n].wants.then(view);
                let want = SessionWant { view_pc: view.is_some(), view_phone: false };
                self.core(Event::Connecting { peer, want, view, asked: false });
                self.connected(n);
                if let Some(id) = self.phones[n].given_up.take() {
                    self.core(Event::Bulk { peer, msg: BulkMsg::Cancel { id } });
                }
                // Lo que iba a medias se perdió con la conexión anterior: empieza otra vez.
                if let Some((id, size)) = self.phones[n].sending {
                    // Si la app se cerró y se volvió a compartir, ya no hay quien diga que aquel no sigue.
                    if !self.random.one_in(4) {
                        self.core(Event::Bulk { peer, msg: BulkMsg::Cancel { id } });
                    }
                    self.offer(n, size);
                }
            }
            Step::Lost if self.phones[n].link == Link::Interrupted => {
                self.drop_link(n);
                self.core(Event::Disconnected { peer, reason: DisconnectReason::Lost });
            }
            Step::ShowScreen if self.phones[n].link == Link::Up => match self.random.below(8) {
                0 => {
                    let reason = StreamEndReason::PermissionMissing;
                    self.says(n, CtlMsg::StreamEnded { stream: StreamKind::PhoneScreen, reason });
                }
                // Espera a que la persona lo acepte.
                1 => {}
                _ => {
                    let phone = &mut self.phones[n];
                    let already = std::mem::replace(&mut phone.shows, true);
                    phone.key = true;
                    self.says(n, CtlMsg::StreamInfo(phone_info()));
                    if !already {
                        self.step_later(n, Duration::from_millis(100), Step::Frame);
                    }
                }
            },
            Step::Frame if self.phones[n].shows => {
                self.step_later(n, Duration::from_millis(400), Step::Frame);
                if self.phones[n].link == Link::Up {
                    let key = std::mem::take(&mut self.phones[n].key);
                    self.core(phone_frame(peer, 1, key, None));
                }
            }
            Step::Say(msg) if self.phones[n].link == Link::Up => self.core(Event::Bulk { peer, msg }),
            _ => {}
        }
    }

    fn says(&mut self, n: usize, msg: CtlMsg) {
        self.core(Event::Ctl { peer: Self::id(n), msg });
    }

    fn connecting(&mut self, n: usize, view_pc: bool) {
        let phone = &mut self.phones[n];
        (phone.link, phone.called) = (Link::Connecting, false);
        phone.turn += 1;
        (phone.sees, phone.dark, phone.seen_at) = (view_pc, false, None);
        phone.wants = view_pc;
        let want = SessionWant { view_pc, view_phone: false };
        self.core(Event::Connecting { peer: Self::id(n), want, view: view_pc.then(view), asked: true });
        if self.random.one_in(10) {
            self.step_later(n, Duration::from_secs(10), Step::Unanswered);
        } else {
            let delay = self.random.ms(20, 900);
            self.step_later(n, delay, Step::Connected);
        }
    }

    fn connected(&mut self, n: usize) {
        self.phones[n].link = Link::Up;
        for msg in std::mem::take(&mut self.phones[n].held) {
            self.hears(n, msg);
        }
        self.core(Event::Connected { peer: Self::id(n), path: path(PathKind::Local) });
    }

    /// Se acabó la conexión: en el celular tampoco queda nada de ella.
    fn drop_link(&mut self, n: usize) {
        let phone = &mut self.phones[n];
        *phone =
            Phone { paired: phone.paired, called: phone.called, turn: phone.turn + 1, ..Phone::default() };
    }

    /// El núcleo de este PC cierra la conexión. Lo cuenta un instante después: hay cosas que se cruzan.
    fn hang_up(&mut self, n: usize, reason: DisconnectReason) {
        if self.phones[n].link != Link::Down {
            self.drop_link(n);
            self.later(
                Duration::ZERO,
                What::Input(Input::Core(Event::Disconnected { peer: Self::id(n), reason })),
            );
        }
    }

    /// Lo que el PC le dice al celular.
    fn hears(&mut self, n: usize, msg: CtlMsg) {
        let phone = &mut self.phones[n];
        match msg {
            CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason } => {
                let failed = reason == StreamEndReason::Failed;
                (phone.sees, phone.dark) = (false, failed && (phone.sees || phone.dark));
            }
            CtlMsg::StartView(_) => {
                let delay = self.random.ms(50, 2500);
                self.step_later(n, delay, Step::ShowScreen);
            }
            CtlMsg::StopView { stream: StreamKind::PhoneScreen } => phone.shows = false,
            _ => {}
        }
    }

    // --- Lo que decide el estado central

    fn obey(&mut self) {
        for output in self.bench.take() {
            match output {
                Output::Core(command) => self.command(command),
                Output::Agent(message) => self.agent_hears(message),
                Output::Ui(ui, event) => self.told(ui, event),
                Output::InSession { uis, event, .. } => {
                    uis.into_iter().for_each(|ui| self.told(ui, event.clone()));
                }
                Output::RestartAgent => {
                    let delay = self.random.ms(5, 200);
                    self.later(delay, What::AgentGone);
                }
                Output::OpenFile { transfer, .. } | Output::OpenApp { transfer } => {
                    let size = [0, 100, 90_000, 2_000_000][self.random.below(4) as usize];
                    let news = if self.random.one_in(10) {
                        News::failed(&std::io::ErrorKind::NotFound.into())
                    } else {
                        News::Opened { size }
                    };
                    let delay = self.random.ms(1, 400);
                    self.later(delay, What::Input(Input::File { transfer, news }));
                }
                Output::ReadFile { transfer, piece } => {
                    let news = News::Data { piece, data: vec![0; piece.len as usize] };
                    self.later(Duration::from_millis(1), What::Input(Input::File { transfer, news }));
                }
                Output::AskWindows { token, .. } => {
                    let answers = [Answer::Yes, Answer::Yes, Answer::No, Answer::Silence, Answer::Nobody];
                    let answer = answers[self.random.below(5) as usize];
                    let delay = self.random.ms(600, 60_000);
                    self.later(delay, What::Input(Input::Answered { token, answer }));
                }
                Output::Receive(peer, msg) => self.received(Self::of(peer), msg),
                Output::SaveFile { peer, id, .. } => {
                    let delay = self.random.ms(1, 700);
                    self.later(delay, What::Landing(Self::of(peer), id));
                }
                Output::DropFile { peer, id } => {
                    self.answers(Self::of(peer), BulkMsg::Cancel { id });
                    self.unwritten(Self::of(peer), id);
                }
                Output::DropFiles(peer) => {
                    let n = Self::of(peer);
                    let left: Vec<_> = self.writing.keys().filter(|(of, _)| *of == n).copied().collect();
                    left.into_iter().for_each(|(n, id)| self.unwritten(n, id));
                }
                Output::StayAwake(yes) => self.awake = yes,
                Output::Arrived { uis, arrived } => self.finds_out(&uis, arrived),
                Output::TestVideo => {
                    self.later(Duration::from_secs(25), What::Input(Input::VideoTested(Vec::new())));
                }
                _ => {}
            }
        }
    }

    fn command(&mut self, command: Command) {
        let now = self.bench.now;
        if matches!(command, Command::Ctl { .. } | Command::Call { .. } | Command::Disconnect { .. }) {
            self.note(|| format!("  sale {command:?}"));
        }
        match command {
            Command::Call { peer, .. } if self.phones[Self::of(peer)].paired => {
                let n = Self::of(peer);
                self.phones[n].called = true;
                let delay = self.random.ms(50, 12_000);
                self.step_later(n, delay, Step::Answer);
            }
            Command::Disconnect { peer } => {
                let phone = &self.phones[Self::of(peer)];
                // Durante un corte puede no haberse enterado de que ya no se quiere.
                let busy = phone.link == Link::Up && phone.sending.is_some();
                self.rule(!busy, "se le cuelga a un celular que está enviando algo");
                self.phones[Self::of(peer)].called = false;
                self.hang_up(Self::of(peer), DisconnectReason::Local);
            }
            Command::Forget { peer } => {
                self.untold[Self::of(peer)] = 0;
                let phone = &mut self.phones[Self::of(peer)];
                (phone.paired, phone.called) = (false, false);
                self.hang_up(Self::of(peer), DisconnectReason::Forgotten);
            }
            Command::Farewell { .. } => (0..PHONES).for_each(|n| self.hang_up(n, DisconnectReason::Local)),
            Command::Ctl { peer, msg } => {
                let n = Self::of(peer);
                match self.phones[n].link {
                    Link::Up => self.hears(n, msg),
                    // Como el núcleo: lo que es una orden no se ejecuta tarde.
                    Link::Interrupted if msg == CtlMsg::CancelPower => {}
                    Link::Interrupted | Link::Connecting => self.phones[n].held.push(msg),
                    Link::Down => {}
                }
            }
            Command::RequestKeyframe { peer, .. } => self.phones[Self::of(peer)].key = true,
            Command::Video { peer, .. } => {
                let phone = &mut self.phones[Self::of(peer)];
                phone.sees |= std::mem::take(&mut phone.dark);
                assert!(phone.sees || phone.link != Link::Up, "video para quien ya no mira");
                phone.seen_at = Some(now);
            }
            Command::Bulk { peer, msg } if self.phones[Self::of(peer)].link == Link::Up => {
                self.bulk(Self::of(peer), msg);
            }
            Command::Probe { peer } => {
                let n = Self::of(peer);
                let reachable = if self.phones[n].paired && !self.random.one_in(4) {
                    Reachability::Local
                } else {
                    Reachability::None
                };
                let delay = self.random.ms(5, 2500);
                self.later(delay, What::Input(Input::Core(Event::Presence { peer, reachable, state: None })));
            }
            Command::SetHostState(state) => self.host = Some(state),
            Command::BeginPairing { .. } => {
                (self.door, self.joiner) = (true, None);
                self.later(Duration::from_millis(1), What::Input(Input::Core(code("x", None))));
            }
            Command::CancelPairing => (self.door, self.joiner) = (false, None),
            Command::ApprovePairing { token, yes } if self.door && token == self.token => {
                let Some(n) = self.joiner.take() else { return };
                if !yes {
                    let ended = code("y", Some(PairingError::Declined));
                    return self.later(Duration::ZERO, What::Input(Input::Core(ended)));
                }
                self.door = false;
                self.phones[n].paired = true;
                let peer = record(n as u8 + 1);
                let paired = Some(peer.id);
                self.later(
                    Duration::ZERO,
                    What::Input(Input::Core(Event::PeerUpdated { peer, newly_paired: true })),
                );
                self.later(
                    Duration::ZERO,
                    What::Input(Input::Core(Event::PairingEnded { paired, reason: None })),
                );
            }
            _ => {}
        }
    }

    fn bulk(&mut self, n: usize, msg: BulkMsg) {
        let delay = self.random.ms(1, 60);
        let sending = self.phones[n].sending.map(|(id, _)| id);
        let answer = match msg {
            // Lo que se contesta a lo que envía él: falló, o ya está entero.
            BulkMsg::Declined { id, .. } | BulkMsg::Cancel { id } | BulkMsg::Progress { id, .. }
                if sending == Some(id) =>
            {
                return self.phones[n].sending = None;
            }
            BulkMsg::Offer { id, .. } | BulkMsg::OfferApp { id, .. } => match self.random.below(8) {
                0 => BulkMsg::Refuse { id },
                1 if !self.calm => return,
                _ => {
                    self.phones[n].offer = Some((id, 0));
                    BulkMsg::Accept { id }
                }
            },
            BulkMsg::Chunk { id, data, .. } => {
                let Some((offer, received)) = &mut self.phones[n].offer else { return };
                if *offer != id {
                    return;
                }
                *received += data.len() as u64;
                BulkMsg::Progress { id, received: *received }
            }
            _ => return,
        };
        self.step_later(n, delay, Step::Say(answer));
    }

    fn agent_hears(&mut self, message: ToAgent) {
        // Sin nadie que lo reciba, se pierde.
        if !self.machine.up {
            return;
        }
        match message {
            ToAgent::Start(_) => {
                let started = std::mem::replace(&mut self.machine.capturing, true);
                if !started {
                    self.machine.turn += 1;
                    let turn = self.machine.turn;
                    self.later(Duration::from_millis(30), What::AgentFrame(turn));
                }
            }
            ToAgent::Stop => self.machine.capturing = false,
            ToAgent::Input(_) => self.machine.held = true,
            ToAgent::ReleaseInput => self.machine.held = false,
            ToAgent::Ping(n) => {
                self.later(Duration::from_millis(2), What::Input(Input::Agent(FromAgent::Pong(n))))
            }
            _ => {}
        }
    }

    fn told(&mut self, ui: UiId, event: UiEvent) {
        let now = self.bench.now;
        let Some(window) = self.windows.get_mut(&ui) else { return };
        match event {
            UiEvent::State(state) => window.state = Some(state),
            UiEvent::PhoneFrame { id, .. } => {
                assert_eq!(window.phone, Some(id), "un cuadro de un celular que esa ventana no mira");
                window.frame_at = Some(now);
            }
            UiEvent::PhoneEnded { id, .. } => {
                assert_eq!(window.phone.take(), Some(id), "se acabó algo que nadie miraba");
            }
            UiEvent::PowerCountdown { seconds, .. } => window.counting = seconds > 0,
            UiEvent::FileProgress { transfer, sent, size, failed, .. } => {
                if failed || sent == size {
                    window.files.remove(&transfer);
                } else {
                    window.files.insert(transfer);
                }
            }
            UiEvent::PairingEnded { .. } => window.joining = false,
            _ => {}
        }
    }

    /// Lo que llegó de un celular solo lo oye quien lo recibió, y puede no estar.
    fn finds_out(&mut self, uis: &[UiId], arrived: Arrived) {
        self.rule(
            uis.iter().all(|ui| self.windows.contains_key(ui)),
            "se le cuenta algo a una ventana cerrada",
        );
        if !self.calm && self.random.one_in(4) {
            let delay = self.random.ms(1, 50);
            return self.later(delay, What::Input(Input::Untold(arrived.into())));
        }
        if let UiEvent::FilesReceived { id, count, .. } = arrived.event {
            let left = self.untold[Self::of(id)].checked_sub(count);
            self.rule(left.is_some(), "se cuentan más archivos de los que llegaron");
            self.untold[Self::of(id)] = left.unwrap_or_default();
        }
    }

    // --- Lo que hace la gente, y lo que le pasa al equipo

    fn open_window(&mut self) {
        self.last_ui += 1;
        self.windows.insert(self.last_ui, Window::default());
        self.give(Input::Ui(self.last_ui, UiRequest::Subscribe));
    }

    fn ask(&mut self, ui: UiId, request: UiRequest) {
        self.give(Input::Ui(ui, request));
    }

    fn act(&mut self) {
        let n = self.random.below(PHONES as u64) as usize;
        let ui = *self.windows.keys().nth(self.random.below(self.windows.len() as u64) as usize).unwrap();
        let (peer, link) = (Self::id(n), self.phones[n].link);
        let what = self.random.below(46);
        self.note(|| format!("{what} con {n} ({link:?}) y la ventana {ui}"));
        match what {
            0..=4 if self.phones[n].paired && link == Link::Down => self.connecting(n, true),
            0..=4 if link == Link::Up => {
                (self.phones[n].sees, self.phones[n].dark, self.phones[n].seen_at) = (true, false, None);
                self.phones[n].wants = true;
                self.says(n, CtlMsg::StartView(view()));
            }
            5..=7 if link == Link::Up && self.phones[n].shows => {
                (self.phones[n].sees, self.phones[n].dark, self.phones[n].wants) = (false, false, false);
                self.says(n, CtlMsg::StopView { stream: StreamKind::PcScreen });
            }
            5..=7 if link != Link::Down => {
                self.drop_link(n);
                self.core(Event::Disconnected { peer, reason: DisconnectReason::Remote });
            }
            8..=10 if link == Link::Up => {
                self.phones[n].link = Link::Interrupted;
                self.core(Event::Interrupted { peer });
                if self.random.one_in(3) {
                    self.step_later(n, Duration::from_secs(30), Step::Lost);
                } else {
                    let delay = self.random.ms(50, 20_000);
                    self.step_later(n, delay, Step::Back);
                }
            }
            11..=14 => {
                if self.bench.hub.peers.contains_key(&peer) {
                    // Con otro delante, la app cierra antes el que hubiera.
                    if let Some(old) = self.windows[&ui].phone.filter(|old| *old != peer) {
                        self.windows.get_mut(&ui).unwrap().phone = None;
                        self.ask(ui, UiRequest::ClosePhone { id: old });
                    }
                    let window = self.windows.get_mut(&ui).unwrap();
                    (window.phone, window.frame_at) = (Some(peer), None);
                    self.ask(ui, UiRequest::OpenPhone { id: peer, view: view() });
                }
            }
            15..=17 => {
                if let Some(id) = self.windows.get_mut(&ui).unwrap().phone.take() {
                    self.ask(ui, UiRequest::ClosePhone { id });
                }
            }
            18 | 19 => self.ask(ui, UiRequest::SendFile { id: peer, path: "x".into() }),
            20 => {
                let last = self.windows[&ui].files.last().copied();
                last.into_iter().for_each(|transfer| self.ask(ui, UiRequest::CancelFile { transfer }));
            }
            21 => self.ask(ui, UiRequest::EndSession { id: peer }),
            22 if self.random.one_in(3) => self.ask(ui, UiRequest::Forget { id: peer }),
            23 => {
                self.windows.remove(&ui);
                self.give(Input::UiGone(ui));
                self.open_window();
            }
            24 if self.windows.len() < 2 => self.open_window(),
            25 | 26 if link == Link::Up => {
                let action = [PowerAction::Shutdown, PowerAction::Restart][self.random.below(2) as usize];
                self.core(Event::Signal {
                    peer,
                    msg_id: 1,
                    body: SignalBody::Power { action, force: false },
                });
            }
            27 if link == Link::Up => self.says(n, CtlMsg::CancelPower),
            28 => self.ask(ui, UiRequest::CancelPower),
            29 if self.machine.up => {
                self.machine.up = false;
                self.give(Input::AgentGone { by_itself: true });
                let delay = self.random.ms(200, 5000);
                self.later(delay, What::AgentReady);
            }
            30 if self.machine.up => {
                let was = self.machine.mood;
                self.machine.mood = [Mood::Mute, Mood::Broken, Mood::Secure][self.random.below(3) as usize];
                if (was == Mood::Secure) != (self.machine.mood == Mood::Secure) {
                    self.secure(self.machine.mood == Mood::Secure);
                }
            }
            31 | 32 => self.recover(),
            33 => {
                self.windows.values_mut().for_each(|window| window.joining = false);
                self.windows.get_mut(&ui).unwrap().joining = true;
                let cable = self.random.one_in(2);
                self.ask(ui, UiRequest::BeginPairing { cable });
            }
            34 if self.door && self.joiner.is_none() => {
                (self.joiner, self.token) = (Some(n), self.token + 1);
                let (token, name) = (self.token, "x".into());
                self.core(Event::PairingApproval { token, name, kind: DeviceKind::Phone });
            }
            35 if self.windows[&ui].joining => {
                self.windows.get_mut(&ui).unwrap().joining = false;
                self.ask(ui, UiRequest::CancelPairing);
            }
            36 => {
                let mut settings = self.bench.hub.settings.clone();
                match self.random.below(4) {
                    0 => settings.allow_control ^= true,
                    1 => settings.lock_after_session ^= true,
                    2 => settings.share_audio ^= true,
                    _ => settings.lan_only ^= true,
                }
                self.ask(ui, UiRequest::SetSettings(settings));
            }
            37 if link == Link::Up => self.core(Event::Input { peer, events: press() }),
            38 if link == Link::Up => self.core(Event::Bulk { peer, msg: BulkMsg::WantApp }),
            39 if self.slept < MAX_SLEEP && self.random.one_in(4) => self.sleep(),
            40 => {
                let locked = !self.bench.hub.session.1;
                self.give(Input::Desktop { user_session: true, locked });
            }
            41..=43 if link == Link::Up && self.phones[n].sending.is_none() => {
                let size = [0, 100, 90_000][self.random.below(3) as usize];
                self.offer(n, size);
            }
            // La persona lo cancela en el celular.
            44 => {
                let sending = self.phones[n].sending.take().map(|(id, _)| id);
                match (link, sending) {
                    (Link::Up, Some(id)) => self.core(Event::Bulk { peer, msg: BulkMsg::Cancel { id } }),
                    (Link::Interrupted, Some(id)) => self.phones[n].given_up = Some(id),
                    _ => {}
                }
            }
            45 if link == Link::Up => {
                let msg = BulkMsg::Text { id: PHONE_TRANSFER, text: "x".into() };
                self.core(Event::Bulk { peer, msg });
            }
            _ => {}
        }
    }

    /// Al agente se le pasa lo que tuviera.
    fn recover(&mut self) {
        if std::mem::replace(&mut self.machine.mood, Mood::Fine) == Mood::Secure && self.machine.up {
            self.secure(false);
        }
    }

    fn sleep(&mut self) {
        self.give(Input::Leaving(FarewellReason::Suspend));
        self.pass(Duration::from_millis(5));
        let hours = (1 + self.random.below(9)).min(MAX_SLEEP - self.slept);
        self.slept += hours;
        let hours = Duration::from_secs(3600 * hours);
        self.bench.now += hours;
        // Dormido no pasó nada: lo que venía de camino sigue de camino.
        self.due = std::mem::take(&mut self.due)
            .into_iter()
            .map(|((at, n), what)| ((at + hours, n), what))
            .collect();
        self.give(Input::Awake);
    }

    // --- Las reglas

    fn note(&mut self, what: impl FnOnce() -> String) {
        if let Some(story) = &mut self.story {
            story.push(what().chars().take(200).collect());
        }
    }

    #[track_caller]
    fn rule(&self, kept: bool, what: &str) {
        if !kept {
            let story = self.story.as_deref().unwrap_or_default();
            let last = story[story.len().saturating_sub(60)..].join("\n");
            panic!("día {}: {what}\n{last}", self.seed);
        }
    }

    /// Lo que tiene que cumplirse siempre.
    fn check(&self) {
        let hub = &self.bench.hub;
        let watched = hub.viewer.as_ref().filter(|viewer| !viewer.paused).map(|viewer| viewer.peer);
        if self.machine.up {
            self.rule(!self.machine.capturing || watched.is_some(), "se captura sin nadie mirando");
            self.rule(self.machine.capturing || watched.is_none(), "alguien mira y no se captura");
            self.rule(!self.machine.held || watched.is_some(), "quedó algo pulsado sin nadie manejando");
        }
        for (n, phone) in self.phones.iter().enumerate().filter(|(_, phone)| phone.link == Link::Up) {
            self.rule(
                !phone.sees || watched == Some(Self::id(n)),
                "un celular espera una imagen que no es para él",
            );
        }
        for (ui, window) in &self.windows {
            let watch = window.phone.map(|id| hub.watches.get(&id).is_some_and(|watch| watch.ui == *ui));
            self.rule(watch != Some(false), "una ventana espera un celular que nadie mira");
            let joining = hub.pairing.as_ref().is_some_and(|pairing| pairing.ui == *ui);
            self.rule(window.joining == joining, "una ventana cree que se puede unir alguien, y no");
        }
    }

    /// Con todo sano y sin que nadie toque nada, cada cosa acaba en su sitio.
    fn settle(&mut self) {
        self.note(|| "calma".into());
        (self.calm, self.slept) = (true, 0);
        self.recover();
        // Quien no estaba para oír lo que llegó vuelve y desbloquea.
        self.pass(Duration::from_millis(100));
        for locked in [true, false] {
            self.give(Input::Desktop { user_session: true, locked });
        }
        // La persona cierra la pantalla de unir y no deja ninguna cuenta atrás a medias.
        for ui in self.windows.keys().copied().collect::<Vec<_>>() {
            if std::mem::take(&mut self.windows.get_mut(&ui).unwrap().joining) {
                self.ask(ui, UiRequest::CancelPairing);
            }
        }
        let calm = self.bench.now + CALM;
        while self.bench.now < calm {
            self.pass(Duration::from_secs(1));
            self.close_unused();
        }
        let now = self.bench.now;
        let recent = |at: Option<Instant>| at.is_some_and(|at| now < at + Duration::from_secs(5));
        for phone in &self.phones {
            self.rule(phone.link == Link::Up || phone.link == Link::Down, "una conexión se quedó a medias");
            self.rule(!phone.sees || recent(phone.seen_at), "un celular espera una imagen que no llega");
            let used = phone.sees || phone.shows;
            self.rule(phone.link == Link::Down || used, "nadie cierra una conexión que nadie usa");
        }
        let hub = &self.bench.hub;
        let sending = hub.transfers.any_peer().map(|id| (Self::of(id), hub.link(id)));
        self.rule(sending.is_none(), &format!("un envío no termina nunca: {sending:?}"));
        self.rule(!hub.arrivals.any() && self.writing.is_empty(), "algo no termina de llegar nunca");
        self.rule(self.untold == [0; PHONES], "llegaron archivos y nadie lo contó");
        self.rule(!self.awake, "el PC ya no se duerme solo");
        for window in self.windows.values() {
            self.rule(window.phone.is_none() || recent(window.frame_at), "un visor se quedó llamando");
            self.rule(!window.counting, "una ventana sigue contando para apagar el PC");
            self.rule(window.files.is_empty(), "una ventana sigue enviando algo que ya terminó");
            let (shown, real) = (window.state.as_ref(), hub.state());
            self.rule(
                shown == Some(&real),
                &format!("una ventana se quedó con un estado viejo:\n{shown:?}\n{real:?}"),
            );
        }
        self.rule(
            self.host.as_ref() == Some(&hub.host_state()),
            "los celulares se quedaron con un estado viejo",
        );
        let used = self.phones.iter().any(|phone| phone.link != Link::Down);
        self.rule(hub.in_use().is_some() == used, "no deja cambiar de versión, o deja con alguien dentro");
        self.calm = false;
    }

    /// El celular cierra la conexión que nadie usa desde hace un rato.
    fn close_unused(&mut self) {
        let now = self.bench.now;
        for n in 0..PHONES {
            let phone = &mut self.phones[n];
            let unused = phone.link == Link::Up && !phone.sees && !phone.shows && phone.sending.is_none();
            if !unused {
                phone.idle_since = None;
            } else if now >= *phone.idle_since.get_or_insert(now) + UNUSED {
                self.drop_link(n);
                self.core(Event::Disconnected { peer: Self::id(n), reason: DisconnectReason::Remote });
            }
        }
    }
}

/// Con `MIRROR_DIAS` se prueban más días; con `MIRROR_DIA` se repite uno, y si falla cuenta lo que pasó.
#[test]
fn nada_se_queda_a_medias_en_un_dia_cualquiera() {
    let number = |name: &str| std::env::var(name).ok().and_then(|value| value.parse::<u64>().ok());
    let one = number("MIRROR_DIA");
    let days = one.map_or(1..=number("MIRROR_DIAS").unwrap_or(300), |day| day..=day);
    for seed in days {
        let mut day = Day::new(seed);
        day.story = one.map(|_| Vec::new());
        for _ in 0..6 {
            for _ in 0..60 {
                day.act();
                let most = [30, 400, 3000, 9000][day.random.below(4) as usize];
                let time = day.random.ms(1, most);
                day.pass(time);
            }
            day.settle();
        }
    }
}
