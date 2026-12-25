//! Envoltorio de str0m: ICE, DTLS, SRTP y SCTP. El resto de la sesión no conoce
//! sus tipos ni sus reglas; la principal es vaciar su salida después de cada
//! cambio y antes del siguiente.

use super::paths::{End, Path, Paths};
use super::SessionError;
use mirror_proto::session::{CHANNEL_BULK, CHANNEL_CTL};
use mirror_proto::signal::{self, IceCandidate, IceParams, SessionId};
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::bwe::{Bitrate, BweKind};
use str0m::channel::{ChannelConfig, ChannelId, Reliability, SctpInitData};
use str0m::config::{DtlsVersion, Fingerprint};
use str0m::format::{Codec, FormatParams};
use str0m::ice::IceCreds;
use str0m::media::{Frequency, KeyframeRequestKind, MediaKind, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, RtpWrite, Ssrc};
use str0m::{Candidate, CandidateKind, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

/// Adelantarse esto evita despertar al hilo otra vez por casi nada.
const SLACK: Duration = Duration::from_micros(250);
const MAX_WAIT: Duration = Duration::from_secs(1);
/// Vueltas seguidas sin producir nada antes de ceder el hilo.
const MAX_IDLE_STEPS: usize = 64;
const MAX_FAILURES: u32 = 20;
/// Pánicos de str0m que se toleran en este tiempo.
const MAX_CRASHES: u32 = 5;
const CRASH_MEMORY: Duration = Duration::from_secs(10);
/// Direcciones desde las que el otro equipo ya se identificó.
const MAX_SOURCES: usize = 16;
/// Direcciones del otro equipo.
const MAX_REMOTES: usize = 64;
/// Lo que aún no confirma el otro lado entre todos los canales.
const MAX_BUFFERED: usize = 1024 * 1024;
/// Dirección desde la que no puede llegar nada.
const NOWHERE: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    Video,
    Audio,
    Rt,
    Resent,
}

const VIDEO_REPAIR_PT: u8 = 97;

impl Lane {
    const ALL: [Self; 4] = [Self::Video, Self::Audio, Self::Rt, Self::Resent];

    fn payload_type(self) -> Pt {
        Pt::from(match self {
            Self::Video => 96,
            Self::Audio => 98,
            Self::Rt => 99,
            Self::Resent => 100,
        })
    }

    fn from_payload_type(pt: Pt) -> Option<Self> {
        Self::ALL.into_iter().find(|lane| lane.payload_type() == pt)
    }

    /// Los mensajes y los reenvíos comparten flujo.
    fn stream(self) -> usize {
        match self {
            Self::Video => 0,
            Self::Audio => 1,
            Self::Rt | Self::Resent => 2,
        }
    }
}

/// Marca que llevan a la vista los datagramas de una sesión.
///
/// Cuando una sesión releva a otra entre los mismos equipos, las dos usan las mismas
/// direcciones. str0m reparte por el origen, y cada una se quedaría con lo de la otra:
/// la nueva no llegaría a conectar mientras viviera la vieja. En RTP y RTCP la marca va
/// en el SSRC; en DTLS, detrás; lo de ICE se reconoce por sus credenciales.
#[derive(Clone, Copy)]
struct Tag(u32);

impl Tag {
    const LEN: usize = 4;
    /// Bits del SSRC que distinguen los flujos de una misma sesión.
    const FLOW_MASK: u32 = 0xF;
    /// Reenvíos del video, después de los flujos de [`Lane::stream`].
    const REPAIR: usize = 3;

    /// Sin negociación, ambos lados deducen los SSRC de la sesión y de quién controla.
    fn ssrc(self, controlling: bool, stream: usize) -> Ssrc {
        let flow = 1 + stream as u32 + if controlling { 8 } else { 0 };
        Ssrc::from(self.0 & !Self::FLOW_MASK | flow)
    }

    fn is_on(self, data: &[u8]) -> bool {
        if is_dtls(data) {
            return data.ends_with(&self.0.to_be_bytes());
        }
        // El SSRC de quien envía: al final de la cabecera RTP, o tras la primera de RTCP.
        let is_rtcp = data.get(1).is_some_and(|b| (64..96).contains(&(b & 0x7F)));
        let ssrc = data.get(if is_rtcp { 4 } else { 8 }..).and_then(|rest| rest.first_chunk());
        ssrc.is_some_and(|b| (u32::from_be_bytes(*b) ^ self.0) & !Self::FLOW_MASK == 0)
    }
}

