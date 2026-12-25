//! Un intermediario que imita una red mala entre el celular simulado y el PC: retardo,
//! pérdidas y un tope de velocidad con su cola, como la de un router.

use anyhow::Result;
use crossbeam_channel::{unbounded, Receiver};
use mirror_core::clock::mono_us;
use socket2::SockRef;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Lo que ocupan en la red las cabeceras de cada datagrama.
const HEADERS: usize = 28;
/// Al soltarlo aún recoge lo último que se envió, que suele ser una despedida.
const LAST_CALL: Duration = Duration::from_millis(100);

/// Cómo es la red, igual en los dos sentidos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conditions {
    /// Retardo que añade, de ida y vuelta.
    pub rtt: Duration,
    /// Parte de los datagramas que se pierde, de 0 a 1.
    pub loss: f64,
    /// Lo que cabe por segundo. Lo demás hace cola.
    pub bps: Option<u64>,
    /// Cuánto puede esperar en la cola algo antes de que ya no quepa y se pierda.
    pub queue: Duration,
}

impl Default for Conditions {
    fn default() -> Self {
        Self { rtt: Duration::ZERO, loss: 0.0, bps: None, queue: Duration::from_millis(500) }
    }
}

/// Lo que pasó por un sentido.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub datagrams: u64,
    pub lost: u64,
    /// No cabían en la cola.
    pub dropped: u64,
    /// Lo que más esperó uno en la cola.
    pub longest_wait_us: u64,
}

pub struct Middle {
    addr: SocketAddr,
    conditions: Arc<Mutex<Conditions>>,
    traffic: [Arc<Mutex<Traffic>>; 2],
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Middle {
    /// Se pone delante de `pc`. Lo que le llegue a [`Self::addr`] se lo pasa, y le
    /// devuelve las respuestas a quien le escribió el último.
    pub fn start(pc: SocketAddr, conditions: Conditions) -> Result<Self> {
        let open = || -> Result<Arc<UdpSocket>> {
            let socket = UdpSocket::bind("127.0.0.1:0")?;
            // Un cuadro entero llega de golpe: lo que se pierda aquí no estaba previsto.
            SockRef::from(&socket).set_recv_buffer_size(4 * 1024 * 1024)?;
            // Para notar que hay que terminar.
            socket.set_read_timeout(Some(LAST_CALL / 2))?;
            Ok(Arc::new(socket))
        };
        let (front, back) = (open()?, open()?);
        let addr = front.local_addr()?;
        let mut middle = Self {
            addr,
            conditions: Arc::new(Mutex::new(conditions)),
            traffic: Default::default(),
            stop: Arc::default(),
            threads: Vec::new(),
        };
        let phone = Arc::new(Mutex::new(None));
        let seen = phone.clone();
        middle.carry(0, front.clone(), back.clone(), move |from| {
            *seen.lock().unwrap() = Some(from);
            Some(pc)
        });
        middle.carry(1, back, front, move |from| phone.lock().unwrap().filter(|_| from == pc));
        Ok(middle)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Cambia la red en marcha.
    pub fn set(&self, conditions: Conditions) {
        *self.conditions.lock().unwrap() = conditions;
    }

    /// Lo que pasó hacia el PC y hacia el celular.
    pub fn traffic(&self) -> [Traffic; 2] {
        [0, 1].map(|way| *self.traffic[way].lock().unwrap())
    }

    /// Lleva lo que llegue por `from` adonde diga `target` según su origen.
    fn carry(
        &mut self,
        way: usize,
        from: Arc<UdpSocket>,
        to: Arc<UdpSocket>,
        target: impl Fn(SocketAddr) -> Option<SocketAddr> + Send + 'static,
    ) {
        let (conditions, traffic, stop) =
            (self.conditions.clone(), self.traffic[way].clone(), self.stop.clone());
        let (line, flying) = unbounded();
        self.threads.push(thread::spawn(move || {
            let mut bottleneck = Bottleneck { free_us: 0, dice: 0x9E37_79B9_7F4A_7C15 + way as u64 };
            let mut buffer = vec![0; 64 * 1024];
            let mut end = None;
            loop {
                let now = Instant::now();
                if stop.load(Relaxed) && *end.get_or_insert(now + LAST_CALL) <= now {
                    break;
                }
                // Nada nuevo o, en Windows, el eco de un envío que nadie recibió.
                let Ok((len, source)) = from.recv_from(&mut buffer) else { continue };
                let Some(target) = target(source) else { continue };
                let conditions = *conditions.lock().unwrap();
                let pass = bottleneck.pass(len, mono_us(), &conditions, &mut traffic.lock().unwrap());
                if let Some(due_us) = pass {
                    let _ = line.send((due_us, target, buffer[..len].to_vec()));
                }
            }
        }));
        self.threads.push(thread::spawn(move || deliver(&flying, &to)));
    }
}

impl Drop for Middle {
    /// Espera a que llegue lo que está en camino.
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.threads.drain(..).for_each(|thread| drop(thread.join()));
    }
}

type Flying = (u64, SocketAddr, Vec<u8>);

fn deliver(flying: &Receiver<Flying>, to: &UdpSocket) {
    for (due_us, target, data) in flying {
        let wait = Duration::from_micros(due_us.saturating_sub(mono_us()));
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        let _ = to.send_to(&data, target);
    }
}

struct Bottleneck {
    /// Cuándo termina de salir lo que ya está en la cola.
    free_us: u64,
    dice: u64,
}

impl Bottleneck {
    /// Cuándo llega al otro lado algo que entra ahora, o `None` si se pierde.
    fn pass(&mut self, len: usize, now_us: u64, c: &Conditions, traffic: &mut Traffic) -> Option<u64> {
        traffic.datagrams += 1;
        let wait_us = self.free_us.saturating_sub(now_us);
        if wait_us > c.queue.as_micros() as u64 {
            traffic.dropped += 1;
            return None;
        }
        traffic.longest_wait_us = traffic.longest_wait_us.max(wait_us);
        let on_wire_us = c.bps.map_or(0, |bps| ((len + HEADERS) as u64 * 8_000_000).div_ceil(bps.max(1)));
        self.free_us = now_us + wait_us + on_wire_us;
        if self.chance(c.loss) {
            traffic.lost += 1;
            return None;
        }
        Some(self.free_us + c.rtt.as_micros() as u64 / 2)
    }

