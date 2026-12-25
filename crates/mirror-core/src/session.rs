//! Una conexión cifrada entre dos equipos, sin E/S propia: quien la usa mueve los
//! datagramas y el tiempo, y por eso se puede probar entera con una red simulada.
//!
//! Tras cada llamada con efecto (`start`, `receive`, `tick`, `send_*`...) hay que
//! llamar a [`Session::poll`] hasta que devuelva [`SessionOutput::Wait`].
//!
//! Los mensajes [`RtMsg`] y los trozos reenviados viajan por un flujo RTP propio
//! y no por un canal SCTP: con pérdidas, el control de congestión de SCTP retiene
//! hasta un segundo incluso los mensajes que no se reenvían.

mod link;
mod messages;
mod outgoing;
mod pacer;
mod paths;
mod queue;
mod rate;

use crate::api::{FrameArrival, LinkStats};
use crate::clock::mono_us;
use crate::input::{InputReceiver, InputSender};
use crate::sync::ClockSync;
use crate::video::{double_gap_us, Assembled, Assembler, SLOW_RTT_US};
use link::{scramble, Lane, Link, LinkOutput};
use messages::{Inbox, Latest, Outbox};
use mirror_proto::ipc::{AudioPacket, VideoPacket};
use mirror_proto::session::*;
use mirror_proto::signal::{IceCandidate, IceParams, SessionId};
use mirror_proto::{decode, encode};
use outgoing::Outgoing;
use pacer::{Pacer, Packet};
use queue::Echo;
use rate::{Meter, Order, RateControl};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Al conectar, varias medidas del reloj seguidas; después, a un ritmo que siga
/// los cambios de retardo de la red.
const FIRST_PINGS: u32 = 8;
const FIRST_PING_INTERVAL: Duration = Duration::from_millis(50);
const PING_INTERVAL: Duration = Duration::from_millis(500);
/// Mientras se envía video, los pings también vigilan la cola de la red.
const VIDEO_PING_INTERVAL: Duration = Duration::from_millis(50);
/// Más espera que esta en la salida es retraso puro: se omiten cuadros.
const MAX_OUTPUT_DELAY: Duration = Duration::from_millis(100);
const MAX_PINGS_IN_FLIGHT: usize = 64;
/// Paquetes de un cuadro que se le entregan juntos a str0m. Los saca por orden de llegada:
/// con el cuadro entero delante, una tecla esperaría a que saliera todo.
const VIDEO_STEP: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("la sesión ya se había iniciado")]
    AlreadyStarted,
    #[error("parámetros de conexión no válidos: {0}")]
    Params(String),
}

#[derive(Debug)]
pub enum SessionOutput {
    /// Datagrama por enviar desde la dirección local `source`.
    Transmit {
        source: SocketAddr,
        destination: SocketAddr,
        data: Vec<u8>,
    },
    Event(SessionEvent),
    /// No hay nada más hasta entonces, salvo que llegue algo antes.
    Wait(Instant),
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    Connected {
        remote: SocketAddr,
        local: SocketAddr,
    },
    PathChanged {
        remote: SocketAddr,
        local: SocketAddr,
    },
    /// Terminó, por cualquiera de los dos lados. Es siempre el último evento.
    Closed,
    /// En orden y nunca sin el cuadro del que depende. Su `frame_id` es el de la red,
    /// que no tiene por qué coincidir con el que puso el codificador.
    Video {
        stream: StreamKind,
        packet: VideoPacket,
        arrival: FrameArrival,
    },
    /// Puede llegar desordenado o faltar: `seq` lo delata.
    Audio(AudioPacket),
    Ctl(CtlMsg),
    Bulk(BulkMsg),
    /// Cada evento una sola vez y en orden.
    Input(Vec<InputEvent>),
    Pointer(PointerState),
    TouchMove(Vec<TouchPoint>),
    Cursor(CursorPos),
    Report(RxReport),
    /// Quien recibe necesita un cuadro clave.
    KeyframeNeeded(StreamKind),
    /// Quien recibe no tiene estos cuadros, en la cuenta del codificador, ni los
    /// siguientes que dependan de ellos: el próximo debe apoyarse como mucho en
    /// `first - 1` o ser una clave. Incluye los avisos anteriores sin respuesta.
    FramesLost {
        stream: StreamKind,
        first: u32,
        last: u32,
    },
    /// Tasa a la que conviene codificar.
    BitrateTarget(u32),
}