/// Un número propio de cada sesión, igual en los dos lados. Los de dos sesiones quedan
/// lejos uno de otro aunque sus identificadores sean correlativos.
pub(super) fn scramble(id: SessionId) -> u32 {
    (id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as u32
}

pub(super) enum LinkOutput {
    Transmit { source: SocketAddr, destination: SocketAddr, data: Vec<u8> },
    Connected,
    Path { source: SocketAddr, destination: SocketAddr },
    Rtp { lane: Lane, seq: u64, timestamp: u32, payload: Arc<[u8]>, at: Instant },
    Message { channel: u16, data: Vec<u8> },
    KeyframeWanted,
    Estimate(u32),
    Stats { rtt: Option<Duration>, loss: f32 },
    Closed,
    Wait(Instant),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    /// Falta entregar lo último que quede por salir.
    Closing,
    Closed,
}

pub(super) struct Link {
    rtc: Rtc,
    tag: Tag,
    controlling: bool,
    snap: Option<SctpInitData>,
    channels: Vec<(u16, ChannelId)>,
    next_seq: [u64; 3],
    /// Hora que ya conoce str0m; puede ir algo por delante de la real, porque
    /// cada paquete espaciado le consume un microsegundo.
    now: Instant,
    wake: Instant,
    ready: VecDeque<LinkOutput>,
    path: Option<Path>,
    /// ICE se rindió con todas las direcciones que conoce.
    pub lost_path: bool,
    paths: Paths,
    remotes: Vec<Candidate>,
    sources: Vec<SocketAddr>,
    flight: Flight,
    state: State,
    failures: u32,
    crashes: u32,
    crashed_at: Instant,
}

impl Link {
    pub fn new(id: SessionId, controlling: bool, start_bps: u32, now: Instant) -> Self {
        let tag = Tag(scramble(id));
        let mut config = RtcConfig::new()
            .set_rtp_mode(true)
            .clear_codecs()
            .clear_extension_map()
            .set_extension(1, Extension::TransportSequenceNumber)
            .set_dtls_version(DtlsVersion::Dtls13)
            .enable_bwe(Some(Bitrate::bps(start_bps as u64)))
            // La media de 3 s ocultaría una caída justo cuando hay que reaccionar.
            .set_bwe_smoothing(false)
            .set_sctp_max_buffered_amount(MAX_BUFFERED)
            .set_stats_interval(Some(Duration::from_millis(500)));
        // Con pérdidas, conectar depende sobre todo de cuánto se tarda en repetir. El
        // segundo valor es también el ritmo al que se comprueba que la vía sigue viva.
        config.set_initial_stun_rto(Duration::from_millis(50));
        config.set_max_stun_rto(Duration::from_millis(250));
        config.set_max_stun_retransmits(8);
        for lane in Lane::ALL {
            // En modo RTP str0m no mira el contenido: el códec solo fija el reloj.
            let (codec, clock, channels, repair) = match lane {
                Lane::Video => (Codec::H264, Frequency::NINETY_KHZ, None, Some(Pt::from(VIDEO_REPAIR_PT))),
                _ => (Codec::Opus, Frequency::FORTY_EIGHT_KHZ, Some(2), None),
            };
            let format = FormatParams::default();
            config.codec_config().add_config(lane.payload_type(), repair, codec, clock, channels, format);
        }
        let mut rtc = config.build(now);

        let mut api = rtc.direct_api();
        api.set_ice_controlling(controlling);
        api.enable_twcc_feedback();
        // El video propio va primero: str0m sondea la red con el primer medio.
        let medias = [("v0", controlling), ("v1", !controlling)];
        for (mid, sender) in medias {
            let mid = Mid::from(mid);
            api.declare_media(mid, MediaKind::Video);
            let (main, repair) = (tag.ssrc(sender, 0), Some(tag.ssrc(sender, Tag::REPAIR)));
            if sender == controlling {
                // Solo sirve de relleno para sondear: los reenvíos son propios.
                let stream = api.declare_stream_tx(main, repair, mid, None);
                stream.set_rtx_cache(200, MAX_WAIT, None);
                stream.set_unpaced(true);
            } else {
                api.expect_stream_rx(main, repair, mid, None).suppress_nack(true);
            }
        }
        for (mid, stream) in [("a0", 1), ("d0", 2)] {
            let mid = Mid::from(mid);
            api.declare_media(mid, MediaKind::Audio);
            api.declare_stream_tx(tag.ssrc(controlling, stream), None, mid, None).set_unpaced(true);
            api.expect_stream_rx(tag.ssrc(!controlling, stream), None, mid, None).suppress_nack(true);
        }
        let channels = [CHANNEL_CTL, CHANNEL_BULK]
            .into_iter()
            .map(|id| {
                let config = ChannelConfig {
                    ordered: true,
                    reliability: Reliability::Reliable,
                    negotiated: Some(id),
                    ..Default::default()
                };
                (id, api.create_data_channel(config))
            })
            .collect();

        Self {
            rtc,
            tag,
            controlling,
            snap: Some(SctpInitData::new()),
            channels,
            next_seq: [1; 3],
            now,
            wake: now,
            ready: VecDeque::new(),
            path: None,
            lost_path: false,
            paths: Paths::default(),
            remotes: Vec::new(),
            sources: Vec::new(),
            flight: Flight::new(),
            state: State::Open,
            failures: 0,
            crashes: 0,
            crashed_at: now,
        }
    }

    pub fn local_params(&mut self, candidates: &[(IceCandidate, SocketAddr)]) -> IceParams {
        self.settle();
        let mut accepted = Vec::new();
        for (candidate, base) in candidates {
            let base = canonical(*base);
            // str0m descarta lo que llega a una dirección que no conoce como propia.
            if candidate.kind != signal::CandidateKind::Relay {
                if let Ok(host) = Candidate::host(base, Protocol::Udp) {
                    self.rtc.add_local_candidate(host);
                }
            }
            if let Some(local) = local_candidate(candidate, base) {
                if candidate.kind != signal::CandidateKind::Host {
                    self.rtc.add_local_candidate(local);
                }
                accepted.push(IceCandidate { addr: canonical(candidate.addr), kind: candidate.kind });
            }
        }
        let api = self.rtc.direct_api();
        let IceCreds { ufrag, pass } = api.local_ice_credentials();
        let mut fingerprint = [0; 32];
        let digest = &api.local_dtls_fingerprint().bytes;
        fingerprint[..digest.len().min(32)].copy_from_slice(&digest[..digest.len().min(32)]);
        let sctp_init = self.snap.as_mut().and_then(|snap| snap.local_init_chunk().ok()).unwrap_or_default();
        IceParams { ufrag, pwd: pass, fingerprint, sctp_init, candidates: accepted }
    }

    pub fn start(&mut self, remote: &IceParams, now: Instant) -> Result<(), SessionError> {
        let mut snap = self.snap.take().ok_or(SessionError::AlreadyStarted)?;
        let failed = |e: &dyn std::fmt::Display| SessionError::Params(e.to_string());
        snap.local_init_chunk().map_err(|e| failed(&e))?;
        snap.set_remote_init_chunk(remote.sctp_init.clone());
        self.settle();
        self.now = self.now.max(now);
        let mut api = self.rtc.direct_api();
        api.set_remote_ice_credentials(IceCreds { ufrag: remote.ufrag.clone(), pass: remote.pwd.clone() });
        api.set_remote_fingerprint(Fingerprint {
            hash_func: "sha-256".to_owned(),
            bytes: remote.fingerprint.to_vec(),
        });
        api.start_dtls(self.controlling).map_err(|e| failed(&e))?;
        api.start_sctp_with_snap(self.controlling, snap).map_err(|e| failed(&e))?;
        for candidate in &remote.candidates {
            self.add_remote(candidate);
        }
        self.hurry();
        Ok(())
    }

    pub fn add_remote_candidate(&mut self, candidate: &IceCandidate) {
        self.settle();
        self.add_remote(candidate);
        if self.snap.is_none() {
            self.hurry();
        }
    }

    fn add_remote(&mut self, candidate: &IceCandidate) {
        let (addr, kind) = (canonical(candidate.addr), str0m_kind(candidate.kind));
        let known = self.remotes.iter().any(|c| (c.addr(), c.kind()) == (addr, kind));
        if known || self.remotes.len() >= MAX_REMOTES || Candidate::host(addr, Protocol::Udp).is_err() {
            return;
        }
        let similar = |c: &&Candidate| c.kind() == kind && c.addr().is_ipv4() == addr.is_ipv4();
        let remote = remote_candidate(addr, kind, self.remotes.iter().filter(similar).count());
        self.rtc.add_remote_candidate(remote.clone());
        self.remotes.push(remote);
    }

    /// El agente ICE atiende un pendiente por llamada y pide 50 ms entre una y
    /// otra. Con varias direcciones por probar, eso retrasaría la conexión.
    fn hurry(&mut self) {
        for _ in 0..24 {
            self.settle();
            self.step(self.now);
        }
    }

    pub fn accepts(&self, source: SocketAddr, destination: SocketAddr, data: &[u8], now: Instant) -> bool {
        if self.state == State::Closed {
            return false;
        }
        let source = canonical(source);
        let accepts_from = |source: SocketAddr| {
            Receive::new(Protocol::Udp, source, canonical(destination), data)
                .is_ok_and(|input| self.rtc.accepts(&Input::Receive(now, input)))
        };
        if is_stun(data) {
            // Lo que viene de la dirección en uso, str0m lo da por suyo sin comprobar las
            // credenciales. Sin decirle de dónde viene, tiene que mirarlas.
            return accepts_from(NOWHERE);
        }
        // El otro lado puede terminar su comprobación antes que nosotros la nuestra;
        // rechazar entonces su DTLS costaría un segundo.
        self.tag.is_on(data) && (self.sources.contains(&source) || accepts_from(source))
    }

    /// Devuelve si el datagrama era de esta sesión.
    pub fn receive(
        &mut self,
        source: SocketAddr,
        destination: SocketAddr,
        data: &[u8],
        now: Instant,
    ) -> bool {
        if !self.accepts(source, destination, data, now) {
            return false;
        }
        let (source, destination) = (canonical(source), canonical(destination));
        if is_stun(data) {
            self.paths.heard((destination, source), now);
            if !self.sources.contains(&source) {
                self.sources.truncate(MAX_SOURCES - 1);
                self.sources.insert(0, source);
            }
        }
        let data = if is_dtls(data) {
            self.flight.answered = true;
            data.split_last_chunk::<{ Tag::LEN }>().map_or(data, |(record, _)| record)
        } else {
            data
        };
        self.settle();
        self.now = self.now.max(now);
        let rtc = &mut self.rtc;
        let result = catch_unwind(AssertUnwindSafe(|| {
            let input = Receive::new(Protocol::Udp, source, destination, data)?;
            rtc.handle_input(Input::Receive(now, input))
        }));
        match result {
            // Un datagrama corrupto da error, pero no estropea la conexión.
            Ok(Err(e)) => log::debug!("datagrama descartado: {e}"),
            Ok(Ok(())) => {}
            Err(_) => self.fail(),
        }
        true
    }

    /// Siguiente salida. Avanza el reloj de str0m cuanto haga falta hasta `now`.
    pub fn next(&mut self, now: Instant) -> LinkOutput {
        for _ in 0..MAX_IDLE_STEPS {
            if let Some(output) = self.ready.pop_front().or_else(|| self.pull()) {
                return output;
            }
            match self.state {
                State::Open => {}
                State::Closing => {
                    self.state = State::Closed;
                    return LinkOutput::Closed;
                }
                State::Closed => return LinkOutput::Wait(now + MAX_WAIT),
            }
            if self.repeat_flight(now) || self.switch_path(now) {
                continue;
            }
            if self.wake > now + SLACK {
                let wake = self.flight.repeat_at.map_or(self.wake, |at| at.min(self.wake));
                return LinkOutput::Wait(wake.min(now + MAX_WAIT));
            }
            self.step(self.wake.max(now));
        }
        LinkOutput::Wait(now + Duration::from_millis(1))
    }

    /// Avanza el reloj de str0m.
    pub fn step(&mut self, now: Instant) {
        self.settle();
        self.now = self.now.max(now);
        let (rtc, now) = (&mut self.rtc, self.now);
        match catch_unwind(AssertUnwindSafe(|| rtc.handle_input(Input::Timeout(now)))) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => self.count_failure(&e),
            Err(_) => self.fail(),
        }
    }

    /// Guarda todo lo que str0m tenga por entregar.
    fn settle(&mut self) {
        while let Some(output) = self.pull() {
            self.ready.push_back(output);
        }
    }

    fn pull(&mut self) -> Option<LinkOutput> {
        loop {
            if self.state == State::Closed {
                return None;
            }
            let rtc = &mut self.rtc;
            match catch_unwind(AssertUnwindSafe(|| rtc.poll_output())) {
                Ok(Ok(Output::Timeout(at))) => {
                    self.wake = at;
                    self.failures = 0;
                    return None;
                }
                Ok(Ok(Output::Transmit(t))) => {
                    return Some(self.transmit(t.source, t.destination, t.contents.into()));
                }
                Ok(Ok(Output::Event(event))) => {
                    if let Some(output) = self.translate(event) {
                        return Some(output);
                    }
                }
                Ok(Err(e)) => {
                    self.count_failure(&e);
                    self.wake = self.now + Duration::from_millis(1);
                    return None;
                }
                Err(_) => {
                    self.fail();
                    return None;
                }
            }
        }
    }

    fn count_failure(&mut self, error: &str0m::RtcError) {
        log::debug!("str0m: {error}");
        self.failures += 1;
        if !self.rtc.is_alive() || self.failures > MAX_FAILURES {
            self.state = State::Closing;
        }
    }

    /// str0m entró en pánico. El caso conocido, al montar un informe de recepción lleno
    /// (0.26, `twcc.rs`), solo pierde ese informe, y cerrar por eso cortaría una sesión
    /// sana. Si se repite, ya no es de fiar y se cierra, pero solo esta conexión.
    fn fail(&mut self) {
        if self.now > self.crashed_at + CRASH_MEMORY {
            self.crashes = 0;
        }
        self.crashes += 1;
        self.crashed_at = self.now;
        if self.crashes < MAX_CRASHES {
            log::warn!("str0m falló; la sesión sigue");
            self.wake = self.now + Duration::from_millis(1);
            return;
        }
        log::error!("str0m falló; se cierra la sesión");
        self.rtc.disconnect();
        self.state = State::Closing;
    }

    fn transmit(&mut self, source: SocketAddr, destination: SocketAddr, mut data: Vec<u8>) -> LinkOutput {
        if is_dtls(&data) {
            data.extend_from_slice(&self.tag.0.to_be_bytes());
            self.flight.sent(&data, self.now);
        }
        let new_path = !is_stun(&data) && self.path != Some((source, destination));
        let packet = LinkOutput::Transmit { source, destination, data };
        if !new_path {
            return packet;
        }
        self.path = Some((source, destination));
        self.ready.push_front(packet);
        LinkOutput::Path { source, destination }
    }

    fn translate(&mut self, event: Event) -> Option<LinkOutput> {
        match event {
            Event::Connected => {
                // El último mensaje del saludo es del cliente, y lo repite hasta saber
                // que llegó. Al servidor solo le queda confirmarlo.
                if !self.controlling {
                    self.flight.confirm();
                }
                Some(LinkOutput::Connected)
            }
            Event::RtpPacket(packet) => {
                if self.controlling {
                    self.flight.finish();
                }
                Some(LinkOutput::Rtp {
                    lane: Lane::from_payload_type(packet.header.payload_type)?,
                    seq: *packet.seq_no,
                    timestamp: packet.header.timestamp,
                    payload: packet.payload,
                    at: packet.timestamp,
                })
            }
            Event::ChannelData(message) => {
                let channel = self.channels.iter().find(|(_, id)| *id == message.id)?.0;
                Some(LinkOutput::Message { channel, data: message.data })
            }
            Event::IceConnectionStateChange(state) => {
                self.lost_path = state == IceConnectionState::Disconnected;
                None
            }
            Event::KeyframeRequest(_) => Some(LinkOutput::KeyframeWanted),
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                Some(LinkOutput::Estimate(estimate.as_u64().min(u32::MAX as u64) as u32))
            }
            Event::PeerStats(stats) => Some(LinkOutput::Stats {
                rtt: stats.selected_candidate_pair.and_then(|pair| pair.current_round_trip_time),
                loss: stats
                    .egress_loss_fraction
                    .unwrap_or(0.0)
                    .max(stats.ingress_loss_fraction.unwrap_or(0.0)),
            }),
            Event::Closed => {
                self.state = State::Closing;
                None
            }
            _ => None,
        }
    }

    pub fn path(&self) -> Option<Path> {
        self.path
    }

    /// Si la vía en uso murió, obliga a ICE a elegir otra. Devuelve si cambió algo.
    fn switch_path(&mut self, now: Instant) -> bool {
        let Some(current) = self.path else { return false };
        let (dead, retry) = (self.paths.abandon(current, now), self.paths.retry(now));
        if dead.is_empty() && retry.is_empty() {
            return false;
        }
        self.settle();
        for end in dead {
            for candidate in self.candidates_at(end) {
                self.rtc.direct_api().invalidate_candidate(&candidate);
            }
        }
        for end in retry {
            for candidate in self.candidates_at(end) {
                match end {
                    End::Local(_) => drop(self.rtc.add_local_candidate(candidate)),
                    End::Remote(_) => self.rtc.add_remote_candidate(candidate),
                }
            }
        }
        self.step(now);
        true
    }

    fn candidates_at(&self, end: End) -> Vec<Candidate> {
        match end {
            End::Local(addr) => Candidate::host(addr, Protocol::Udp).into_iter().collect(),
            End::Remote(addr) => {
                let announced: Vec<_> = self.remotes.iter().filter(|c| c.addr() == addr).cloned().collect();
                if !announced.is_empty() {
                    return announced;
                }
                // La descubrió ICE por su cuenta.
                vec![remote_candidate(addr, CandidateKind::PeerReflexive, 0)]
            }
        }
    }

    /// Encola un paquete; sale en la próxima llamada a [`Self::next`].
    pub fn write(&mut self, lane: Lane, timestamp: u32, last_of_frame: bool, payload: Arc<[u8]>) {
        let seq = &mut self.next_seq[lane.stream()];
        let packet = RtpWrite::new(lane.payload_type(), (*seq).into(), timestamp, self.now, payload)
            .marker(last_of_frame)
            .nackable(lane == Lane::Video);
        *seq += 1;
        let ssrc = self.tag.ssrc(self.controlling, lane.stream());
        if let Some(stream) = self.rtc.direct_api().stream_tx(&ssrc) {
            stream.write_rtp(packet);
        }
    }

    /// Deja un hueco en la numeración de un flujo.
    pub fn skip(&mut self, lane: Lane, count: u32) {
        self.next_seq[lane.stream()] += count as u64;
    }

    pub fn request_keyframe(&mut self) {
        self.settle();
        let ssrc = self.tag.ssrc(!self.controlling, 0);
        if let Some(stream) = self.rtc.direct_api().stream_rx(&ssrc) {
            stream.request_keyframe(KeyframeRequestKind::Pli);
        }
    }

    /// `false` si el canal aún no se abrió o no cabe más.
    pub fn send_message(&mut self, channel: u16, data: &[u8]) -> bool {
        self.settle();
        let Some((_, id)) = self.channels.iter().find(|(stream, _)| *stream == channel) else {
            return false;
        };
        self.rtc.channel(*id).is_some_and(|mut c| c.write(true, data).unwrap_or(false))
    }

    /// Bytes de un canal que el otro lado aún no confirma.
    pub fn unconfirmed(&mut self, channel: u16) -> usize {
        let Some((_, id)) = self.channels.iter().find(|(stream, _)| *stream == channel) else {
            return 0;
        };
        self.rtc.channel(*id).map_or(0, |mut c| c.buffered_amount())
    }

    /// Hasta qué capacidad interesa buscar.
    pub fn set_wanted_bps(&mut self, bps: u32) {
        self.settle();
        self.rtc.bwe().set_bitrate(Bitrate::ZERO, Bitrate::bps(bps as u64));
    }

    pub fn reset_estimate(&mut self, bps: u32) {
        self.settle();
        self.rtc.bwe().reset(Bitrate::bps(bps as u64));
    }

    /// Cierra y avisa al otro lado. El aviso sale por triplicado porque nadie
    /// quedará para repetirlo.
    pub fn close(&mut self) {
        if self.state != State::Open {
            return;
        }
        self.settle();
        let before = self.ready.len();
        if self.rtc.close().is_ok() {
            self.settle();
        }
        let farewell: Vec<_> = self
            .ready
            .iter()
            .skip(before)
            .filter_map(|output| match output {
                LinkOutput::Transmit { source, destination, data } => {
                    Some((*source, *destination, data.clone()))
                }
                _ => None,
            })
            .collect();
        for _ in 0..2 {
            for (source, destination, data) in farewell.iter().cloned() {
                self.ready.push_back(LinkOutput::Transmit { source, destination, data });
            }
        }
        self.state = State::Closing;
    }

    fn repeat_flight(&mut self, now: Instant) -> bool {
        let Some((source, destination)) = self.path else { return false };
        let datagrams = self.flight.repeat(now);
        for data in &datagrams {
            self.ready.push_back(LinkOutput::Transmit { source, destination, data: data.clone() });
        }
        !datagrams.is_empty()
    }
}

