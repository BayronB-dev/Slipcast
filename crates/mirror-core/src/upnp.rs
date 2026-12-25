//! Abre el puerto UDP del PC en el router mediante UPnP y lo mantiene abierto.
//! Así el celular llega directo desde internet, sea cual sea su red.

use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use igd_next::PortMappingProtocol::UDP;
use igd_next::{search_gateway, AddPortError, Gateway, GetExternalIpError, GetGenericPortMappingEntryError};
use igd_next::{RequestError, SearchOptions};
use mirror_proto::ipc::PortProblem;
use socket2::{Domain, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Nombre con el que aparece en la configuración del router.
const DESCRIPTION: &str = "Slipcast";
/// Puertos que se prueban a continuación si el preferido está ocupado.
const EXTRA_PORTS: u16 = 10;
/// Tope de entradas de la tabla del router que se revisan.
const MAX_TABLE: u32 = 128;

// Códigos de error de WANIPConnection.
const INVALID_ARGS: u16 = 402;
const ACTION_FAILED: u16 = 501;
const NOT_AUTHORIZED: u16 = 606;
const CONFLICT: u16 = 718;
const ONLY_PERMANENT: u16 = 725;

struct Settings {
    search_to: SocketAddr,
    /// Con qué dirección propia se llega a otra.
    own_ip: Box<dyn Fn(SocketAddr) -> Option<Ipv4Addr> + Send>,
    /// Direcciones admitidas como router además de la que contesta (pruebas).
    trusted: Vec<IpAddr>,
    discovery: Duration,
    lease_secs: u32,
    check_every: Duration,
    first_retry: Duration,
    max_retry: Duration,
    /// Lo máximo que puede tardar en soltarse un [`PortMapper`].
    drop_wait: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search_to: SocketAddr::from((Ipv4Addr::new(239, 255, 255, 250), 1900)),
            own_ip: Box::new(local_ip_towards),
            trusted: Vec::new(),
            // El router de referencia tarda entre 4 y 6,5 s en describirse.
            discovery: Duration::from_secs(15),
            lease_secs: 7200,
            check_every: Duration::from_secs(5 * 60),
            first_retry: Duration::from_secs(5),
            max_retry: Duration::from_secs(15 * 60),
            drop_wait: Duration::from_secs(2),
        }
    }
}

/// Mientras exista, mantiene abierto el puerto en el router. Al soltarlo lo
/// cierra, y para eso puede bloquear hasta 2 segundos.
pub struct PortMapper {
    /// Soltarlo le pide al hilo que termine.
    stop: Option<Sender<()>>,
    /// Hay, o está a punto de haber, un puerto abierto que cerrar.
    must_close: Arc<AtomicBool>,
    /// Se desconecta cuando el hilo termina.
    finished: Receiver<()>,
    drop_wait: Duration,
}

impl PortMapper {
    /// `local` es la dirección del PC en la red del router; con `0.0.0.0` se
    /// averigua sola. `report` recibe el primer resultado y después solo los
    /// cambios, desde un hilo propio: la dirección pública o por qué no la hay.
    pub fn spawn(
        local: SocketAddrV4,
        report: impl FnMut(Result<SocketAddr, PortProblem>) + Send + 'static,
    ) -> Self {
        Self::spawn_with(Settings::default(), local, report)
    }

    fn spawn_with(
        settings: Settings,
        local: SocketAddrV4,
        report: impl FnMut(Result<SocketAddr, PortProblem>) + Send + 'static,
    ) -> Self {
        let (stop, stopped) = bounded(0);
        let (running, finished) = bounded(0);
        let must_close = Arc::new(AtomicBool::new(false));
        let drop_wait = settings.drop_wait;
        let worker = Worker {
            settings,
            local,
            stop: stopped,
            must_close: must_close.clone(),
            report,
            reported: None,
            mapping: None,
        };
        let run = move || {
            let _running = running;
            worker.run();
        };
        if let Err(e) = std::thread::Builder::new().name("mirror-upnp".into()).spawn(run) {
            log::error!("no se pudo crear el hilo de UPnP: {e}");
        }
        Self { stop: Some(stop), must_close, finished, drop_wait }
    }
}

impl Drop for PortMapper {
    fn drop(&mut self) {
        drop(self.stop.take());
        // El hilo pone la marca antes de mirar si debe parar: o él ve el aviso y no
        // abre nada, o aquí se ve la marca y se espera a que lo cierre.
        if self.must_close.load(SeqCst) {
            let _ = self.finished.recv_timeout(self.drop_wait);
        }
    }
}

struct Mapping {
    gateway: Gateway,
    /// Dirección del PC en la red local.
    internal: SocketAddrV4,
    port: u16,
    /// 0 si es permanente.
    lease_secs: u32,
    renewed: Instant,
}

