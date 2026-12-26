//! Un PC de mentira para probar la app entera sin celular ni servicio: el núcleo es el de
//! verdad y obedece órdenes por la entrada estándar. Lo lanza `HistoriasCompletas.kt`.
//!
//! `pc <nombre> [ayudante|celular]`: también puede ser otro de los equipos de la casa.
//!
//! Solo usa 127.0.0.1. Cada suceso sale en una línea de JSON con su nombre y su contenido. Al aviso de
//! Windows contesta que sí, salvo que se le diga otra cosa con `windows no` o `windows calla`.

use mirror_core::identity::Identity;
use mirror_core::{Command, Endpoint, EndpointConfig, Event, IdentitySeed};
use mirror_proto::session::*;
use mirror_proto::signal::{FarewellReason, HostState, SessionWant, SignalBody};
use mirror_proto::{DeviceId, DeviceKind};
use std::io::BufRead;
use std::sync::mpsc::channel;
use std::time::Duration;

const FILE: u32 = 7;
const APP: u32 = 8;
const CHUNK: usize = 60_000;

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "PC de prueba".into());
    let kind = match std::env::args().nth(2).as_deref() {
        Some("ayudante") => DeviceKind::Watcher,
        Some("celular") => DeviceKind::Phone,
        _ => DeviceKind::Pc,
    };
    let config = EndpointConfig {
        kind,
        seed: IdentitySeed(Identity::generate_seed().0),
        name: name.clone(),
        app_version: "0.1.0".into(),
        peers: Vec::new(),
        port: 0,
        cloud_url: None,
        upnp: false,
        lan_only: false,
        loopback_only: true,
    };
    let (orders, inbox) = channel::<Box<dyn FnOnce(&mut Pc) + Send>>();
    let events = orders.clone();
    let endpoint = Endpoint::start(config, move |event: Event| {
        tell(&event);
        let _ = events.send(Box::new(move |pc: &mut Pc| pc.attend(event)));
    });
    let endpoint = endpoint.expect("no se pudo abrir la red");
    let state = HostState {
        kind,
        name,
        app_version: "0.1.0".into(),
        user_session: true,
        locked: false,
        busy: false,
        macs: vec![[2, 0, 0, 0, 0, 1]],
        wake_ready: true,
        remote_ready: true,
        codecs: vec![Codec::H264],
    };
    endpoint.send(Command::SetHostState(state.clone()));
    let mut pc = Pc {
        endpoint,
        state,
        windows: Some(true),
        asked: None,
        phone: None,
        helper: None,
        helpers: Vec::new(),
        file: Vec::new(),
        app: None,
    };
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let _ = orders.send(Box::new(move |pc: &mut Pc| pc.obey(&line)));
        }
        std::process::exit(0);
    });
    while let Ok(work) = inbox.recv() {
        work(&mut pc);
    }
}

struct Pc {
    endpoint: Endpoint,
    state: HostState,
    /// Lo que se contesta en Windows a quien quiere unirse, y la pregunta que espera respuesta.
    windows: Option<bool>,
    asked: Option<u32>,
    phone: Option<DeviceId>,
    helper: Option<DeviceId>,
    /// Los que presentó un PC, y qué PC: solo si este equipo es un celular.
    helpers: Vec<(DeviceId, DeviceId)>,
    file: Vec<u8>,
    /// La app que da a quien se la pida. Sin ella calla, como un PC que se quedara colgado.
    app: Option<Vec<u8>>,
}

impl Pc {
    fn attend(&mut self, event: Event) {
        match event {
            Event::PairingApproval { token, .. } => {
                self.asked = Some(token);
                self.decide();
            }
            Event::PeerUpdated { peer, .. } => match (peer.kind, peer.via) {
                (DeviceKind::Watcher, Some(pc)) => self.helpers.push((peer.id, pc)),
                (DeviceKind::Watcher, None) => self.helper = Some(peer.id),
                (DeviceKind::Phone, None) => self.phone = Some(peer.id),
                _ => {}
            },
            // Un ayudante de mentira: dice que sí, pero no enciende nada.
            Event::Signal { peer, msg_id, body: SignalBody::Wake { .. } } => {
                let body = SignalBody::WakeAck { request: msg_id, sent: true };
                self.endpoint.send(Command::Signal { peer, body });
            }
            Event::Bulk { peer, msg: BulkMsg::WantApp } => {
                let Some(app) = &self.app else { return };
                let (version, size) = (self.state.app_version.clone(), app.len() as u64);
                self.endpoint.send(Command::Bulk { peer, msg: BulkMsg::OfferApp { id: APP, version, size } });
            }
            Event::Bulk { peer, msg: BulkMsg::Accept { id } } => {
                let content = self.app.as_ref().filter(|_| id == APP).unwrap_or(&self.file);
                for (i, data) in content.chunks(CHUNK).enumerate() {
                    let msg = BulkMsg::Chunk { id, offset: (i * CHUNK) as u64, data: data.to_vec() };
                    self.endpoint.send(Command::Bulk { peer, msg });
                }
                self.endpoint.send(Command::Bulk { peer, msg: BulkMsg::Done { id } });
            }
            // Lo que comparte la persona. Los que no lo entienden callan, y el celular lo sabe por su versión.
            Event::Bulk { peer, msg: BulkMsg::Text { id, .. } } => {
                self.endpoint.send(Command::Bulk { peer, msg: BulkMsg::Accept { id } });
            }
            _ => {}
        }
    }