/// Estados de los que solo importa el último.
#[derive(Clone, Copy)]
enum StateKind {
    Pointer,
    Touch,
    Cursor,
}

impl StateKind {
    fn of(msg: &RtMsg) -> Option<Self> {
        match msg {
            RtMsg::Pointer(_) => Some(Self::Pointer),
            RtMsg::TouchMove { .. } => Some(Self::Touch),
            RtMsg::Cursor(_) => Some(Self::Cursor),
            _ => None,
        }
    }
}

pub struct Session {
    id: SessionId,
    link: Link,
    /// El mismo instante en los dos relojes locales.
    epoch: (Instant, u64),
    now: Instant,
    events: VecDeque<SessionEvent>,
    connected: bool,
    closed: bool,
    last_received: Instant,

    /// La pantalla que envía este lado y la que recibe.
    streams: (StreamKind, StreamKind),
    outgoing: Outgoing,
    pacer: Pacer,
    /// Final del último cuadro. Repetirlo delata lo que se haya perdido cuando no le
    /// sigue otro cuadro que lo haga.
    tail: Latest,
    incoming: Assembler,
    last_shown: Option<u32>,
    /// Hubo video antes de conectar: se descartó y hay que empezar por una clave.
    dropped_video: bool,
    last_video: Option<Instant>,
    last_audio: Option<u32>,
    rate: RateControl,

    input_tx: InputSender,
    /// Desde cuándo hay entrada sin que el otro lado confirme nada nuevo.
    input_waiting_since: Option<Instant>,
    /// `None` cuando otra sesión ya continúa con la entrada de esta.
    input_rx: Option<InputReceiver>,
    /// Se continúa la entrada de otra sesión, pero aún no se sabe si el otro lado también.
    unsure_input: bool,
    clock: ClockSync,
    pings: VecDeque<u64>,
    pings_sent: u32,
    next_ping: Instant,
    /// Segundas copias de lo que no hay tiempo de repetir si se pierde.
    copies: VecDeque<(Instant, Lane, Arc<[u8]>)>,
    states: [Latest; 3],
    /// Último número recibido de cada estado.
    seen: [Option<u32>; 3],
    outboxes: [(u16, Outbox); 2],
    inboxes: [(u16, Inbox); 2],

    sent: Meter,
    received: Meter,
    received_bytes: u32,
    loss_pct: f32,
    frames_received: u32,
    frames_lost: u32,
}

impl Session {
    /// `id` tiene que ser el mismo en los dos lados. `controlling` es el que inicia:
    /// siempre el celular.
    pub fn new(id: SessionId, controlling: bool, start_bps: u32, now: Instant) -> Self {
        let (real, clock_us) = (Instant::now(), mono_us());
        let clock_us = clock_us
            .saturating_add(now.saturating_duration_since(real).as_micros() as u64)
            .saturating_sub(real.saturating_duration_since(now).as_micros() as u64);
        Self::with_clock(id, controlling, start_bps, now, clock_us)
    }

