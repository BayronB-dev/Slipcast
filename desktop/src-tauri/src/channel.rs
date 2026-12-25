//! Canal entre la app y la página del visor: un WebSocket en 127.0.0.1.
//!
//! El video no va por los mensajes de Tauri porque cada uno pasa por el hilo principal y
//! se convierte en una petición web. El puerto y la clave son al azar, y en cuanto entra la
//! página el puerto se cierra: nadie más puede conectarse.

use crate::contract::{FromViewer, ToViewer};
use crate::flow::VideoFlow;
use crate::{mono_us, picture};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use crossbeam_channel::RecvTimeoutError;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::RxReport;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{accept_hdr_with_config, Message, WebSocket};

/// Lo que tarda como mucho una página en cargar y conectarse.
const WAIT_PAGE: Duration = Duration::from_secs(60);
const WAIT_HANDSHAKE: Duration = Duration::from_secs(2);
/// Delante de cada cuadro: indicadores, tres bytes libres y el número en u32 LE.
pub const FRAME_HEADER_LEN: usize = 8;
pub const FRAME_KEY: u8 = 1;

/// Lo que llega del visor, ya sea dicho por la página o deducido de ella.
#[derive(Debug, PartialEq)]
pub enum ChannelEvent {
    Said(FromViewer),
    /// Una captura de lo que se ve, en PNG.
    Picture(Vec<u8>),
    NeedsKeyframe,
    Report(RxReport),
    /// La página se fue. Hay que soltar lo que tuviera pulsado.
    Gone,
}

pub struct ViewerChannel {
    url: String,
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    sink: Box<dyn Fn(ChannelEvent) + Send + Sync>,
}

#[derive(Default)]
struct State {
    flow: VideoFlow,
    messages: VecDeque<ToViewer>,
    page: Option<TcpStream>,
    closed: bool,
}

impl ViewerChannel {
    /// Solo entra una página de alguno de `origins`. `sink` corre en los hilos del canal.
    pub fn open(
        origins: &'static [&'static str],
        sink: impl Fn(ChannelEvent) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
        let path = format!("/{}", URL_SAFE_NO_PAD.encode(random));
        let url = format!("ws://{}{path}", listener.local_addr()?);
        let shared =
            Arc::new(Shared { state: Mutex::default(), changed: Condvar::new(), sink: Box::new(sink) });
        thread::Builder::new().name("visor".into()).spawn({
            let shared = shared.clone();
            move || {
                crate::raise_priority();
                if let Some((page, socket)) = shared.wait_page(listener, &path, origins) {
                    shared.serve(page, socket);
                    (shared.sink)(ChannelEvent::Gone);
                }
            }
        })?;
        Ok(Self { url, shared })
    }

    /// Dirección completa, con la clave. Solo debe conocerla la página del visor.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn send(&self, message: ToViewer) {
        self.shared.state.lock().messages.push_back(message);
        self.shared.changed.notify_one();
    }

    pub fn frame(&self, packet: VideoPacket) {
        let mut state = self.shared.state.lock();
        if state.closed {
            // La página se fue y nadie va a verlo: pedir claves solo gastaría la batería del celular.
            return;
        }
        let ask = state.flow.push(packet, mono_us());
        drop(state);
        self.shared.changed.notify_one();
        if ask {
            (self.shared.sink)(ChannelEvent::NeedsKeyframe);
        }
    }
}

impl Drop for ViewerChannel {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.closed = true;
        if let Some(page) = state.page.take() {
            let _ = page.shutdown(Shutdown::Both);
        }
        self.shared.changed.notify_all();
    }
}

