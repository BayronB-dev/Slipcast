//! Le pregunta a un televisor por qué puerto se deja depurar.
//!
//! El que enseña junto al código solo sirve para el código. El otro es distinto, cambia cada vez y
//! Android lo anuncia en la red con mDNS. El adb de Slipcast no lo escucha, porque Windows avisaría
//! con una ventana del firewall; así que se le pregunta a él, y su respuesta sí llega.

use crate::{CableError, Cancel};
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

/// Donde contestan todos los equipos que se anuncian con mDNS.
pub(crate) const PORT: u16 = 5353;
const EVERYONE: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const SERVICE: &str = "_adb-tls-connect._tcp.local";
const PTR: u16 = 12;
const SRV: u16 = 33;
/// Internet, y que contesten solo a quien pregunta.
const CLASS: u16 = 0x8001;

const PATIENCE: Duration = Duration::from_secs(6);
const ASK_EVERY: Duration = Duration::from_millis(500);
/// Lo que se le deja contestar a él solo. Después se pregunta a toda la red, que es lo que manda la norma.
const ALONE: Duration = Duration::from_millis(1200);

/// `name`: como se anuncia, si se sabe. `None` si no contesta.
pub(crate) fn find_port(
    television: Ipv4Addr,
    name: Option<&str>,
    mdns_port: u16,
    cancel: Cancel,
) -> Result<Option<u16>, CableError> {
    let socket = match open(television, mdns_port) {
        Ok(socket) => socket,
        Err(error) => {
            log::warn!("no se puede preguntar al televisor: {error}");
            return Ok(None);
        }
    };
    let question = question(name);
    let start = Instant::now();
    let mut asked: Option<Instant> = None;
    let mut answer = [0; 4096];
    while start.elapsed() < PATIENCE {
        cancel.check()?;
        if asked.is_none_or(|at| at.elapsed() >= ASK_EVERY) {
            asked = Some(Instant::now());
            // Lo que se pierda se vuelve a preguntar enseguida.
            let _ = socket.send_to(&question, (television, mdns_port));
            if start.elapsed() >= ALONE {
                let _ = socket.send_to(&question, (EVERYONE, mdns_port));
            }
        }
        match socket.recv_from(&mut answer) {
            Ok((size, from)) if from.ip() == television => {
                if let Some(port) = read_port(&answer[..size]) {
                    return Ok(Some(port));
                }
            }
            Ok(_) => {}
            Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
            // Que nadie escuche ahí llega como un error al leer: puede que a la próxima sí.
            Err(_) => cancel.sleep(Duration::from_millis(50))?,
        }
    }
    Ok(None)
}

/// En la tarjeta de red por la que se llega al televisor: puede haber varias.
fn open(television: Ipv4Addr, mdns_port: u16) -> io::Result<UdpSocket> {
    let route = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // En UDP, esto no envía nada.
    route.connect((television, mdns_port))?;
    let socket = UdpSocket::bind((route.local_addr()?.ip(), 0))?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    Ok(socket)
}

fn question(name: Option<&str>) -> Vec<u8> {
    let mut asked = vec![(SERVICE.to_owned(), PTR)];
    // Casi todos añaden el puerto al decir su nombre; a quien no, se le pide.
    asked.extend(name.map(|name| (format!("{name}.{SERVICE}"), SRV)));
    let mut message = vec![0; 12];
    message[5] = asked.len() as u8;
    for (name, kind) in asked {
        for label in name.split('.') {
            message.push(label.len() as u8);
            message.extend(label.as_bytes());
        }
        message.push(0);
        message.extend(kind.to_be_bytes());
        message.extend(CLASS.to_be_bytes());
    }
    message
}

/// El puerto que anuncia, si el mensaje lo trae. No se fía de nada de lo que diga.
fn read_port(message: &[u8]) -> Option<u16> {
    let count = |at| number(message, at).map(u32::from);
    let (questions, records) = (count(4)?, count(6)? + count(8)? + count(10)?);
    let mut at = 12;
    for _ in 0..questions {
        at = read_name(message, at)?.1 + 4;
    }
    for _ in 0..records {
        let (name, rest) = read_name(message, at)?;
        let (kind, length) = (number(message, rest)?, number(message, rest + 8)?);
        let data = rest + 10;
        if kind == SRV && name.to_ascii_lowercase().ends_with(&format!(".{SERVICE}")) {
            return number(message, data + 4).filter(|port| *port != 0);
        }
        at = data + usize::from(length);
    }
    None
}

/// Un nombre y dónde sigue el mensaje. Su final puede estar escrito en otro sitio anterior.
fn read_name(message: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let (mut piece, mut next) = (at, None);
    loop {
        let length = usize::from(*message.get(at)?);
        match length {
            0 => return Some((name, next.unwrap_or(at + 1))),
            1..=63 => {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&String::from_utf8_lossy(message.get(at + 1..at + 1 + length)?));
                at += 1 + length;
            }
            0xC0.. => {
                let target = usize::from(number(message, at)? & 0x3FFF);
                // Siempre más atrás que lo ya leído: si no, daría vueltas para siempre.
                if target >= piece {
                    return None;
                }
                next.get_or_insert(at + 2);
                (at, piece) = (target, target);
            }
            _ => return None,
        }
    }
}