/// Último tramo enviado del saludo DTLS. La biblioteca espera un segundo para
/// repetirlo si se pierde; aquí se repite mucho antes. Los duplicados son
/// inofensivos: DTLS los reconoce.
struct Flight {
    datagrams: Vec<Vec<u8>>,
    /// Llegó algo después de enviarlo: lo próximo que salga será otro tramo.
    answered: bool,
    repeat_at: Option<Instant>,
    wait: Duration,
    /// Veces que aún se repite, si no hay respuesta que esperar.
    copies: Option<u32>,
    finished: bool,
}

impl Flight {
    const FIRST_WAIT: Duration = Duration::from_millis(100);
    const MAX_WAIT: Duration = Duration::from_millis(150);
    const CONFIRMATIONS: u32 = 4;

    fn new() -> Self {
        Self {
            datagrams: Vec::new(),
            answered: false,
            repeat_at: None,
            wait: Self::FIRST_WAIT,
            copies: None,
            finished: false,
        }
    }

    /// Lo próximo que salga es la confirmación del saludo. Nada delata que se pierda:
    /// el celular repetiría su final cada vez más tarde y, a los 30 s, daría por rota
    /// una conexión que funciona.
    fn confirm(&mut self) {
        *self = Self { copies: Some(Self::CONFIRMATIONS), ..Self::new() };
    }