impl Shared {
    /// Al volver, el puerto queda cerrado.
    fn wait_page(
        &self,
        listener: TcpListener,
        path: &str,
        origins: &[&str],
    ) -> Option<(WebSocket<TcpStream>, TcpStream)> {
        let limit = Instant::now() + WAIT_PAGE;
        while !self.state.lock().closed && Instant::now() < limit {
            match listener.accept() {
                Ok((stream, _)) => match shake_hands(stream, path, origins) {
                    Ok(page) => return Some(page),
                    Err(e) => log::warn!("conexión rechazada en el canal del visor: {e}"),
                },
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        None
    }

    fn serve(self: &Arc<Self>, mut page: WebSocket<TcpStream>, socket: TcpStream) {
        {
            let mut state = self.state.lock();
            if state.closed {
                return;
            }
            state.page = socket.try_clone().ok();
        }
        let writer = thread::spawn({
            let shared = self.clone();
            move || {
                crate::raise_priority();
                shared.write(socket)
            }
        });
        while let Ok(message) = page.read() {
            match message {
                Message::Text(text) => match serde_json::from_str(&text) {
                    Ok(message) => self.hear(message),
                    // El error puede citar lo que se estaba escribiendo: solo se anota de qué tipo es.
                    Err(e) => log::warn!("mensaje del visor que no se entiende: {:?}", e.classify()),
                },
                Message::Binary(png) if picture::is_png(&png) => {
                    (self.sink)(ChannelEvent::Picture(png.into()));
                }
                Message::Binary(_) => log::warn!("el visor mandó algo que no es una captura"),
                _ => {}
            }
        }
        let _ = page.get_ref().shutdown(Shutdown::Both);
        self.state.lock().closed = true;
        self.changed.notify_all();
        let _ = writer.join();
    }

    fn hear(&self, message: FromViewer) {
        let now = mono_us();
        match message {
            FromViewer::Shown { frame, decode_us } => self.state.lock().flow.shown(frame, decode_us, now),
            FromViewer::Skipped { frame } => self.state.lock().flow.skipped(frame),
            FromViewer::Keyframe => {
                let ask = self.state.lock().flow.restart(now);
                if ask {
                    (self.sink)(ChannelEvent::NeedsKeyframe);
                }
            }
            message => return (self.sink)(ChannelEvent::Said(message)),
        }
        // Puede haber cuadros esperando a que la página se desocupe.
        self.changed.notify_one();
    }

    fn write(&self, socket: TcpStream) {
        let mut page = WebSocket::from_raw_socket(socket, Role::Server, Some(config()));
        let mut state = self.state.lock();
        while !state.closed {
            if let Some(report) = state.flow.report(mono_us()) {
                parking_lot::MutexGuard::unlocked(&mut state, || (self.sink)(ChannelEvent::Report(report)));
            }
            let next = match state.messages.pop_front() {
                Some(message) => serde_json::to_string(&message).ok().map(Message::text),
                None => state.flow.pop(mono_us()).map(|packet| Message::binary(frame_message(&packet))),
            };
            match next {
                Some(message) => {
                    if parking_lot::MutexGuard::unlocked(&mut state, || page.send(message)).is_err() {
                        break;
                    }
                }
                // El plazo es el del informe periódico.
                None => drop(self.changed.wait_for(&mut state, Duration::from_millis(100))),
            }
        }
    }
}

fn frame_message(packet: &VideoPacket) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(FRAME_HEADER_LEN + packet.data.len());
    bytes.extend_from_slice(&[if packet.keyframe { FRAME_KEY } else { 0 }, 0, 0, 0]);
    bytes.extend_from_slice(&packet.frame_id.to_le_bytes());
    bytes.extend_from_slice(&packet.data);
    bytes
}

/// Devuelve la página para leer y el mismo socket para escribir desde otro hilo.
fn shake_hands(
    stream: TcpStream,
    path: &str,
    origins: &[&str],
) -> anyhow::Result<(WebSocket<TcpStream>, TcpStream)> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    // Quien se conecta y no dice nada, o lo dice gota a gota, no debe impedir que entre la página.
    let (_done, finished) = crossbeam_channel::bounded::<()>(0);
    let late = stream.try_clone()?;
    thread::spawn(move || {
        if finished.recv_timeout(WAIT_HANDSHAKE) == Err(RecvTimeoutError::Timeout) {
            let _ = late.shutdown(Shutdown::Both);
        }
    });
    let writer = stream.try_clone()?;
    #[allow(clippy::result_large_err)]
    let check = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let origin = request.headers().get("origin").and_then(|o| o.to_str().ok());
        if request.uri().path() == path && origin.is_some_and(|o| origins.contains(&o)) {
            return Ok(response);
        }
        let mut refusal = ErrorResponse::new(None);
        *refusal.status_mut() = StatusCode::FORBIDDEN;
        Err(refusal)
    };
    let page = accept_hdr_with_config(stream, check, Some(config())).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((page, writer))
}