struct Worker<F> {
    settings: Settings,
    local: SocketAddrV4,
    stop: Receiver<()>,
    must_close: Arc<AtomicBool>,
    report: F,
    reported: Option<Result<SocketAddr, PortProblem>>,
    mapping: Option<Mapping>,
}

impl<F: FnMut(Result<SocketAddr, PortProblem>)> Worker<F> {
    fn run(mut self) {
        let mut retry = self.settings.first_retry;
        let mut pause = Duration::ZERO;
        while !self.stopped_within(pause) {
            pause = match self.serve() {
                Ok(()) => {
                    retry = self.settings.first_retry;
                    Duration::ZERO
                }
                Err(problem) => {
                    self.tell(Err(problem));
                    let pause = retry;
                    retry = (retry * 2).min(self.settings.max_retry);
                    pause
                }
            };
        }
        if let Some(mapping) = self.mapping {
            if mapping.gateway.remove_port(UDP, mapping.port).is_err() {
                log::warn!("no se pudo cerrar el puerto {} en el router", mapping.port);
            }
        }
    }

    fn stopped_within(&self, wait: Duration) -> bool {
        self.stop.recv_timeout(wait) != Err(RecvTimeoutError::Timeout)
    }

    fn stopped(&self) -> bool {
        self.stopped_within(Duration::ZERO)
    }

    fn tell(&mut self, result: Result<SocketAddr, PortProblem>) {
        if self.reported == Some(result) || self.stopped() {
            return;
        }
        match result {
            Ok(address) => log::info!("puerto {} abierto en el router", address.port()),
            Err(problem) => log::warn!("sin puerto abierto en el router: {problem:?}"),
        }
        self.reported = Some(result);
        (self.report)(result);
    }

    /// Dirección que tiene ahora este equipo en la red del router.
    fn own_ip(&self) -> Option<Ipv4Addr> {
        match *self.local.ip() {
            Ipv4Addr::UNSPECIFIED => (self.settings.own_ip)(self.settings.search_to),
            ip => Some(ip),
        }
    }

    /// Abre el puerto y lo vigila. Falla si no lo consigue; vuelve sin error si
    /// llegó a funcionar y algo cambió, o si hay que parar.
    fn serve(&mut self) -> Result<(), PortProblem> {
        let ip = self.own_ip().ok_or(PortProblem::Offline)?;
        let internal = SocketAddrV4::new(ip, self.local.port());
        let gateway = self.find_router(ip)?;
        // Si ya hubo uno, el mismo puerto: el celular recuerda esa dirección.
        let first_port = self.mapping.as_ref().map_or(self.local.port(), |m| m.port);
        if let Some(old) = self.mapping.take_if(|m| m.internal != internal) {
            if old.gateway.addr == gateway.addr {
                // Lleva a la dirección que tenía antes este equipo: para el router es de
                // otro y no dejaría ocupar su puerto.
                let _ = gateway.remove_port(UDP, old.port);
            }
        }
        self.open(&gateway, internal, first_port)?;
        self.announce()?;
        while !self.stopped_within(self.settings.check_every) {
            // A partir de aquí un fallo puede ser solo que el router se reinició:
            // se busca otra vez y, si persiste, ya se avisará entonces.
            if self.renew().and_then(|()| self.announce()).is_err() {
                break;
            }
        }
        Ok(())
    }

    fn find_router(&self, ip: Ipv4Addr) -> Result<Gateway, PortProblem> {
        let mut options = SearchOptions::default();
        options.bind_addr = SocketAddr::from((ip, 0));
        options.broadcast_address = self.settings.search_to;
        options.timeout = Some(self.settings.discovery);
        options.allowed_gateway_ips = self.settings.trusted.clone();
        search_gateway(options).map_err(|e| {
            log::debug!("búsqueda UPnP: {e}");
            PortProblem::Silent
        })
    }

    /// Consigue el primer puerto libre a partir de `first`.
    fn open(&mut self, gateway: &Gateway, internal: SocketAddrV4, first: u16) -> Result<(), PortProblem> {
        self.must_close.store(true, SeqCst);
        let last = first.saturating_add(EXTRA_PORTS);
        let mut refused = None;
        for port in first..=last {
            if self.stopped() {
                break;
            }
            match self.request(gateway, internal, port) {
                Ok(lease_secs) => {
                    let gateway = gateway.clone();
                    self.mapping =
                        Some(Mapping { gateway, internal, port, lease_secs, renewed: Instant::now() });
                    return Ok(());
                }
                Err(code) => refused = code,
            }
            if !matches!(refused, Some(CONFLICT | ACTION_FAILED)) {
                break;
            }
        }
        self.must_close.store(self.mapping.is_some(), SeqCst);
        Err(match refused {
            Some(CONFLICT) => PortProblem::Taken,
            Some(code) => {
                log::debug!("el router rechazó abrir el puerto: error UPnP {code}");
                PortProblem::Refused
            }
            None => PortProblem::Silent,
        })
    }