    fn sent(&mut self, data: &[u8], now: Instant) {
        // Tras la confirmación ya salen datos, que SCTP repite por su cuenta.
        if self.finished || (self.copies.is_some() && !self.datagrams.is_empty()) {
            return;
        }
        if std::mem::take(&mut self.answered) {
            self.datagrams.clear();
            self.wait = Self::FIRST_WAIT;
        }
        self.datagrams.push(data.to_vec());
        self.repeat_at = Some(now + self.wait);
    }

    fn repeat(&mut self, now: Instant) -> Vec<Vec<u8>> {
        if self.repeat_at.is_none_or(|at| at > now) {
            return Vec::new();
        }
        self.wait = (self.wait * 2).min(Self::MAX_WAIT);
        self.repeat_at = Some(now + self.wait);
        let datagrams = self.datagrams.clone();
        if let Some(copies) = &mut self.copies {
            *copies -= 1;
            if *copies == 0 {
                self.finish();
            }
        }
        datagrams
    }

    fn finish(&mut self) {
        self.finished = true;
        self.datagrams.clear();
        self.repeat_at = None;
    }
}

fn is_stun(data: &[u8]) -> bool {
    data.first().is_some_and(|b| *b < 4)
}

fn is_dtls(data: &[u8]) -> bool {
    data.first().is_some_and(|b| (20..64).contains(b))
}

