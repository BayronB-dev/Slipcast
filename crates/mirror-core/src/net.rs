//! Los sockets UDP del punto de conexión y la espera del hilo que los atiende.

pub(crate) mod interfaces;
pub(crate) mod system;

use crate::pairing::Digits;
use interfaces::Interface;
use parking_lot::Mutex;
use polling::{Event, Events, PollMode, Poller};
use quinn_udp::{RecvMeta, Transmit, UdpSocketState, BATCH_SIZE};
use socket2::{Domain, Protocol, Socket, Type};
use std::io::{self, ErrorKind, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Absorbe las ráfagas mientras el hilo atiende otra cosa.
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;
/// Lo máximo que puede ocupar un datagrama, o varios que el sistema entregue juntos.
const MAX_DATAGRAM: usize = 64 * 1024;
/// Lo que se lee de una vez: ni un cuadro grande ni un aluvión de basura deben retrasar
/// lo que haya que enviar.
const MAX_READS: usize = 8;

struct Port {
    socket: UdpSocket,
    /// Con `quinn-udp` cada datagrama trae la dirección local a la que llegó, y sale
    /// por la que se indique.
    state: UdpSocketState,
}

impl Port {
    fn open(ip: IpAddr, port: u16) -> io::Result<Self> {
        let addr = SocketAddr::new(ip, port);
        let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
        if addr.is_ipv6() {
            socket.set_only_v6(true)?;
        } else {
            socket.set_broadcast(true)?;
        }
        // Sin esto, en Windows cualquier programa puede pedir el mismo puerto en una sola de las direcciones del
        // equipo, y se queda con todo lo que llegue a ella.
        #[cfg(windows)]
        socket.set_exclusive_address(true)?;
        // Si el sistema pone un tope menor, sirve igual.
        let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
        let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
        socket.bind(&addr.into())?;
        let socket = UdpSocket::from(socket);
        system::ignore_unreachable(&socket);
        let state = UdpSocketState::new((&socket).into())?;
        Ok(Self { socket, state })
    }
}

/// Lo que llega, antes de repartirlo.
pub(crate) struct Buffers(Vec<Vec<u8>>);

impl Buffers {
    pub fn new() -> Self {
        Self(vec![vec![0; MAX_DATAGRAM]; BATCH_SIZE.min(MAX_READS)])
    }
}

/// Lo que las pruebas le hacen a la red.
#[derive(Default)]
pub(crate) struct Tricks {
    /// Descarta todo, como si se hubiera caído.
    pub cut: AtomicBool,
    /// Lo que va y viene del primero pasa por el segundo, y nada más entra ni sale.
    pub detour: OnceLock<(SocketAddr, SocketAddr)>,
    /// Las cifras de la próxima petición de cerca, en vez de unas al azar.
    pub digits: Mutex<Option<Digits>>,
}

impl Tricks {
    /// Adónde va de verdad lo que se envía a `to`.
    fn outgoing(&self, to: SocketAddr) -> Option<SocketAddr> {
        match self.detour.get() {
            _ if self.cut.load(Relaxed) => None,
            None => Some(to),
            Some((peer, via)) => (to == *peer).then_some(*via),
        }
    }

    /// De quién es lo que llegó desde `from`.
    fn incoming(&self, from: SocketAddr) -> Option<SocketAddr> {
        match self.detour.get() {
            _ if self.cut.load(Relaxed) => None,
            None => Some(from),
            Some((peer, via)) => (from == *via).then_some(*peer),
        }
    }
}

/// Por qué tarjeta de red se envía.
#[derive(Default)]
struct Exit {
    interfaces: Vec<Interface>,
    /// La que se le indicó al sistema la última vez; con 0 elige él.
    chosen: u32,
}

impl Exit {
    /// La que hay que indicarle para llegar a `to`, o `None` si sigue siendo la misma. Con una VPN elige
    /// siempre él: Android descarta lo que vuelve por fuera de ella.
    fn change(&mut self, to: IpAddr) -> Option<u32> {
        let vpn = self.interfaces.iter().any(|i| i.index == 0);
        let neighbor = self.interfaces.iter().find(|i| !vpn && i.is_neighbor(to));
        let wanted = neighbor.map_or(0, |i| i.index);
        (std::mem::replace(&mut self.chosen, wanted) != wanted).then_some(wanted)
    }
}

/// Un socket para IPv4 y, si el equipo lo admite, otro para IPv6 en el mismo puerto.
pub(crate) struct Sockets {
    v4: Port,
    v6: Option<Port>,
    /// Por dónde sale lo de IPv4.
    exit: Mutex<Exit>,
    /// Con él, otros hilos despiertan al que espera en [`Self::wait`].
    pub poller: Arc<Poller>,
    pub tricks: Arc<Tricks>,
}

impl Sockets {
    /// El primero de esos puertos que esté libre; si todos están ocupados, uno al azar.
    pub fn open(ports: &[u16], loopback_only: bool) -> io::Result<Self> {
        let ip = if loopback_only { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let free = |port: &u16| {
            Port::open(ip.into(), *port)
                .inspect_err(|e| log::warn!("el puerto {port} no está disponible: {e}"))
                .ok()
        };
        let v4 = ports.iter().find_map(free).map_or_else(|| Port::open(ip.into(), 0), Ok)?;
        let port = v4.socket.local_addr()?.port();
        let v6 = if loopback_only {
            None
        } else {
            let opened = Port::open(Ipv6Addr::UNSPECIFIED.into(), port);
            opened.map_err(|e| log::info!("sin IPv6: {e}")).ok()
        };
        let (exit, poller, tricks) = (Mutex::default(), Arc::new(Poller::new()?), Arc::default());
        let sockets = Self { v4, v6, exit, poller, tricks };
        for port in sockets.ports() {
            // SAFETY: `Drop` los retira antes de que se cierren.
            unsafe { sockets.poller.add_with_mode(&port.socket, Event::readable(0), PollMode::Level) }?;
        }
        Ok(sockets)
    }

    fn ports(&self) -> impl Iterator<Item = &Port> {
        [Some(&self.v4), self.v6.as_ref()].into_iter().flatten()
    }

    pub fn port(&self) -> u16 {
        self.v4.socket.local_addr().map_or(0, |addr| addr.port())
    }

    /// Las tarjetas de red que tiene ahora el equipo, la preferida primero.
    pub fn set_interfaces(&self, interfaces: Vec<Interface>) {
        self.exit.lock().interfaces = interfaces;
    }

    /// Android envía por la red por defecto lo que no diga por dónde salir. En una Wi-Fi sin internet esa
    /// es la móvil, y al PC de casa no le llegaría nada.
    fn choose_exit(&self, to: IpAddr) {
        let Some(index) = self.exit.lock().change(to) else { return };
        // Pasa si la tarjeta acaba de desaparecer. La lista nueva llega con el aviso de cambio de red.
        if let Err(e) = system::set_exit(&self.v4.socket, index) {
            log::debug!("no se pudo elegir la tarjeta de red {index}: {e}");
        }
    }

    /// Envía desde la dirección local indicada, o la que elija el sistema. Un fallo es
    /// un datagrama perdido, como los que pierde la red: quien lo necesite lo repetirá.
    pub fn send(&self, from: Option<IpAddr>, to: SocketAddr, data: &[u8]) {
        let Some(to) = self.tricks.outgoing(to) else { return };
        let port = if to.is_ipv4() { Some(&self.v4) } else { self.v6.as_ref() };
        let Some(port) = port else { return };
        // Windows ya envía a cada vecino por su tarjeta.
        if cfg!(unix) && to.is_ipv4() {
            self.choose_exit(to.ip());
        }
        let datagram =
            Transmit { destination: to, ecn: None, contents: data, segment_size: None, src_ip: from };
        if let Err(e) = port.state.try_send((&port.socket).into(), &datagram) {
            log::debug!("no salió un datagrama de {} bytes: {e}", data.len());
        }
    }

    /// Reparte lo que haya llegado: origen, dirección local y datos. Devuelve si puede
    /// quedar más.
    pub fn receive(&self, buffers: &mut Buffers, mut each: impl FnMut(SocketAddr, IpAddr, &[u8])) -> bool {
        let mut pending = false;
        for port in self.ports() {
            let mut reads = 0;
            loop {
                if reads >= MAX_READS {
                    pending = true;
                    break;
                }
                let mut meta = [RecvMeta::default(); BATCH_SIZE];
                let mut slices: Vec<_> = buffers.0.iter_mut().map(|b| IoSliceMut::new(b)).collect();
                let result = port.state.recv((&port.socket).into(), &mut slices, &mut meta);
                reads += result.as_ref().map_or(1, |count| *count);
                match result {
                    Ok(count) => {
                        for (buffer, meta) in buffers.0.iter().zip(&meta[..count]) {
                            let Some(from) = self.tricks.incoming(meta.addr) else { continue };
                            let local = meta.dst_ip.unwrap_or(Ipv4Addr::UNSPECIFIED.into());
                            for datagram in buffer[..meta.len].chunks(meta.stride.max(1)) {
                                each(from, local, datagram);
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // Casi siempre es el eco de un envío que nadie recibió.
                    Err(e) => log::debug!("lectura fallida: {e}"),
                }
            }
        }
        pending
    }

    /// Duerme hasta que llegue algo, alguien avise o sea la hora.
    pub fn wait(&self, events: &mut Events, until: Option<Instant>) {
        if until.is_some_and(|at| at <= Instant::now()) {
            return;
        }
        events.clear();
        let result = match until {
            Some(at) => self.poller.wait_deadline(events, at),
            None => self.poller.wait(events, None),
        };
        if let Err(e) = result {
            log::error!("no se pudo vigilar la red: {e}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Sockets {
    fn drop(&mut self) {
        for port in self.ports() {
            let _ = self.poller.delete(&port.socket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(port: u16) -> Sockets {
        Sockets::open(&[port], true).unwrap()
    }

    fn address(sockets: &Sockets) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, sockets.port()))
    }

    fn next(sockets: &Sockets) -> (SocketAddr, IpAddr, Vec<u8>) {
        let (mut buffers, mut events, mut got) = (Buffers::new(), Events::new(), None);
        let limit = Instant::now() + Duration::from_secs(5);
        while got.is_none() {
            assert!(Instant::now() < limit, "no llegó nada");
            sockets.wait(&mut events, Some(limit));
            sockets.receive(&mut buffers, |from, local, data| {
                got.get_or_insert((from, local, data.to_vec()));
            });
        }
        got.unwrap()
    }

    #[test]
    fn cada_datagrama_trae_su_origen_y_su_destino() {
        let (a, b) = (open(0), open(0));
        a.send(None, address(&b), b"hola");
        let local = IpAddr::from(Ipv4Addr::LOCALHOST);
        assert_eq!(next(&b), (address(&a), local, b"hola".to_vec()));
        b.send(Some(local), address(&a), &[7; 1200]);
        assert_eq!(next(&a), (address(&b), local, vec![7; 1200]));
    }

    #[test]
    fn el_socket_de_ipv6_tambien_sabe_a_que_direccion_le_escriben() {
        let local = IpAddr::from(Ipv6Addr::LOCALHOST);
        let (Ok(a), Ok(b)) = (Port::open(local, 0), Port::open(local, 0)) else {
            return println!("este equipo no tiene IPv6");
        };
        let to = b.socket.local_addr().unwrap();
        let datagram = Transmit {
            destination: to,
            ecn: None,
            contents: b"hola",
            segment_size: None,
            src_ip: Some(local),
        };
        a.state.try_send((&a.socket).into(), &datagram).unwrap();
        let (mut buffer, mut meta) = (vec![0; MAX_DATAGRAM], [RecvMeta::default(); BATCH_SIZE]);
        let limit = Instant::now() + Duration::from_secs(5);
        while b.state.recv((&b.socket).into(), &mut [IoSliceMut::new(&mut buffer)], &mut meta).is_err() {
            assert!(Instant::now() < limit, "no llegó nada");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((meta[0].addr, meta[0].dst_ip), (a.socket.local_addr().unwrap(), Some(local)));
        assert_eq!(&buffer[..meta[0].len], b"hola");
    }

    /// Quien imita una red mala se pone en medio: si algo se saltara el rodeo, mediría otra cosa.
    #[test]
    fn con_un_rodeo_nada_pasa_por_otro_sitio() {
        let (phone, pc, middle) = (open(0), open(0), open(0));
        let all = |sockets: &Sockets| {
            let mut got = vec![next(sockets)];
            std::thread::sleep(Duration::from_millis(20));
            sockets.receive(&mut Buffers::new(), |from, local, data| got.push((from, local, data.to_vec())));
            got
        };
        let local = IpAddr::from(Ipv4Addr::LOCALHOST);
        phone.tricks.detour.set((address(&pc), address(&middle))).unwrap();
        phone.send(None, address(&middle), b"a otro");
        phone.send(None, address(&pc), b"ida");
        assert_eq!(all(&middle), [(address(&phone), local, b"ida".to_vec())]);
        pc.send(None, address(&phone), b"directo");
        middle.send(None, address(&phone), b"vuelta");
        assert_eq!(all(&phone), [(address(&pc), local, b"vuelta".to_vec())]);
    }

    /// Android no lo haría solo: en una Wi-Fi sin internet, lo que no dice por dónde salir se va por la
    /// red móvil.
    #[test]
    fn a_cada_vecino_se_le_escribe_por_su_tarjeta() {
        let card = |ip: [u8; 4], prefix, index| Interface {
            ip: ip.into(),
            prefix,
            broadcast: None,
            mac: None,
            index,
        };
        let interfaces = vec![card([192, 168, 1, 20], 24, 23), card([10, 40, 7, 9], 30, 12)];
        let mut exit = Exit { interfaces, chosen: 0 };
        let pc = IpAddr::from([192, 168, 1, 10]);
        let everyone = IpAddr::from([192, 168, 1, 255]);
        let internet = IpAddr::from([203, 0, 113, 7]);
        assert_eq!(exit.change(pc), Some(23));
        assert_eq!(exit.change(pc), None, "al sistema solo se le llama cuando cambia");
        assert_eq!(exit.change(everyone), None);
        assert_eq!(exit.change(internet), Some(0), "lo de fuera va por donde diga el sistema");
        assert_eq!(exit.change(internet), None);
        assert_eq!(exit.change(pc), Some(23));

        // Al reconectar, la misma tarjeta puede tener otro número.
        exit.interfaces[0].index = 31;
        assert_eq!(exit.change(pc), Some(31));
        // Con dos en la misma red vale la preferida, que va primero.
        exit.interfaces.insert(0, card([192, 168, 1, 21], 24, 5));
        assert_eq!(exit.change(pc), Some(5));
        // Con una VPN, que va sin número, lo que volviera por fuera de ella no llegaría a la app.
        exit.interfaces.push(card([10, 8, 0, 2], 24, 0));
        assert_eq!(exit.change(pc), Some(0));
        exit.interfaces.pop();
        assert_eq!(exit.change(pc), Some(5));
        // Fuera de casa, el PC ya no es vecino.
        exit.interfaces.drain(..2);
        assert_eq!(exit.change(pc), Some(0));
    }

    /// En Windows, escribir a quien ya no escucha hace fallar las lecturas siguientes.
    #[test]
    fn un_destino_que_no_existe_no_estropea_el_socket() {
        let a = open(0);
        let gone = address(&open(0));
        for _ in 0..20 {
            a.send(None, gone, b"nadie");
        }
        // Destinos imposibles desde aquí.
        a.send(None, "[2001:db8::1]:9".parse().unwrap(), b"sin IPv6");
        a.send(Some("192.0.2.1".parse().unwrap()), gone, b"origen ajeno");
        a.send(None, gone, &[0; 70_000]);
        let b = open(0);
        b.send(None, address(&a), b"sigo aqui");
        assert_eq!(next(&a).2, b"sigo aqui");
    }

    #[test]
    fn un_puerto_ocupado_se_cambia_por_el_siguiente_que_este_libre() {
        let [taken, also_taken, free] = [open(0), open(0), open(0)];
        let ports = [&taken, &also_taken, &free].map(Sockets::port);
        drop(free);
        // Al volver a abrirse da con el mismo: si fuera otro al azar cada vez, habría que buscarlo siempre.
        for _ in 0..2 {
            assert_eq!(Sockets::open(&ports, true).unwrap().port(), ports[2]);
        }
        let busy = Sockets::open(&ports, true).unwrap();
        let any = Sockets::open(&ports, true).unwrap().port();
        assert!(any != 0 && !ports.contains(&any), "con todos ocupados, uno al azar");
        drop((taken, busy));
        assert_eq!(Sockets::open(&ports, true).unwrap().port(), ports[0], "manda el orden");
    }

    /// Que con eso nadie se cuele lo hace Windows. Verlo aquí exigiría abrir el puerto en todas las direcciones, y
    /// el firewall preguntaría en la pantalla.
    #[cfg(windows)]
    #[test]
    fn el_puerto_no_se_comparte() {
        let sockets = open(0);
        assert!(socket2::SockRef::from(&sockets.v4.socket).exclusive_address().unwrap());
    }

    #[test]
    fn el_aviso_y_la_hora_despiertan_al_que_espera() {
        let (sockets, mut events) = (open(0), Events::new());
        sockets.poller.notify().unwrap();
        let start = Instant::now();
        sockets.wait(&mut events, None);
        assert!(start.elapsed() < Duration::from_secs(1));
        sockets.wait(&mut events, Some(start + Duration::from_millis(60)));
        assert!(start.elapsed() >= Duration::from_millis(59), "{:?}", start.elapsed());
    }
}