    fn decide(&mut self) {
        let Some(yes) = self.windows else { return };
        if let Some(token) = self.asked.take() {
            self.endpoint.send(Command::ApprovePairing { token, yes });
        }
    }

    fn obey(&mut self, line: &str) {
        let (order, rest) = line.split_once(' ').unwrap_or((line, ""));
        match order {
            "invitar" => return self.endpoint.send(Command::BeginPairing { cable: rest == "cable" }),
            "cifras" => return self.endpoint.send(Command::PairingNumber { digits: rest.into() }),
            "windows" => {
                self.windows = (rest != "calla").then_some(rest == "si");
                return self.decide();
            }
            "unirse" => {
                return self.endpoint.send(Command::AcceptInvite { text: rest.into(), cable: false });
            }
            "echar-ayudante" => {
                let Some(peer) = self.helper else { return eprintln!("aún no hay ayudante") };
                return self.endpoint.send(Command::Forget { peer });
            }
            "encender" => {
                for &(peer, target) in &self.helpers {
                    let body = SignalBody::Wake { target, macs: vec![[2, 0, 0, 0, 0, 1]] };
                    self.endpoint.send(Command::Signal { peer, body });
                }
                return;
            }
            "corte" => return self.endpoint.simulate_cut(rest == "si"),
            // Con una versión mayor el celular la ofrece, y la app es ese archivo.
            "version" => {
                self.state.app_version = rest.into();
                return self.endpoint.send(Command::SetHostState(self.state.clone()));
            }
            "app" => return self.app = std::fs::read(rest).ok(),
            // Vacía, sabe que no puede mostrar su pantalla.
            "codecs" => {
                self.state.codecs = if rest == "ninguno" { Vec::new() } else { vec![Codec::H264] };
                return self.endpoint.send(Command::SetHostState(self.state.clone()));
            }
            "salir" => std::process::exit(0),
            _ => {}
        }
        let Some(peer) = self.phone else { return eprintln!("aún no hay celular") };
        let ctl = |msg| Command::Ctl { peer, msg };
        self.endpoint.send(match order {
            "llamar" => Command::Call { peer, want: SessionWant { view_pc: false, view_phone: true } },
            "mirar" => ctl(CtlMsg::StartView(ViewRequest::new(StreamKind::PhoneScreen))),
            "dejar" => ctl(CtlMsg::StopView { stream: StreamKind::PhoneScreen }),
            "echar" => {
                let reason = StreamEndReason::StoppedLocally;
                ctl(CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason })
            }
            "sin-imagen" => {
                let why = if rest == "apagada" { NoPicture::NoScreen } else { NoPicture::NoEncoder };
                self.endpoint.send(ctl(CtlMsg::NoPicture { why }));
                let reason = StreamEndReason::Failed;
                ctl(CtlMsg::StreamEnded { stream: StreamKind::PcScreen, reason })
            }
            "copiar" => ctl(CtlMsg::Clipboard { text: rest.into() }),
            "escribir" => ctl(CtlMsg::TypeText { text: rest.into() }),
            "tocar" => {
                let pos = Point { x: 9, y: 9 };
                Command::Input {
                    peer,
                    events: vec![InputEvent::Touch { id: 0, phase: TouchPhase::Down, pos }],
                }
            }
            "archivo" => {
                self.file = (0..rest.parse().unwrap_or(0)).map(|i: u32| (i % 251) as u8).collect();
                let size = self.file.len() as u64;
                Command::Bulk { peer, msg: BulkMsg::Offer { id: FILE, name: "foto año.bin".into(), size } }
            }
            "olvidar" => Command::Forget { peer },
            "desconectar" => Command::Disconnect { peer },
            "apagarse" => {
                Command::Farewell { reason: FarewellReason::Shutdown, wait: Duration::from_millis(300) }
            }
            other => return eprintln!("orden desconocida: {other}"),
        });
    }
}

fn tell(event: &Event) {
    if matches!(event, Event::Stats { .. } | Event::Video { .. } | Event::BitrateTarget { .. }) {
        return;
    }
    let detail = format!("{event:?}");
    let name = detail.split([' ', '{']).next().unwrap_or_default();
    let text = match event {
        Event::Invite { text, .. } => text.clone(),
        _ => detail.clone(),
    };
    println!("{}", serde_json::json!({ "suceso": name, "texto": text }));
}