    /// Pide un puerto concreto y devuelve la duración concedida.
    fn request(&self, gateway: &Gateway, internal: SocketAddrV4, port: u16) -> Result<u32, Refusal> {
        let ask = |lease_secs| {
            let asked = gateway.add_port(UDP, port, internal.into(), lease_secs, DESCRIPTION);
            asked.map(|()| lease_secs).map_err(add_port_refusal)
        };
        let ask_any = || match ask(self.settings.lease_secs) {
            // Solo admite mapeos permanentes. Hay routers que lo dicen con un error genérico.
            Err(Some(ONLY_PERMANENT | INVALID_ARGS | ACTION_FAILED)) => ask(0),
            other => other,
        };
        match ask_any() {
            // Puede ser nuestro, de antes: hay routers que no dejan ni renovarlo
            // sin borrarlo primero.
            Err(Some(CONFLICT | ACTION_FAILED)) if self.is_open(gateway, internal, port) == Ok(true) => {
                let _ = gateway.remove_port(UDP, port);
                ask_any()
            }
            other => other,
        }
    }

    /// Comprueba que el puerto siga abierto y lo renueva si toca. Si falla, hay que empezar de nuevo.
    fn renew(&mut self) -> Result<(), PortProblem> {
        let Some(Mapping { gateway, internal, port, lease_secs, renewed }) = &self.mapping else {
            return Ok(());
        };
        if self.own_ip() != Some(*internal.ip()) {
            return Err(PortProblem::Offline);
        }
        let due = *lease_secs > 0 && renewed.elapsed() >= Duration::from_secs(*lease_secs as u64) / 2;
        let open = self.is_open(gateway, *internal, *port).map_err(|NoAnswer| PortProblem::Silent)?;
        if open && !due {
            return Ok(());
        }
        let (gateway, internal, port) = (gateway.clone(), *internal, *port);
        self.open(&gateway, internal, port)
    }

    /// Busca en la tabla del router si `port` lleva a `internal`.
    fn is_open(&self, gateway: &Gateway, internal: SocketAddrV4, port: u16) -> Result<bool, NoAnswer> {
        for index in 0..MAX_TABLE {
            if self.stopped() {
                return Err(NoAnswer);
            }
            match gateway.get_generic_port_mapping_entry(index) {
                Ok(entry) if entry.external_port == port && entry.protocol == UDP => {
                    return Ok(entry.enabled
                        && entry.internal_port == internal.port()
                        && entry.internal_client == internal.ip().to_string());
                }
                Ok(_) => {}
                Err(GetGenericPortMappingEntryError::RequestError(e)) if refusal(&e).is_none() => match e {
                    RequestError::InvalidResponse(_) => {} // una entrada ajena con datos raros
                    _ => return Err(NoAnswer),
                },
                // Fin de la tabla. El código correcto es 713, pero no todos lo respetan.
                Err(_) => return Ok(false),
            }
        }
        Ok(false)
    }

    /// Da a conocer la dirección pública, si es que lo es.
    fn announce(&mut self) -> Result<(), PortProblem> {
        let Some(mapping) = &self.mapping else { return Ok(()) };
        let ip = match mapping.gateway.get_external_ip() {
            Ok(IpAddr::V4(ip)) => ip,
            Ok(IpAddr::V6(_)) | Err(GetExternalIpError::ActionNotAuthorized) => Ipv4Addr::UNSPECIFIED,
            Err(GetExternalIpError::RequestError(e)) => match e {
                RequestError::InvalidResponse(_) | RequestError::ErrorCode(..) => Ipv4Addr::UNSPECIFIED,
                _ => return Err(PortProblem::Silent),
            },
        };
        if ip.is_unspecified() {
            return Err(PortProblem::Offline);
        }
        // 100.64.0.0/10 es la que reparten los proveedores que comparten una dirección entre varias casas.
        if ip.octets()[0] == 100 && ip.octets()[1] & 0xC0 == 64 {
            return Err(PortProblem::Shared);
        }
        if ip.is_private() || ip.is_loopback() || ip.is_link_local() {
            return Err(PortProblem::Nested);
        }
        let address = SocketAddr::from((ip, mapping.port));
        self.tell(Ok(address));
        Ok(())
    }
}

/// Código UPnP con el que el router rechazó algo; `None` si no contestó nada que
/// se entienda.
type Refusal = Option<u16>;

#[derive(Debug, PartialEq)]
struct NoAnswer;