    /// Como [`Self::new`], con la hora del reloj monótono que corresponde a `now`.
    /// Sirve para simular dos equipos en un mismo proceso.
    pub fn with_clock(id: SessionId, controlling: bool, start_bps: u32, now: Instant, clock_us: u64) -> Self {
        let streams = if controlling {
            (StreamKind::PhoneScreen, StreamKind::PcScreen)
        } else {
            (StreamKind::PcScreen, StreamKind::PhoneScreen)
        };
        Self {
            id,
            link: Link::new(id, controlling, start_bps, now),
            epoch: (now, clock_us),
            now,
            events: VecDeque::new(),
            connected: false,
            closed: false,
            last_received: now,
            streams,
            outgoing: Outgoing::new(now),
            pacer: Pacer::new(now),
            tail: Latest::default(),
            incoming: Assembler::new(),
            last_shown: None,
            dropped_video: false,
            last_video: None,
            last_audio: None,
            rate: RateControl::new(start_bps, now),
            input_tx: InputSender::new(scramble(id)),
            input_waiting_since: None,
            input_rx: Some(InputReceiver::new()),
            unsure_input: false,
            clock: ClockSync::new(),
            pings: VecDeque::new(),
            pings_sent: 0,
            next_ping: now,
            copies: VecDeque::new(),
            states: Default::default(),
            seen: [None; 3],
            outboxes: [(CHANNEL_CTL, Outbox::default()), (CHANNEL_BULK, Outbox::default())],
            inboxes: [(CHANNEL_CTL, Inbox::default()), (CHANNEL_BULK, Inbox::default())],
            sent: Meter::new(now),
            received: Meter::new(now),
            received_bytes: 0,
            loss_pct: 0.0,
            frames_received: 0,
            frames_lost: 0,
        }
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    pub fn is_connected(&self) -> bool {
        self.connected && !self.closed
    }

    /// Ninguna dirección contesta y ya no se prueba ninguna: pasa a los dos segundos de
    /// empezar sin respuesta. Una sesión que aún no conectó ya no lo hará sin direcciones
    /// nuevas.
    pub fn lost_path(&self) -> bool {
        self.link.lost_path
    }

    /// Añade direcciones propias y devuelve lo que el otro lado necesita para
    /// conectar. Se puede repetir cuando aparezcan más.
    pub fn local_params(&mut self, candidates: &[(IceCandidate, SocketAddr)]) -> IceParams {
        self.link.local_params(candidates)
    }

    pub fn start(&mut self, remote: &IceParams, now: Instant) -> Result<(), SessionError> {
        self.now = self.now.max(now);
        self.link.start(remote, now)
    }

    pub fn add_remote_candidate(&mut self, candidate: IceCandidate) {
        self.link.add_remote_candidate(&candidate);
    }

    /// Si un datagrama es de esta sesión, y no de otra con el mismo equipo y por las
    /// mismas direcciones. `destination` es la dirección local concreta en la que llegó,
    /// no `0.0.0.0`.
    pub fn accepts(&self, source: SocketAddr, destination: SocketAddr, data: &[u8], now: Instant) -> bool {
        self.link.accepts(source, destination, data, now)
    }

    pub fn receive(&mut self, source: SocketAddr, destination: SocketAddr, data: &[u8], now: Instant) {
        self.now = self.now.max(now);
        if self.link.receive(source, destination, data, now) {
            self.last_received = self.now;
            self.received.add(data.len(), self.now);
            self.received_bytes = self.received_bytes.wrapping_add(data.len() as u32);
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.now = self.now.max(now);
    }

    pub fn poll(&mut self, now: Instant) -> SessionOutput {
        self.now = self.now.max(now);
        loop {
            if let Some(event) = self.events.pop_front() {
                return SessionOutput::Event(event);
            }
            match self.link.next(self.now) {
                LinkOutput::Transmit { source, destination, data } => {
                    self.sent.add(data.len(), self.now);
                    self.rate.sent(data.len(), self.now);
                    return SessionOutput::Transmit { source, destination, data };
                }
                LinkOutput::Wait(at) => {
                    if !self.run_timers() {
                        let wake = self.deadline().map_or(at, |own| own.min(at));
                        return SessionOutput::Wait(wake.max(self.now + Duration::from_micros(100)));
                    }
                }
                output => self.handle(output),
            }
        }
    }

    fn handle(&mut self, output: LinkOutput) {
        match output {
            LinkOutput::Connected => {
                self.connected = true;
                self.next_ping = self.now;
                if let Some((local, remote)) = self.link.path() {
                    self.events.push_back(SessionEvent::Connected { remote, local });
                }
                if std::mem::take(&mut self.dropped_video) {
                    self.events.push_back(SessionEvent::KeyframeNeeded(self.streams.0));
                }
            }
            LinkOutput::Path { source, destination } if self.connected => {
                self.rate.path_changed(self.now);
                self.events.push_back(SessionEvent::PathChanged { remote: destination, local: source })
            }
            LinkOutput::Rtp { lane, seq, timestamp, payload, at } => {
                self.receive_rtp(lane, seq, timestamp, payload, at)
            }
            LinkOutput::Message { channel, data } => self.receive_message(channel, &data),
            LinkOutput::KeyframeWanted => {
                if self.outgoing.key_wanted(self.rtt(), self.now) {
                    self.events.push_back(SessionEvent::KeyframeNeeded(self.streams.0));
                }
            }
            LinkOutput::Estimate(bps) => self.rate.estimated(bps, self.now),
            LinkOutput::Stats { rtt, loss } => {
                if let Some(rtt) = rtt {
                    self.clock.observe_rtt(rtt.as_micros().min(u32::MAX as u128) as u32);
                }
                self.loss_pct = loss * 100.0;
                self.rate.lost(loss);
            }
            LinkOutput::Closed => {
                self.closed = true;
                self.events.push_back(SessionEvent::Closed);
            }
            LinkOutput::Path { .. } | LinkOutput::Transmit { .. } | LinkOutput::Wait(_) => {}
        }
    }

    // --- Recepción ---

    fn receive_rtp(&mut self, lane: Lane, seq: u64, timestamp: u32, payload: Arc<[u8]>, at: Instant) {
        let at_us = self.clock_us(at);
        match lane {
            Lane::Video => {
                self.incoming.push(&payload, at_us);
                self.pump_incoming_video();
            }
            Lane::Resent => {
                self.incoming.push_resent(&payload, at_us);
                self.pump_incoming_video();
            }
            Lane::Audio => {
                let capture_us = self.clock.widen(timestamp, at_us).unwrap_or(timestamp as u64);
                let data = payload.to_vec();
                self.events.push_back(SessionEvent::Audio(AudioPacket { seq: seq as u32, capture_us, data }));
            }
            Lane::Rt => match decode::<RtMsg>(&payload) {
                Ok(msg) => self.receive_rt(msg, at_us),
                Err(e) => log::debug!("mensaje ilegible: {e}"),
            },
        }
    }

    fn receive_rt(&mut self, msg: RtMsg, at_us: u64) {
        match msg {
            RtMsg::Input { first_seq, events } => {
                // Relevada, aún puede llegar por aquí algo ya entregado. Se queda sin
                // confirmar: lo que falte vendrá por la sesión nueva.
                let Some(input_rx) = &mut self.input_rx else { return };
                if std::mem::take(&mut self.unsure_input) && first_seq == scramble(self.id) {
                    // La app del otro lado se reinició: su numeración no continúa la
                    // anterior, aunque por azar caiga cerca y parezca repetida.
                    *input_rx = InputReceiver::new();
                }
                let fresh = input_rx.receive(first_seq, events);
                let ack = input_rx.ack();
                self.write_rt(&ack);
                if !fresh.is_empty() {
                    self.events.push_back(SessionEvent::Input(fresh));
                }
            }
            RtMsg::InputAck { next_seq } => {
                if self.input_tx.ack(next_seq) {
                    self.input_waiting_since = (!self.input_tx.is_idle()).then_some(self.now);
                }
            }
            RtMsg::Pointer(state) => {
                if self.is_news(StateKind::Pointer, state.seq) {
                    self.events.push_back(SessionEvent::Pointer(state));
                }
            }
            RtMsg::TouchMove { seq, touches } => {
                if self.is_news(StateKind::Touch, seq) {
                    self.events.push_back(SessionEvent::TouchMove(touches));
                }
            }
            RtMsg::Cursor(cursor) => {
                if self.is_news(StateKind::Cursor, cursor.seq) {
                    self.events.push_back(SessionEvent::Cursor(cursor));
                }
            }
            RtMsg::Lost { stream, first, last } if stream == self.streams.0 => {
                self.rate.delivering();
                self.notify_loss(first, last);
            }
            RtMsg::Resend { stream, chunks } if stream == self.streams.0 => {
                self.rate.delivering();
                let repairs = self.outgoing.resend(&chunks, self.rate.target(), self.rtt(), self.now);
                for chunk in repairs.chunks {
                    self.write_doubled(Lane::Resent, chunk);
                }
                if let (Some(first), Some(newest)) = (repairs.hopeless, self.outgoing.newest()) {
                    self.notify_loss(first, newest);
                }
            }
            RtMsg::Lost { .. } | RtMsg::Resend { .. } => {}
            RtMsg::ClockPing { t0_us } => self.write_rt(&RtMsg::ClockPong {
                t0_us,
                t1_us: at_us,
                t2_us: self.clock_us(self.now),
                received_bytes: self.received_bytes,
            }),
            RtMsg::ClockPong { t0_us, t1_us, t2_us, received_bytes } => {
                // Solo cuentan las respuestas a preguntas propias.
                let Some(i) = self.pings.iter().position(|t0| *t0 == t0_us) else { return };
                self.pings.remove(i);
                if let Some(rtt_us) = self.clock.sample(t0_us, t1_us, t2_us, at_us) {
                    let at = self.instant(at_us);
                    self.rate.answered(Echo { at, rtt_us, remote_us: t1_us, received_bytes });
                }
            }
            RtMsg::Report(mut report) => {
                report.last_frame = self.outgoing.to_encoder(report.last_frame);
                self.events.push_back(SessionEvent::Report(report));
            }
        }
    }

    fn is_news(&mut self, kind: StateKind, seq: u32) -> bool {
        let seen = &mut self.seen[kind as usize];
        let news = seen.is_none_or(|last| seq.wrapping_sub(last) as i32 > 0);
        if news {
            *seen = Some(seq);
        }
        news
    }

    fn notify_loss(&mut self, first: u32, last: u32) {
        if let Some((first, last)) = self.outgoing.lost(first, last, self.rtt(), self.now) {
            self.events.push_back(SessionEvent::FramesLost { stream: self.streams.0, first, last });
        }
    }

    fn receive_message(&mut self, channel: u16, fragment: &[u8]) {
        let Some((_, inbox)) = self.inboxes.iter_mut().find(|(id, _)| *id == channel) else { return };
        let Some(message) = inbox.accept(fragment) else { return };
        let event = if channel == CHANNEL_CTL {
            decode(&message).map(SessionEvent::Ctl)
        } else {
            decode(&message).map(SessionEvent::Bulk)
        };
        match event {
            Ok(event) => self.events.push_back(event),
            Err(e) => log::debug!("mensaje ilegible en el canal {channel}: {e}"),
        }
    }

    /// Entrega lo que ya esté armado y pide lo que falte. Devuelve si hizo algo.
    fn pump_incoming_video(&mut self) -> bool {
        let (now_us, rtt_us) = (self.clock_us(self.now), self.clock.rtt_us());
        let stream = self.streams.1;
        let mut busy = false;
        while let Some(item) = self.incoming.poll(now_us, rtt_us) {
            busy = true;
            match item {
                Assembled::Frame { mut packet, first_us, complete_us } => {
                    let skipped = self.last_shown.map_or(0, |last| packet.frame_id.wrapping_sub(last) - 1);
                    self.last_shown = Some(packet.frame_id);
                    self.frames_lost = self.frames_lost.wrapping_add(skipped);
                    self.frames_received = self.frames_received.wrapping_add(1);
                    let captured = self.clock.widen(packet.capture_us as u32, first_us);
                    if let Some(captured) = captured {
                        packet.capture_us = captured;
                        packet.encoded_us = captured;
                    }
                    let arrival = FrameArrival {
                        first_packet_us: first_us,
                        complete_us,
                        captured_local_us: captured.and_then(|us| self.clock.to_local(us)),
                    };
                    self.events.push_back(SessionEvent::Video { stream, packet, arrival });
                }
                Assembled::Lost { first, last } => {
                    self.write_doubled(Lane::Rt, encode(&RtMsg::Lost { stream, first, last }).into())
                }
                Assembled::KeyframeNeeded => self.link.request_keyframe(),
            }
        }
        loop {
            let chunks = self.incoming.missing(now_us, rtt_us);
            if chunks.is_empty() {
                return busy;
            }
            busy = true;
            self.write_rt(&RtMsg::Resend { stream, chunks });
        }
    }

    // --- Envío ---

    /// Antes de conectar, los cuadros se descartan; al conectar se pide una clave.
    pub fn send_video(&mut self, stream: StreamKind, packet: &VideoPacket, now: Instant) {
        self.now = self.now.max(now);
        if stream != self.streams.0 {
            log::debug!("esta sesión no envía {stream:?}");
            return;
        }
        if !self.is_connected() {
            self.dropped_video = true;
            return;
        }
        let held = self.video_held();
        if self.last_video.is_none_or(|at| self.now > at + PING_INTERVAL) {
            // Tras el reposo hay que volver a medir la red cuanto antes.
            self.next_ping = self.now;
        }
        self.last_video = Some(self.now);
        let chunks = self.outgoing.prepare(stream, packet, held, self.now);
        let timestamp = (packet.capture_us.wrapping_mul(9) / 100) as u32;
        let count = chunks.len();
        for (i, payload) in chunks.into_iter().enumerate() {
            self.pacer.push(Packet { timestamp, last_of_frame: i + 1 == count, payload }, self.now);
        }
    }

    /// Si la red o la propia salida van tan atrasadas que otro cuadro solo sumaría
    /// retraso.
    fn video_held(&self) -> bool {
        let waiting = self.pacer.waiting_since();
        self.rate.holds(self.now) || waiting.is_some_and(|since| self.now > since + MAX_OUTPUT_DELAY)
    }

    pub fn send_audio(&mut self, packet: &AudioPacket, now: Instant) {
        self.now = self.now.max(now);
        if !self.is_connected() {
            return;
        }
        // Un hueco en el origen debe verse como hueco al otro lado.
        let step = self.last_audio.map_or(1, |last| packet.seq.wrapping_sub(last));
        self.last_audio = Some(packet.seq);
        self.link.skip(Lane::Audio, if (1..1_000).contains(&step) { step - 1 } else { 0 });
        self.link.write(Lane::Audio, packet.capture_us as u32, false, packet.data.as_slice().into());
    }

    /// Fiable y en orden. Se puede llamar antes de conectar.
    pub fn send_ctl(&mut self, msg: &CtlMsg) {
        if !self.outboxes[0].1.push(&encode(msg)) {
            log::warn!("mensaje de control descartado: demasiado grande o cola llena");
        }
    }

    /// `false` si aún no cabe: hay que reintentar con el mismo mensaje.
    pub fn send_bulk(&mut self, msg: &BulkMsg) -> bool {
        self.outboxes[1].1.is_empty() && self.outboxes[1].1.push(&encode(msg))
    }

    /// Se repite hasta que el otro lado la confirme.
    pub fn send_input(&mut self, events: Vec<InputEvent>) {
        // Un movimiento repetido no debe llegar después de levantar el dedo.
        if events.iter().any(|e| matches!(e, InputEvent::Touch { .. })) {
            self.states[StateKind::Touch as usize].clear();
        }
        events.into_iter().for_each(|event| self.input_tx.push(event));
        self.watch_input();
    }

    fn watch_input(&mut self) {
        if !self.input_tx.is_idle() {
            self.input_waiting_since.get_or_insert(self.now);
        }
    }

    /// Cuánto lleva la entrada sin que el otro lado confirme nada nuevo. Delata que lo
    /// que sale de aquí no llega, aunque sigan llegando cosas de allí.
    pub fn input_waiting(&self, now: Instant) -> Duration {
        self.input_waiting_since.map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    /// Lo que quede por enviar sale en la próxima vuelta: no habrá otra.
    pub fn hurry_input(&mut self) {
        self.input_tx.hurry();
    }

    /// Se cortó la red: lo que el usuario pulsó y no consta que llegara ya no debe
    /// ejecutarse. En su lugar queda la orden de soltarlo todo.
    pub fn discard_input(&mut self) {
        self.states[StateKind::Touch as usize].clear();
        self.input_tx.discard();
        self.input_waiting_since = None;
        self.watch_input();
    }

    /// Mensaje suelto, sin garantía de entrega. Los de estado (puntero, dedos y
    /// cursor) se repiten unas pocas veces si no les sigue otro.
    pub fn send_rt(&mut self, msg: &RtMsg) {
        if !self.is_connected() {
            return;
        }
        let payload = encode(msg);
        self.link.write(Lane::Rt, 0, false, payload.as_slice().into());
        if let Some(kind) = StateKind::of(msg) {
            self.states[kind as usize].set(payload, self.now);
        }
    }

    /// Envía ahora y, si el retardo no deja tiempo para repetir, también una copia
    /// un poco después.
    fn write_doubled(&mut self, lane: Lane, payload: Arc<[u8]>) {
        let rtt_us = self.clock.rtt_us();
        if rtt_us > SLOW_RTT_US {
            let at = self.now + Duration::from_micros(double_gap_us(rtt_us));
            self.copies.push_back((at, lane, payload.clone()));
        }
        self.link.write(lane, 0, false, payload);
    }

    fn write_rt(&mut self, msg: &RtMsg) {
        self.link.write(Lane::Rt, 0, false, encode(msg).into());
    }

    /// El decodificador empezó de cero: descarta lo pendiente y pide una clave.
    pub fn request_keyframe(&mut self, stream: StreamKind) {
        if stream == self.streams.1 {
            self.incoming.restart();
        }
    }

    /// Lo que admite la red según lo medido hasta ahora, sin contar los límites.
    pub fn capacity(&self) -> u32 {
        self.rate.capacity()
    }

    /// Límites de [`SessionEvent::BitrateTarget`].
    pub fn set_bitrate_limits(&mut self, min_bps: u32, max_bps: u32) {
        self.rate.set_limits(min_bps, max_bps);
    }

    // --- Tiempo ---

    /// Hace lo que toque por tiempo. Devuelve si produjo algo.
    fn run_timers(&mut self) -> bool {
        if !self.is_connected() {
            return false;
        }
        let mut busy = self.pump_incoming_video();
        let (now_us, rtt_us) = (self.clock_us(self.now), self.clock.rtt_us());
        while let Some(msg) = self.input_tx.due(now_us, rtt_us) {
            self.write_rt(&msg);
            busy = true;
        }
        for _ in 0..VIDEO_STEP {
            let Some(packet) = self.pacer.next(self.rate.capacity(), self.now) else { break };
            if packet.last_of_frame {
                self.tail.set(packet.payload.to_vec(), self.now);
            }
            self.rate.sent_video(packet.payload.len(), self.now);
            self.link.write(Lane::Video, packet.timestamp, packet.last_of_frame, packet.payload);
            busy = true;
        }
        if let Some(payload) = self.tail.due(self.now) {
            self.link.write(Lane::Video, 0, true, payload.into());
            busy = true;
        }
        while self.copies.front().is_some_and(|(at, ..)| *at <= self.now) {
            if let Some((_, lane, payload)) = self.copies.pop_front() {
                self.link.write(lane, 0, false, payload);
                busy = true;
            }
        }
        for kind in 0..self.states.len() {
            if let Some(payload) = self.states[kind].due(self.now) {
                self.link.write(Lane::Rt, 0, false, payload.into());
                busy = true;
            }
        }
        if self.next_ping <= self.now {
            self.ping(now_us);
            busy = true;
        }
        let [(ctl, control), (bulk, files)] = &mut self.outboxes;
        busy |= control.flush(|fragment| self.link.send_message(*ctl, fragment));
        busy |= files.flush(|fragment| {
            let in_flight = self.link.unconfirmed(*bulk);
            self.rate.allows_file(fragment.len(), in_flight, self.now)
                && self.link.send_message(*bulk, fragment)
        });
        if let Some(bps) = self.rate.poll(self.now) {
            self.events.push_back(SessionEvent::BitrateTarget(bps));
            busy = true;
        }
        if self.last_video.is_some() {
            busy |= self.steer_outgoing_video();
        }
        busy
    }

    fn steer_outgoing_video(&mut self) -> bool {
        let mut busy = false;
        while let Some(order) = self.rate.order(self.now) {
            match order {
                Order::Want(bps) => self.link.set_wanted_bps(bps),
                Order::Restart(bps) => self.link.reset_estimate(bps),
            }
            busy = true;
        }
        if !self.video_held() {
            if let Some((first, last)) = self.outgoing.skipped(self.now) {
                let stream = self.streams.0;
                self.events.push_back(if self.outgoing.needs_key() {
                    SessionEvent::KeyframeNeeded(stream)
                } else {
                    SessionEvent::FramesLost { stream, first, last }
                });
                busy = true;
            }
        }
        busy
    }

    fn ping(&mut self, now_us: u64) {
        self.pings_sent += 1;
        let sending =
            self.last_video.is_some_and(|at| self.now < at + PING_INTERVAL) || !self.outboxes[1].1.is_empty();
        self.next_ping = self.now
            + match () {
                _ if self.pings_sent < FIRST_PINGS => FIRST_PING_INTERVAL,
                _ if sending => VIDEO_PING_INTERVAL,
                _ => PING_INTERVAL,
            };
        if self.pings.len() == MAX_PINGS_IN_FLIGHT {
            self.pings.pop_front();
        }
        self.pings.push_back(now_us);
        self.rate.asked(self.now);
        self.write_rt(&RtMsg::ClockPing { t0_us: now_us });
    }

    fn deadline(&self) -> Option<Instant> {
        if !self.is_connected() {
            return None;
        }
        let own = [self.input_tx.deadline_us(), self.incoming.deadline_us()];
        let own = own.into_iter().flatten().map(|us| self.instant(us));
        let states = self.states.iter().chain([&self.tail]).filter_map(Latest::deadline);
        let resume = self.rate.resumes_at().filter(|at| *at > self.now);
        let skip = self.outgoing.skip_deadline().filter(|at| *at > self.now);
        let copy = self.copies.front().map(|(at, ..)| *at);
        let others = [self.rate.deadline(), resume, skip, copy, self.pacer.deadline(), Some(self.next_ping)];
        own.chain(states).chain(others.into_iter().flatten()).min()
    }

    fn rtt(&self) -> Duration {
        Duration::from_micros(self.clock.rtt_us() as u64)
    }

    /// Hora del reloj monótono local, la de [`mono_us`].
    fn clock_us(&self, at: Instant) -> u64 {
        let (base, base_us) = self.epoch;
        base_us + at.saturating_duration_since(base).as_micros() as u64
    }

    fn instant(&self, clock_us: u64) -> Instant {
        let (base, base_us) = self.epoch;
        base + Duration::from_micros(clock_us.saturating_sub(base_us))
    }

    // --- Estado ---

    pub fn stats(&self) -> LinkStats {
        LinkStats {
            rtt_us: self.clock.rtt_us(),
            target_bps: self.rate.target(),
            sent_bps: self.sent.bps(self.now),
            received_bps: self.received.bps(self.now),
            loss_pct: self.loss_pct,
            frames_received: self.frames_received,
            frames_lost: self.frames_lost,
        }
    }

    /// Tiempo desde el último datagrama válido del otro lado. Con la conexión viva
    /// llega al menos uno cada 300 ms, aunque no haya nada que transmitir.
    pub fn silence(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_received)
    }

    /// Avisa al otro lado y termina. Falta vaciar [`Self::poll`].
    pub fn close(&mut self) {
        self.link.close();
    }

    /// Continúa la entrada de la sesión que esta releva con el mismo equipo: lo que
    /// no se confirmó se envía por aquí y nada se entrega dos veces. Hay que
    /// llamarlo en los dos lados al recibir [`SessionEvent::Connected`], antes de
    /// seguir con [`Self::poll`]. La relevada ya no entrega ninguna entrada.
    ///
    /// Sirve aunque la anterior ya se haya cerrado, y hace falta: su aviso de cierre puede
    /// llegar antes de que esta conecte. No hay que soltarla hasta entonces.
    pub fn take_over_input(&mut self, previous: &mut Self) {
        let Some(input_rx) = previous.input_rx.take() else { return };
        self.input_rx = Some(input_rx);
        self.unsure_input = true;
        let mut input = std::mem::replace(&mut previous.input_tx, InputSender::new(0));
        self.input_tx.take_pending().for_each(|event| input.push(event));
        input.restart();
        self.input_tx = input;
        self.input_waiting_since = None;
        self.watch_input();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receives(session: &mut Session, first_seq: u32, codes: std::ops::Range<u16>) -> Vec<InputEvent> {
        let events = codes.map(|code| InputEvent::Key { code: KeyCode(code), down: true }).collect();
        session.receive_rt(RtMsg::Input { first_seq, events }, 0);
        let delivered = session.events.drain(..).filter_map(|event| match event {
            SessionEvent::Input(events) => Some(events),
            _ => None,
        });
        delivered.flatten().collect()
    }

    /// La numeración de una app recién abierta puede caer, por azar, justo detrás de la
    /// que llevaba antes de cerrarse. Tomada por repetida, esa sesión se quedaría sin
    /// teclado ni ratón.
    #[test]
    fn una_app_reiniciada_no_parece_repetir_entrada_vieja() {
        let now = Instant::now();
        let open = |id| Session::with_clock(id, false, 1_000_000, now, 0);
        let (mut old, old_first) = (open(1), scramble(1));
        assert_eq!(receives(&mut old, old_first, 0..10).len(), 10);
        let near = |id: &u64| (old_first + 10).wrapping_sub(scramble(*id)) < 5_000;
        let id = (2..).find(near).unwrap();
        let mut new = open(id);
        new.take_over_input(&mut old);
        assert_eq!(receives(&mut new, scramble(id), 20..23).len(), 3);
        assert_eq!(receives(&mut new, scramble(id), 20..25).len(), 2, "y desde ahí, sin repetir");
        assert!(receives(&mut old, old_first, 0..12).is_empty(), "la relevada ya no entrega nada");

        // Si la app es la misma, continúa por donde iba.
        let (mut old, mut new) = (open(1), open(id));
        receives(&mut old, old_first, 0..10);
        old.send_input(vec![InputEvent::ReleaseAll]);
        for time in [1_000_000, 2_000_000] {
            // La segunda vez ya no hay nada que relevar.
            new.take_over_input(&mut old);
            let expected = RtMsg::Input { first_seq: old_first, events: vec![InputEvent::ReleaseAll] };
            assert_eq!(new.input_tx.due(time, 0), Some(expected));
        }
        assert_eq!(receives(&mut new, old_first + 5, 5..12).len(), 2);
    }
}