    fn chance(&mut self, probability: f64) -> bool {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        ((self.dice % 1_000_000) as f64) < probability * 1e6
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn far(name: &str) -> UdpSocket {
        let socket = UdpSocket::bind("127.0.0.1:0").expect(name);
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        socket
    }

    fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
        let mut buffer = [0; 2_000];
        let (len, from) = socket.recv_from(&mut buffer).expect("no llegó nada");
        (buffer[..len].to_vec(), from)
    }

    #[test]
    fn lleva_en_los_dos_sentidos_con_su_retardo() {
        let (pc, phone) = (far("pc"), far("celular"));
        let conditions = Conditions { rtt: Duration::from_millis(60), ..Conditions::default() };
        let middle = Middle::start(pc.local_addr().unwrap(), conditions).unwrap();
        let start = Instant::now();
        phone.send_to(b"hola", middle.addr()).unwrap();
        let (data, back) = receive(&pc);
        assert_eq!(data, b"hola");
        pc.send_to(b"qu\xC3\xA9 tal", back).unwrap();
        assert_eq!(receive(&phone), ("qué tal".into(), middle.addr()));
        let took = start.elapsed().as_millis();
        assert!((59..110).contains(&took), "{took} ms");
        // Un extraño no se cuela entre los dos.
        far("extraño").send_to(b"yo", back).unwrap();
        phone.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
        assert!(phone.recv_from(&mut [0; 100]).is_err());
    }

    /// Quien cuelga suelta también al intermediario, y su despedida va por el camino.
    #[test]
    fn lo_que_esta_en_camino_llega_aunque_se_suelte() {
        let (pc, phone) = (far("pc"), far("celular"));
        let conditions = Conditions { rtt: Duration::from_millis(300), ..Conditions::default() };
        let middle = Middle::start(pc.local_addr().unwrap(), conditions).unwrap();
        phone.send_to("adiós".as_bytes(), middle.addr()).unwrap();
        drop(middle);
        assert_eq!(receive(&pc).0, "adiós".as_bytes());
    }

    #[test]
    fn el_tope_hace_cola_y_lo_que_no_cabe_se_pierde() {
        let c =
            Conditions { bps: Some(1_000_000), queue: Duration::from_millis(50), ..Conditions::default() };
        let (mut line, mut traffic) = (Bottleneck { free_us: 0, dice: 1 }, Traffic::default());
        // Cada uno ocupa 8 ms; caben los que empiecen a salir en 50 ms.
        let times: Vec<_> = (0..20).map(|_| line.pass(972, 1_000_000, &c, &mut traffic)).collect();
        let arrived: Vec<_> = times.iter().flatten().map(|at| at - 1_000_000).collect();
        assert_eq!(arrived, [8_000, 16_000, 24_000, 32_000, 40_000, 48_000, 56_000]);
        assert_eq!((traffic.datagrams, traffic.dropped, traffic.longest_wait_us), (20, 13, 48_000));
        assert_eq!(line.pass(972, 2_000_000, &c, &mut traffic), Some(2_008_000), "la cola se vacía");
    }

    #[test]
    fn pierde_la_parte_que_se_le_pide() {
        let c = Conditions { loss: 0.02, ..Conditions::default() };
        let (mut line, mut traffic) = (Bottleneck { free_us: 0, dice: 1 }, Traffic::default());
        (0..50_000).for_each(|_| _ = line.pass(100, 0, &c, &mut traffic));
        assert!((800..1_200).contains(&traffic.lost), "{traffic:?}");
    }
}