fn refusal(error: &RequestError) -> Refusal {
    match error {
        RequestError::ErrorCode(code, _) => Some(*code),
        // Con la descripción vacía, como la envían los routers con RomPager,
        // igd-next descarta el código y no se sabría si el puerto está ocupado.
        RequestError::InvalidResponse(xml) => {
            let (_, rest) = xml.split_once("<errorCode>")?;
            rest.split_once("</errorCode>")?.0.trim().parse().ok()
        }
        _ => None,
    }
}

fn add_port_refusal(error: AddPortError) -> Refusal {
    match error {
        AddPortError::PortInUse => Some(CONFLICT),
        AddPortError::OnlyPermanentLeasesSupported => Some(ONLY_PERMANENT),
        AddPortError::ActionNotAuthorized => Some(NOT_AUTHORIZED),
        AddPortError::DescriptionTooLong => Some(605),
        AddPortError::SamePortValuesRequired => Some(724),
        AddPortError::RequestError(e) => refusal(&e),
        AddPortError::InternalPortZeroInvalid | AddPortError::ExternalPortZeroInvalid => None,
    }
}

/// Con qué dirección propia se llega a `target`. No envía nada.
fn local_ip_towards(target: SocketAddr) -> Option<Ipv4Addr> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None).ok()?;
    socket.connect(&target.into()).ok()?;
    socket.local_addr().ok()?.as_socket_ipv4().map(|a| *a.ip())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;
    use parking_lot::Mutex;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream, UdpSocket};

    const PORT: u16 = 47820;
    const LOCAL: &str = "127.0.0.1";
    const OTHER: &str = "192.168.1.77";
    const EXTERNAL: &str = "203.0.113.7";

    #[derive(Clone, Debug, PartialEq)]
    struct Entry {
        port: u16,
        client: String,
        internal_port: u16,
        lease: u32,
    }

    #[derive(Default)]
    struct State {
        http_port: u16,
        external_ip: String,
        table: Vec<Entry>,
        /// Cuándo se pidió cada mapeo.
        adds: Vec<Instant>,
        /// Código con el que rechaza una duración distinta de cero.
        only_permanent: Option<u16>,
        /// Rechaza repetir un mapeo aunque sea del mismo equipo.
        no_overwrite: bool,
        read_only: bool,
        describes_errors: bool,
        discovery_delay: Duration,
        delete_delay: Duration,
        requests: usize,
    }

    /// Router de mentira en 127.0.0.1 que contesta con el mismo formato que el
    /// MitraStar GPT-2741GNAC (RomPager 4.07) de referencia, incluidos sus errores
    /// sin descripción y el código 501 al pasarse del final de la tabla.
    struct Router {
        ssdp: SocketAddr,
        state: Arc<Mutex<State>>,
    }

    impl Router {
        fn new(configure: impl FnOnce(&mut State)) -> Self {
            let mut state = State { external_ip: EXTERNAL.into(), ..State::default() };
            configure(&mut state);
            let state = Arc::new(Mutex::new(state));
            let ssdp = UdpSocket::bind((LOCAL, 0)).unwrap();
            let router = Self { ssdp: ssdp.local_addr().unwrap(), state: state.clone() };
            router.restart_http();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 1500];
                loop {
                    let (len, from) = match ssdp.recv_from(&mut buffer) {
                        Ok(received) => received,
                        // Windows avisa así de que una respuesta anterior llegó a
                        // un socket que ya se había cerrado.
                        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                        Err(e) => panic!("{e}"),
                    };
                    // Una sola respuesta por búsqueda: las demás llegarían a un
                    // puerto que quizá ya usa otra prueba.
                    let request = String::from_utf8_lossy(&buffer[..len]);
                    if !request.starts_with("M-SEARCH * HTTP/1.1\r\n") || !request.contains("GatewayDevice:1")
                    {
                        continue;
                    }
                    let port = state.lock().http_port;
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nST:urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\
                         Location:http://{LOCAL}:{port}/DeviceDescription.xml\r\nCache-Control:max-age=900\r\n\
                         Server:Allegro-Software-RomUpnp/4.07 UPnP/1.0 IGD/1.00\r\nExt:\r\n\r\n"
                    );
                    let _ = ssdp.send_to(answer.as_bytes(), from);
                }
            });
            router
        }

        /// Como tras reiniciarse: la dirección de control anterior deja de existir.
        fn restart_http(&self) {
            let listener = TcpListener::bind((LOCAL, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            self.state.lock().http_port = port;
            let state = self.state.clone();
            std::thread::spawn(move || {
                while let Ok((stream, _)) = listener.accept() {
                    if state.lock().http_port != port {
                        return;
                    }
                    let _ = serve(stream, &state);
                }
            });
        }

        fn settings(&self) -> Settings {
            Settings {
                search_to: self.ssdp,
                own_ip: Box::new(local_ip_towards),
                trusted: vec![LOCAL.parse().unwrap()],
                discovery: Duration::from_secs(10),
                lease_secs: 7200,
                check_every: Duration::from_millis(40),
                first_retry: Duration::from_millis(40),
                max_retry: Duration::from_millis(200),
                drop_wait: Duration::from_secs(10),
            }
        }

        fn table(&self) -> Vec<Entry> {
            self.state.lock().table.clone()
        }

        fn occupy(ports: impl Iterator<Item = u16>) -> Vec<Entry> {
            ports.map(|port| Entry { port, client: OTHER.into(), internal_port: port, lease: 0 }).collect()
        }
    }

    fn serve(mut stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        let (head, body) = loop {
            let len = stream.read(&mut buffer)?;
            if len == 0 {
                return Ok(()); // colgó a medias
            }
            request.extend_from_slice(&buffer[..len]);
            let text = String::from_utf8_lossy(&request).into_owned();
            let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
            let wanted = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok())
                .unwrap_or(0usize);
            if body.len() >= wanted {
                break (head.to_owned(), body.to_owned());
            }
        };
        let path = head.split(' ').nth(1).unwrap_or_default();
        let (status, answer) = match path {
            "/DeviceDescription.xml" => {
                std::thread::sleep(state.lock().discovery_delay);
                (200, DESCRIPTION_XML.replace("{port}", &state.lock().http_port.to_string()))
            }
            "/WanIpConn.xml" => (200, SCPD_XML.to_owned()),
            "/UD/?10" => {
                let delay = state.lock().delete_delay;
                if body.contains("DeletePortMapping") {
                    std::thread::sleep(delay);
                }
                control(&body, &mut state.lock())
            }
            _ => (404, String::new()),
        };
        write!(
            stream,
            "HTTP/1.1 {status} x\r\nServer: RomPager/4.07 UPnP/1.0\r\nConnection: close\r\n\r\n{answer}"
        )
    }

    fn control(body: &str, state: &mut State) -> (u16, String) {
        state.requests += 1;
        let field = |name: &str| {
            let (_, rest) = body.split_once(&format!("<{name}>"))?;
            Some(rest.split_once("</")?.0.to_owned())
        };
        let number = |name: &str| field(name).and_then(|v| v.parse::<u32>().ok()).unwrap();
        if let Some(name) = field("NewProtocol") {
            assert_eq!(name, "UDP");
        }
        let error = |code: u16| {
            let text = if state.describes_errors { "Descripción del error" } else { "" };
            let body = format!(
                "<SOAP-ENV:Fault>\n<faultcode>SOAP-ENV:Client</faultcode>\n<faultstring>UPnPError</faultstring>\n\
                 <detail>\n<UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\">\n <errorCode>{code}</errorCode>\n \
                 <errorDescription>{text}</errorDescription>\n</UPnPError>\n</detail>\n</SOAP-ENV:Fault>"
            );
            (500, envelope(&body))
        };
        let ok = |action: &str, fields: String| {
            let service = "urn:schemas-upnp-org:service:WANIPConnection:1";
            (
                200,
                envelope(&format!("<u:{action}Response xmlns:u=\"{service}\">{fields}</u:{action}Response>")),
            )
        };
        if body.contains(":GetExternalIPAddress ") {
            let ip = &state.external_ip;
            ok("GetExternalIPAddress", format!("\n <NewExternalIPAddress>{ip}</NewExternalIPAddress>\n"))
        } else if body.contains(":GetGenericPortMappingEntry ") {
            match state.table.get(number("NewPortMappingIndex") as usize) {
                None => error(501),
                Some(e) => ok(
                    "GetGenericPortMappingEntry",
                    format!(
                        "<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort>\
                         <NewProtocol>UDP</NewProtocol><NewInternalPort>{}</NewInternalPort>\
                         <NewInternalClient>{}</NewInternalClient><NewEnabled>1</NewEnabled>\
                         <NewPortMappingDescription>x</NewPortMappingDescription>\
                         <NewLeaseDuration>{}</NewLeaseDuration>",
                        e.port, e.internal_port, e.client, e.lease
                    ),
                ),
            }
        } else if body.contains(":DeletePortMapping ") {
            let port = number("NewExternalPort") as u16;
            let before = state.table.len();
            state.table.retain(|e| e.port != port);
            if state.table.len() < before {
                ok("DeletePortMapping", String::new())
            } else {
                error(714)
            }
        } else if body.contains(":AddPortMapping ") {
            let entry = Entry {
                port: number("NewExternalPort") as u16,
                client: field("NewInternalClient").unwrap(),
                internal_port: number("NewInternalPort") as u16,
                lease: number("NewLeaseDuration"),
            };
            if state.read_only {
                return error(606);
            }
            if let Some(code) = state.only_permanent.filter(|_| entry.lease != 0) {
                return error(code);
            }
            let same_port = state.table.iter().position(|e| e.port == entry.port);
            match same_port {
                Some(i) if state.table[i].client != entry.client || state.no_overwrite => return error(718),
                Some(i) => state.table[i] = entry,
                None => state.table.push(entry),
            }
            state.adds.push(Instant::now());
            ok("AddPortMapping", String::new())
        } else {
            error(401)
        }
    }

    fn envelope(body: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<SOAP-ENV:Envelope\n xmlns:SOAP-ENV=\"http://schemas.xmlsoap.org/soap/envelope/\"\n\
             SOAP-ENV:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\n<SOAP-ENV:Body>\n{body}\n\
             </SOAP-ENV:Body>\n</SOAP-ENV:Envelope>\n"
        )
    }

    const DESCRIPTION_XML: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
 <specVersion><major>1</major><minor>0</minor></specVersion>
 <URLBase>http://127.0.0.1:{port}</URLBase>
 <device>
  <deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
  <serviceList><service>
   <serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType>
   <SCPDURL>/L3Fwd.xml</SCPDURL><controlURL>/UD/?0</controlURL>
  </service></serviceList>
  <deviceList><device>
   <deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
   <deviceList><device>
    <deviceType>urn:schemas-upnp-org:device:WANConnectionDevice:1</deviceType>
    <serviceList><service>
     <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
     <SCPDURL>/WanIpConn.xml</SCPDURL><controlURL>/UD/?10</controlURL>
    </service></serviceList>
   </device></deviceList>
  </device></deviceList>
 </device>