/// Un socket de doble pila ve las direcciones IPv4 disfrazadas de IPv6.
fn canonical(addr: SocketAddr) -> SocketAddr {
    SocketAddr::new(addr.ip().to_canonical(), addr.port())
}

fn str0m_kind(kind: signal::CandidateKind) -> CandidateKind {
    match kind {
        signal::CandidateKind::Host => CandidateKind::Host,
        signal::CandidateKind::Reflexive | signal::CandidateKind::Mapped => CandidateKind::ServerReflexive,
        signal::CandidateKind::Relay => CandidateKind::Relayed,
    }
}

fn local_candidate(candidate: &IceCandidate, base: SocketAddr) -> Option<Candidate> {
    let addr = canonical(candidate.addr);
    match str0m_kind(candidate.kind) {
        CandidateKind::Host => Candidate::host(addr, Protocol::Udp),
        CandidateKind::Relayed => Candidate::relayed(addr, base, Protocol::Udp),
        _ => Candidate::server_reflexive(addr, base, Protocol::Udp),
    }
    .ok()
}

/// Dirección del otro equipo con la prioridad que él le da: la misma cuenta que hace
/// str0m con las propias, según el orden de la lista. Si cada lado la calculara a su
/// manera, podrían preferir vías distintas, o quedarse en la primera que funcionó.
fn remote_candidate(addr: SocketAddr, kind: CandidateKind, similar_before: usize) -> Candidate {
    let (by_kind, by_order) = match kind {
        CandidateKind::Host => (126, 65_535),
        CandidateKind::PeerReflexive => (110, 49_151),
        CandidateKind::ServerReflexive => (100, 32_767),
        CandidateKind::Relayed => (2, 16_383),
    };
    let by_order = by_order - u32::from(addr.is_ipv4()) - 2 * similar_before.min(MAX_REMOTES) as u32;
    let priority = by_kind << 24 | by_order << 8 | 255;
    Candidate::from_parts("1".to_owned(), 1, Protocol::Udp, priority, addr, kind, None, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los dos lados tienen que ordenar igual las vías.
    #[test]
    fn la_prioridad_remota_coincide_con_la_que_calcula_su_duenio() {
        use signal::CandidateKind::*;
        let addrs = [
            ("192.168.1.10:1", Host),
            ("10.0.0.3:1", Host),
            ("[2001:db8::1]:1", Host),
            ("203.0.113.5:1", Reflexive),
            ("[2001:db8::2]:1", Host),
            ("203.0.113.5:2", Mapped),
        ];
        let mut owner = Link::new(1, false, 1_000_000, Instant::now());
        let mut other = Link::new(1, true, 1_000_000, Instant::now());
        let mut given = Vec::new();
        for (addr, kind) in addrs {
            let candidate = IceCandidate { addr: addr.parse().unwrap(), kind };
            let base = if kind == Host { candidate.addr } else { "192.168.1.10:1".parse().unwrap() };
            let own = local_candidate(&candidate, base).unwrap();
            given.push(owner.rtc.add_local_candidate(own).unwrap().prio());
            other.add_remote(&candidate);
            other.add_remote(&candidate);
        }
        let seen: Vec<_> = other.remotes.iter().map(Candidate::prio).collect();
        assert_eq!(seen, given);
    }

    #[test]
    fn la_confirmacion_del_saludo_se_repite_unas_pocas_veces() {
        let t = Instant::now();
        let mut flight = Flight::new();
        flight.sent(b"certificado", t);
        flight.confirm();
        assert!(flight.repeat(t + MAX_WAIT).is_empty(), "lo de antes ya llegó");
        flight.sent(b"confirmado", t);
        flight.sent(b"datos", t);
        let times = (0..2_000).filter(|ms| {
            let repeated = flight.repeat(t + Duration::from_millis(*ms));
            assert!(repeated.is_empty() || repeated == [b"confirmado"]);
            !repeated.is_empty()
        });
        assert_eq!(times.collect::<Vec<_>>(), [100, 250, 400, 550]);
        flight.sent(b"datos", t);
        assert!(flight.repeat(t + MAX_WAIT).is_empty());
    }
}