fn number(message: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// Lo que contesta el `mdnsd` de Android a quien pregunta desde un puerto cualquiera: repite la
    /// pregunta, dice su nombre y añade el puerto y los datos. Los nombres repetidos, abreviados.
    fn answer(port: u16) -> Vec<u8> {
        let mut message = question(None);
        message[2] = 0x84;
        message[7] = 1;
        message[11] = 2;
        let service = [0xC0, 12];
        let instance = [0xC0, message.len() as u8 + 12];
        message.extend(service);
        message.extend([0, 12, 0, 1, 0, 0, 0, 10, 0, 17, 14]);
        message.extend(b"adb-G0K1-AbCdE");
        message.extend(service);
        message.extend(instance);
        message.extend([0, 16, 0, 1, 0, 0, 0, 10, 0, 4, 3]);
        message.extend(b"v=1");
        message.extend(instance);
        message.extend([0, 33, 0, 1, 0, 0, 0, 10, 0, 8, 0, 0, 0, 0]);
        message.extend(port.to_be_bytes());
        message.extend(service);
        message
    }

    #[test]
    fn encuentra_el_puerto_entre_lo_demas() {
        assert_eq!(read_port(&answer(41235)), Some(41235));
        assert_eq!(read_port(&answer(0)), None, "cero no es un puerto");
        assert_eq!(read_port(&question(None)), None, "una pregunta no contesta nada");
        // De otro servicio, o con el nombre pegado al de otra cosa.
        let other = |from: &[u8], to: &[u8]| {
            let mut message = answer(41235);
            let at = message.windows(from.len()).position(|part| part == from).unwrap();
            message[at..at + from.len()].copy_from_slice(to);
            message
        };
        assert_eq!(read_port(&other(b"_adb-tls-connect", b"_adb-tls-pairing")), None);
        assert_eq!(read_port(&other(b"_adb-tls-connect", b"_ADB-TLS-Connect")), Some(41235));
    }

    #[test]
    fn la_pregunta_nombra_el_servicio_y_al_televisor() {
        let message = question(Some("adb-G0K1-AbCdE"));
        assert_eq!(&message[..12], [0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0]);
        let (service, next) = read_name(&message, 12).unwrap();
        assert_eq!(service, SERVICE);
        assert_eq!(message[next..next + 4], [0, 12, 0x80, 1]);
        let (name, next) = read_name(&message, next + 4).unwrap();
        assert_eq!(name, format!("adb-G0K1-AbCdE.{SERVICE}"));
        assert_eq!(message[next..], [0, 33, 0x80, 1]);
    }

    /// Cualquiera de la red puede contestar cualquier cosa.
    #[test]
    fn un_mensaje_mal_hecho_no_rompe_nada() {
        let good = answer(41235);
        for end in 0..good.len() - 2 {
            assert_eq!(read_port(&good[..end]), None, "cortado en {end}");
        }
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..20_000 {
            let mut message = good.clone();
            for _ in 0..3 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let at = seed as usize % message.len();
                message[at] = (seed >> 32) as u8;
            }
            read_port(&message);
        }
        // Un nombre que se señala a sí mismo, y dos que se señalan el uno al otro.
        let mut head = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        assert_eq!(read_name(&[head.as_slice(), &[0xC0, 12]].concat(), 12), None);
        head.extend([1, b'a', 0xC0, 12]);
        assert_eq!(read_name(&head, 12), None);
        assert_eq!(read_name(&head, 14), None);
    }

    /// Un televisor en 127.0.0.1 que contesta a la segunda, después de otro mensaje que no dice nada
    /// y de otro equipo que también se anuncia.
    #[test]
    fn insiste_hasta_que_contesta_y_se_rinde_si_no() {
        let television = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let other = UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 2), 0)).unwrap();
        let port = television.local_addr().unwrap().port();
        let answering = std::thread::spawn(move || {
            let mut asked = [0; 512];
            for reply in [b"nada".to_vec(), answer(41235)] {
                let (size, from) = television.recv_from(&mut asked).unwrap();
                assert_eq!(asked[..size], question(Some("adb-x")));
                other.send_to(&answer(5555), from).unwrap();
                television.send_to(&reply, from).unwrap();
            }
        });
        let found = find_port(Ipv4Addr::LOCALHOST, Some("adb-x"), port, Cancel::NEVER);
        assert_eq!(found, Ok(Some(41235)));
        answering.join().unwrap();

        // Ya no hay nadie en ese puerto.
        let start = Instant::now();
        assert_eq!(find_port(Ipv4Addr::LOCALHOST, None, port, Cancel::NEVER), Ok(None));
        assert!((PATIENCE..PATIENCE * 2).contains(&start.elapsed()), "{:?}", start.elapsed());
        let gone = AtomicBool::new(true);
        let cancelled = find_port(Ipv4Addr::LOCALHOST, None, port, Cancel(&gone));
        assert_eq!(cancelled, Err(CableError::Cancelled));
    }
}