</root>"#;

    const SCPD_XML: &str = r#"<?xml version="1.0"?>
<scpd xmlns="urn:schemas-upnp-org:service-1-0"><actionList>
 <action><name>AddPortMapping</name><argumentList>
  <argument><name>NewRemoteHost</name><direction>in</direction></argument>
  <argument><name>NewExternalPort</name><direction>in</direction></argument>
  <argument><name>NewProtocol</name><direction>in</direction></argument>
  <argument><name>NewInternalPort</name><direction>in</direction></argument>
  <argument><name>NewInternalClient</name><direction>in</direction></argument>
  <argument><name>NewEnabled</name><direction>in</direction></argument>
  <argument><name>NewPortMappingDescription</name><direction>in</direction></argument>
  <argument><name>NewLeaseDuration</name><direction>in</direction></argument>
 </argumentList></action>
 <action><name>DeletePortMapping</name><argumentList>
  <argument><name>NewRemoteHost</name><direction>in</direction></argument>
  <argument><name>NewExternalPort</name><direction>in</direction></argument>
  <argument><name>NewProtocol</name><direction>in</direction></argument>
 </argumentList></action>
</actionList></scpd>"#;

    type Reports = Receiver<Result<SocketAddr, PortProblem>>;

    fn spawn(settings: Settings) -> (PortMapper, Reports) {
        let (sender, reports) = unbounded();
        let local = SocketAddrV4::new(LOCAL.parse().unwrap(), PORT);
        (PortMapper::spawn_with(settings, local, move |r| _ = sender.send(r)), reports)
    }

    fn next(reports: &Reports) -> Result<SocketAddr, PortProblem> {
        reports.recv_timeout(Duration::from_secs(10)).expect("no llegó ningún aviso")
    }

    fn external(port: u16) -> SocketAddr {
        SocketAddr::new(EXTERNAL.parse().unwrap(), port)
    }

    fn until(what: &str, mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(10), "no ocurrió: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn abre_el_puerto_y_lo_cierra_al_soltarlo() {
        let router = Router::new(|_| {});
        let (mapper, reports) = spawn(router.settings());
        assert_eq!(next(&reports), Ok(external(PORT)));
        let ours = Entry { port: PORT, client: LOCAL.into(), internal_port: PORT, lease: 7200 };
        assert_eq!(router.table(), [ours]);
        drop(mapper);
        assert_eq!(router.table(), [], "al volver de soltarlo ya no debe quedar nada");
        assert!(reports.recv().is_err(), "un solo aviso: nada cambió, y el hilo terminó");
    }

    #[test]
    fn puerto_ocupado_usa_el_siguiente_libre() {
        let router = Router::new(|s| s.table = Router::occupy(PORT..PORT + 2));
        let (mapper, reports) = spawn(router.settings());
        assert_eq!(next(&reports), Ok(external(PORT + 2)));
        assert_eq!(router.table()[2].internal_port, PORT, "hacia el puerto local de siempre");
        drop(mapper);
        assert_eq!(router.table(), Router::occupy(PORT..PORT + 2), "los ajenos no se tocan");
    }

    #[test]
    fn con_once_puertos_ocupados_se_rinde_y_lo_explica() {
        let router = Router::new(|s| s.table = Router::occupy(PORT..PORT + 11));
        let (mapper, reports) = spawn(router.settings());
        assert_eq!(next(&reports), Err(PortProblem::Taken));
        // En cuanto se libera uno, lo consigue sin que nadie se lo pida.
        router.state.lock().table.remove(4);
        assert_eq!(next(&reports), Ok(external(PORT + 4)));
        drop(mapper);
    }

    #[test]
    fn router_que_solo_admite_mapeos_permanentes() {
        // 725 es el código correcto; 402 y 501, los que usan otros para lo mismo.
        for (code, describes_errors) in [(725, true), (725, false), (402, false), (501, false)] {
            let router = Router::new(|s| {
                s.only_permanent = Some(code);
                s.describes_errors = describes_errors;
            });
            let (mapper, reports) = spawn(router.settings());
            assert_eq!(next(&reports), Ok(external(PORT)), "error {code}");
            assert_eq!(router.table()[0].lease, 0);
            drop(mapper);
            assert_eq!(router.table(), []);
        }
    }

    #[test]
    fn si_el_router_lo_prohibe_no_insiste_con_otros_puertos() {
        let router = Router::new(|s| s.read_only = true);
        let settings = Settings { first_retry: Duration::from_secs(60), ..router.settings() };
        let (mapper, reports) = spawn(settings);
        assert_eq!(next(&reports), Err(PortProblem::Refused));
        assert_eq!(router.state.lock().requests, 1);
        drop(mapper);
    }

    #[test]
    fn mapeo_perdido_se_recupera() {
        let router = Router::new(|_| {});
        let (mapper, reports) = spawn(router.settings());
        next(&reports).unwrap();
        for _ in 0..3 {
            router.state.lock().table.clear();
            until("vuelve a abrirlo", || router.table().len() == 1);
        }
        // Otro equipo se quedó con el puerto mientras tanto.
        router.state.lock().table = Router::occupy(PORT..PORT + 1);
        assert_eq!(next(&reports), Ok(external(PORT + 1)));
        drop(mapper);
    }

    #[test]
    fn sobrevive_a_que_el_router_se_reinicie() {
        let router = Router::new(|_| {});
        let (mapper, reports) = spawn(router.settings());
        next(&reports).unwrap();
        {
            let mut state = router.state.lock();
            state.table.clear();
            state.external_ip = "203.0.113.99".into();
        }
        router.restart_http();
        assert_eq!(next(&reports), Ok(SocketAddr::new("203.0.113.99".parse().unwrap(), PORT)));
        assert_eq!(router.table().len(), 1);
        drop(mapper);
        assert_eq!(router.table(), []);
    }

    #[test]
    fn avisa_si_cambia_la_direccion_publica() {
        let router = Router::new(|_| {});
        let (mapper, reports) = spawn(router.settings());
        next(&reports).unwrap();
        router.state.lock().external_ip = "203.0.113.8".into();
        assert_eq!(next(&reports), Ok(SocketAddr::new("203.0.113.8".parse().unwrap(), PORT)));
        assert_eq!(router.state.lock().adds.len(), 1, "el mapeo seguía ahí: no hacía falta repetirlo");
        drop(mapper);
    }

    #[test]
    fn renueva_a_la_mitad_del_plazo() {
        let router = Router::new(|_| {});
        let (mapper, reports) = spawn(Settings { lease_secs: 3, ..router.settings() });
        next(&reports).unwrap();
        until("la renovación", || router.state.lock().adds.len() == 2);
        let adds = router.state.lock().adds.clone();
        let gap = adds[1] - adds[0];
        assert!(gap >= Duration::from_millis(1450) && gap < Duration::from_secs(3), "{gap:?}");
        drop(mapper);
    }

    #[test]
    fn reutiliza_el_mapeo_que_dejo_una_ejecucion_anterior() {
        let left_behind = Entry { port: PORT, client: LOCAL.into(), internal_port: PORT, lease: 7200 };
        for no_overwrite in [false, true] {
            let router = Router::new(|s| {
                s.table = [Router::occupy(1..4), vec![left_behind.clone()]].concat();
                s.no_overwrite = no_overwrite;
            });
            let (mapper, reports) = spawn(Settings { lease_secs: 1, ..router.settings() });
            assert_eq!(next(&reports), Ok(external(PORT)), "sin sobrescribir: {no_overwrite}");
            // Y las renovaciones no van saltando de puerto.
            until("varias renovaciones", || router.state.lock().adds.len() >= 3);
            assert!(reports.try_recv().is_err());
            assert_eq!(router.table().len(), 4);
            drop(mapper);
        }
    }

    #[test]
    fn sin_direccion_publica_lo_explica_y_deja_el_puerto_abierto() {
        for (ip, why) in [
            ("100.64.3.2", PortProblem::Shared),
            ("100.127.255.254", PortProblem::Shared),
            ("192.168.0.10", PortProblem::Nested),
            ("10.1.1.1", PortProblem::Nested),
            ("0.0.0.0", PortProblem::Offline),
        ] {
            let router = Router::new(|s| s.external_ip = ip.into());
            let (mapper, reports) = spawn(router.settings());
            assert_eq!(next(&reports), Err(why), "{ip}");
            assert_eq!(router.table().len(), 1);
            router.state.lock().external_ip = EXTERNAL.into();
            assert_eq!(next(&reports), Ok(external(PORT)));
            drop(mapper);
        }
    }

    /// El PC mismo no tiene red. No hay a quién culpar en el router.
    #[test]
    fn sin_red_lo_dice_sin_buscar_ningun_router() {
        let router = Router::new(|_| {});
        let settings = Settings { own_ip: Box::new(|_| None), ..router.settings() };
        let (sender, reports) = unbounded();
        let any = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT);
        let mapper = PortMapper::spawn_with(settings, any, move |r| _ = sender.send(r));
        assert_eq!(next(&reports), Err(PortProblem::Offline));
        assert_eq!(router.state.lock().requests, 0);
        drop(mapper);
    }

    #[test]
    fn sin_router_avisa_y_soltarlo_no_espera() {
        let nobody = UdpSocket::bind((LOCAL, 0)).unwrap();
        let settings = |discovery| Settings {
            search_to: nobody.local_addr().unwrap(),
            own_ip: Box::new(local_ip_towards),
            trusted: vec![],
            discovery,
            lease_secs: 7200,
            check_every: Duration::from_secs(60),
            first_retry: Duration::from_secs(60),
            max_retry: Duration::from_secs(60),
            drop_wait: Duration::from_secs(10),
        };
        let (mapper, reports) = spawn(settings(Duration::from_millis(100)));
        assert_eq!(next(&reports), Err(PortProblem::Silent));
        let start = Instant::now();
        drop(mapper);
        let (mapper, _reports) = spawn(settings(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        drop(mapper);
        assert!(start.elapsed() < Duration::from_millis(1000), "{:?}", start.elapsed());
    }

    #[test]
    fn soltarlo_durante_la_busqueda_no_deja_nada_abierto() {
        let router = Router::new(|s| s.discovery_delay = Duration::from_millis(900));
        let (mapper, reports) = spawn(router.settings());
        std::thread::sleep(Duration::from_millis(100));
        drop(mapper);
        assert!(reports.recv_timeout(Duration::from_secs(10)).is_err());
        assert_eq!(router.state.lock().requests, 0);
    }

    #[test]
    fn un_router_colgado_no_retiene_mas_de_lo_previsto() {
        assert_eq!(Settings::default().drop_wait, Duration::from_secs(2));
        let router = Router::new(|s| s.delete_delay = Duration::from_secs(20));
        let drop_wait = Duration::from_millis(300);
        let (mapper, reports) = spawn(Settings { drop_wait, ..router.settings() });
        next(&reports).unwrap();
        let start = Instant::now();
        drop(mapper);
        let waited = start.elapsed();
        assert!(waited >= Duration::from_millis(290) && waited < Duration::from_secs(8), "{waited:?}");
    }

    /// Del cable al Wi-Fi, o el router le dio otra. El mapeo sigue en la tabla, pero ya
    /// no lleva a este equipo.
    #[test]
    fn si_cambia_la_direccion_del_pc_rehace_el_mapeo() {
        let router = Router::new(|_| {});
        let ip = Arc::new(Mutex::new(Ipv4Addr::LOCALHOST));
        let own = ip.clone();
        let settings = Settings { own_ip: Box::new(move |_| Some(*own.lock())), ..router.settings() };
        let (sender, reports) = unbounded();
        let any = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT);
        let mapper = PortMapper::spawn_with(settings, any, move |r| _ = sender.send(r));
        assert_eq!(next(&reports), Ok(external(PORT)));
        *ip.lock() = Ipv4Addr::new(127, 0, 0, 2);
        until("el mapeo nuevo", || router.table().iter().any(|e| e.client == "127.0.0.2"));
        let ours = Entry { port: PORT, client: "127.0.0.2".into(), internal_port: PORT, lease: 7200 };
        assert_eq!(router.table(), [ours], "en el puerto de siempre, que es el que el celular recuerda");
        assert!(reports.try_recv().is_err(), "la dirección pública no cambió");
        drop(mapper);
        assert_eq!(router.table(), []);
    }

    #[test]
    fn sin_direccion_local_usa_la_que_llega_al_router() {
        let router = Router::new(|_| {});
        let (sender, reports) = unbounded();
        let any = SocketAddrV4::new([0, 0, 0, 0].into(), PORT);
        let mapper = PortMapper::spawn_with(router.settings(), any, move |r| _ = sender.send(r));
        next(&reports).unwrap();
        assert_eq!(router.table()[0].client, LOCAL);
        drop(mapper);
    }
}