fn config() -> WebSocketConfig {
    // Lo que manda la página es pequeño, salvo el texto que se pega y las capturas.
    let most = Some(picture::MAX_LEN);
    WebSocketConfig::default().write_buffer_size(0).max_message_size(most).max_frame_size(most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{unbounded, Receiver};
    use mirror_proto::session::{Codec, GlobalAction, InputEvent};
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;

    const ORIGIN: &str = "http://tauri.localhost";

    fn open() -> (ViewerChannel, Receiver<ChannelEvent>) {
        let (tx, rx) = unbounded();
        (ViewerChannel::open(&[ORIGIN], move |event| drop(tx.send(event))).unwrap(), rx)
    }

    type Page = WebSocket<MaybeTlsStream<TcpStream>>;

    fn connect(url: &str, origin: Option<&str>) -> Result<Page, tungstenite::Error> {
        let mut request = url.into_client_request()?;
        if let Some(origin) = origin {
            request.headers_mut().insert("origin", origin.parse().unwrap());
        }
        tungstenite::connect(request).map(|(page, _)| page)
    }

    fn say(page: &mut Page, message: &FromViewer) {
        page.send(Message::text(serde_json::to_string(message).unwrap())).unwrap();
    }

    fn next(events: &Receiver<ChannelEvent>) -> ChannelEvent {
        events.recv_timeout(Duration::from_secs(10)).expect("no llegó ningún aviso")
    }

    fn packet(frame_id: u32, keyframe: bool, len: usize) -> VideoPacket {
        let capture_us = mono_us();
        VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us,
            encoded_us: capture_us,
            data: vec![frame_id as u8; len],
        }
    }

    #[test]
    fn sin_la_clave_o_desde_otra_pagina_no_se_entra() {
        let (channel, _events) = open();
        let url = channel.url().to_owned();
        assert!(url.starts_with("ws://127.0.0.1:"));
        assert!(url.rsplit('/').next().unwrap().len() >= 40, "clave corta: {url}");

        let base = &url[..url.rfind('/').unwrap()];
        for (url, origin) in [
            (format!("{base}/"), Some(ORIGIN)),
            (format!("{base}/adivinada"), Some(ORIGIN)),
            (url.clone(), Some("https://pagina.ajena")),
            (url.clone(), None),
        ] {
            let error = connect(&url, origin).expect_err("no debía entrar");
            assert!(matches!(error, tungstenite::Error::Http(r) if r.status() == 403));
        }
        connect(&url, Some(ORIGIN)).expect("los intentos ajenos no cierran la puerta");
    }

    #[test]
    fn quien_saluda_gota_a_gota_no_se_queda_con_la_puerta() {
        let (channel, _events) = open();
        let mut slow = TcpStream::connect(channel.url().split('/').nth(2).unwrap()).unwrap();
        let (url, start) = (channel.url().to_owned(), Instant::now());
        thread::spawn(move || {
            use std::io::Write;
            while slow.write_all(b"G").is_ok() {
                thread::sleep(Duration::from_millis(300));
            }
        });
        connect(&url, Some(ORIGIN)).expect("la página entra igual");
        assert!(start.elapsed() < WAIT_HANDSHAKE * 2, "{:?}", start.elapsed());
    }

    #[test]
    fn solo_entra_un_cliente() {
        let (channel, _events) = open();
        let _page = connect(channel.url(), Some(ORIGIN)).unwrap();
        let address = channel.url().split('/').nth(2).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(address).is_ok() {
            assert!(Instant::now() < limit, "el puerto sigue abierto");
        }
    }

    #[test]
    fn los_cuadros_llegan_enteros_en_orden_y_se_informan() {
        let (channel, events) = open();
        // Lo que llega antes que la página la espera.
        channel.send(ToViewer::Stream { width: 720, height: 1640 });
        channel.frame(packet(300, true, 200_000));
        let mut page = connect(channel.url(), Some(ORIGIN)).unwrap();
        let Message::Text(text) = page.read().unwrap() else { panic!("primero va el tamaño") };
        assert_eq!(text.as_str(), r#"{"t":"stream","width":720,"height":1640}"#);
        for id in 300..320u32 {
            if id > 300 {
                channel.frame(packet(id, false, 1000));
            }
            let Message::Binary(bytes) = page.read().unwrap() else { panic!("se esperaba un cuadro") };
            let (header, data) = bytes.split_at(FRAME_HEADER_LEN);
            assert_eq!(header[0], if id == 300 { FRAME_KEY } else { 0 });
            assert_eq!(header[4..], id.to_le_bytes());
            assert!(
                data.len() == if id == 300 { 200_000 } else { 1000 } && data.iter().all(|b| *b == id as u8)
            );
            say(&mut page, &FromViewer::Shown { frame: id, decode_us: 1500 });
            thread::sleep(Duration::from_millis(10));
        }
        let mut shown = 0;
        while shown < 20 {
            let ChannelEvent::Report(report) = next(&events) else { panic!("se esperaba un informe") };
            shown += report.frames_shown;
            assert_eq!(report.frames_dropped, 0);
            if report.frames_shown > 0 {
                assert_eq!(report.decode_us, 1500);
                assert!(report.total_us >= report.network_us && report.total_us < 1_000_000, "{report:?}");
            }
        }
        assert_eq!(shown, 20);
    }

    #[test]
    fn una_pagina_atascada_no_acumula_video() {
        let (channel, events) = open();
        let mut page = connect(channel.url(), Some(ORIGIN)).unwrap();
        for id in 0..8u32 {
            channel.frame(packet(id, id == 0, 100));
            assert_eq!(page.read().unwrap().into_data()[4..8], id.to_le_bytes());
        }
        // Los recibió, pero no llega a mostrar ninguno.
        for id in 8..40 {
            channel.frame(packet(id, false, 100));
        }
        while next(&events) != ChannelEvent::NeedsKeyframe {}
        channel.frame(packet(40, true, 100));
        // Al ponerse al día salta directo a la imagen nueva.
        say(&mut page, &FromViewer::Shown { frame: 7, decode_us: 0 });
        assert_eq!(page.read().unwrap().into_data()[4..8], 40u32.to_le_bytes());
    }

    #[test]
    fn la_entrada_llega_en_orden_y_la_basura_se_ignora() {
        let (channel, events) = open();
        let mut page = connect(channel.url(), Some(ORIGIN)).unwrap();
        page.send(Message::text("no es json")).unwrap();
        page.send(Message::text(r#"{"t":"set_settings"}"#)).unwrap();
        page.send(Message::binary(vec![0xFF; 100])).unwrap();
        let typed: Vec<_> = ["ñ", "á", "🙂", "a\nb"]
            .map(|t| FromViewer::Input { events: vec![InputEvent::Text(t.into())] })
            .into();
        for message in &typed {
            say(&mut page, message);
        }
        say(&mut page, &FromViewer::Input { events: vec![InputEvent::Global(GlobalAction::Back)] });
        for message in typed {
            assert_eq!(next(&events), ChannelEvent::Said(message));
        }
        assert!(matches!(next(&events), ChannelEvent::Said(FromViewer::Input { .. })));
        drop(channel);
    }

    #[test]
    fn una_captura_grande_llega_entera_y_no_corta_nada() {
        use crate::picture::tests::PNG;
        let (channel, events) = open();
        let mut page = connect(channel.url(), Some(ORIGIN)).unwrap();
        // Más de lo que cabe en un cuadro de WebSocket por defecto.
        let large = [&PNG[..41], &vec![7; 20 << 20], &PNG[41..]].concat();
        for png in [&large[..], &large[..large.len() - 1], PNG] {
            page.send(Message::binary(png.to_vec())).unwrap();
        }
        assert!(next(&events) == ChannelEvent::Picture(large), "la grande");
        assert!(next(&events) == ChannelEvent::Picture(PNG.into()), "la incompleta no vale, y se sigue");
    }

    #[test]
    fn avisa_cuando_la_pagina_se_va() {
        let (channel, events) = open();
        let page = connect(channel.url(), Some(ORIGIN)).unwrap();
        drop(page);
        assert_eq!(next(&events), ChannelEvent::Gone);
        channel.frame(packet(1, false, 100));
        assert!(events.recv_timeout(Duration::from_millis(100)).is_err(), "sin página no se piden claves");
    }

    #[test]
    fn al_cerrar_el_canal_la_pagina_se_entera() {
        let (channel, _events) = open();
        let mut page = connect(channel.url(), Some(ORIGIN)).unwrap();
        // Con un cliente mudo delante, la página entra igual.
        thread::sleep(Duration::from_millis(50));
        drop(channel);
        assert!(page.read().is_err());

        let (channel, _events) = open();
        let url = channel.url().to_owned();
        drop(channel);
        thread::sleep(Duration::from_millis(100));
        assert!(connect(&url, Some(ORIGIN)).is_err(), "sin página, el puerto también se cierra");
    }
}
