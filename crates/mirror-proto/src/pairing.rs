//! Cómo se une un celular a un PC: los datagramas y el código QR.
//!
//! Hay tres vías (código, cercanía y cable) y un solo acuerdo, con distinto secreto. Aquí está lo que
//! viaja; el acuerdo es `mirror_core::pairing`, y a quién se atiende lo decide su `endpoint`.
//!
//! Datagrama: `0xF6 | 3 | tipo | sesión(8) | cuerpo`.
//!
//! | Tipo | De | Cuerpo |
//! |---|---|---|
//! | [`Seek`](PairKind::Seek) | celular, a toda la red | [`Seek`] |
//! | [`Here`](PairKind::Here) | PC | [`Here`] |
//! | [`Ask`](PairKind::Ask) | celular | [`Ask`] |
//! | [`Prompt`](PairKind::Prompt) | PC | vacío: «te oí, espera» |
//! | [`PcProof`](PairKind::PcProof) | PC | su mensaje de SPAKE2 (32) y, cifrado, [`PcProof`] |
//! | [`PhoneProof`](PairKind::PhoneProof) | celular | el mismo [`Ask`] y, cifrado, [`PhoneProof`] |
//! | [`Confirm`](PairKind::Confirm) | PC | cifrado, [`Confirm`] |
//! | [`Accept`](PairKind::Accept) | PC | cifrado, [`Accept`] |
//! | [`Refuse`](PairKind::Refuse) | PC | cifrado, [`Refusal`] |
//! | [`Wrong`](PairKind::Wrong) | celular | [`Wrong`] |
//!
//! Lo cifrado es `nonce(24) | cifrado+etiqueta` y va al final; todo lo que lo precede va a la vista
//! pero autenticado. El celular repite su [`Ask`] al demostrar quién es para que el PC no tenga que
//! recordar a quien solo preguntó.

use crate::ids::{DeviceId, DeviceKind};
use crate::PC_PORT;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddr};

pub const PAIR_MAGIC: u8 = 0xF6;
/// Versión de la unión, aparte de la del protocolo: a los equipos ya unidos no les afecta.
pub const PAIR_VERSION: u8 = 3;
pub const PAIR_HEADER_LEN: usize = 1 + 1 + 1 + 8;
/// Todo lo que se dicen al unirse cabe en un datagrama sin fragmentar.
pub const MAX_PAIR_LEN: usize = 1200;
/// Cifras que enseña el celular al unirse de cerca, y cuántas veces se pueden escribir mal.
pub const PAIR_DIGITS: usize = 6;
pub const DIGIT_TRIES: u8 = 3;

/// Reúne los mensajes de un mismo intento. Con un código sale de su secreto; de cerca, del azar.
pub type PairSession = [u8; 8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairKind {
    Seek = 1,
    Here = 2,
    Ask = 3,
    Prompt = 4,
    PcProof = 5,
    PhoneProof = 6,
    Confirm = 7,
    Accept = 8,
    Refuse = 9,
    Wrong = 10,
}

impl PairKind {
    pub const ALL: [Self; 10] = [
        Self::Seek,
        Self::Here,
        Self::Ask,
        Self::Prompt,
        Self::PcProof,
        Self::PhoneProof,
        Self::Confirm,
        Self::Accept,
        Self::Refuse,
        Self::Wrong,
    ];
}

/// Un datagrama de la unión con el cuerpo por leer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairPacket<'a> {
    pub kind: PairKind,
    pub session: PairSession,
    pub body: &'a [u8],
}

impl<'a> PairPacket<'a> {
    /// Nada si no es de la unión o es de otra versión: esos se ignoran.
    pub fn read(datagram: &'a [u8]) -> Option<Self> {
        let (&[magic, version, number], rest) = datagram.split_first_chunk()?;
        let (&session, body) = rest.split_first_chunk()?;
        if (magic, version) != (PAIR_MAGIC, PAIR_VERSION) || datagram.len() > MAX_PAIR_LEN {
            return None;
        }
        let kind = PairKind::ALL.into_iter().find(|kind| *kind as u8 == number)?;
        Some(Self { kind, session, body })
    }
}

/// Lo que va delante de todos, a la vista.
pub fn pair_header(kind: PairKind, session: PairSession) -> [u8; PAIR_HEADER_LEN] {
    let mut header = [PAIR_MAGIC, PAIR_VERSION, kind as u8, 0, 0, 0, 0, 0, 0, 0, 0];
    header[3..].copy_from_slice(&session);
    header
}

/// Un datagrama que va entero a la vista.
pub fn pair_datagram(kind: PairKind, session: PairSession, body: &impl Serialize) -> Vec<u8> {
    [&pair_header(kind, session)[..], &crate::encode(body)].concat()
}

/// El celular busca un PC que tenga abierta la pantalla de unir. La sesión va a cero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seek {
    /// Al azar en cada búsqueda: así reconoce las respuestas.
    pub tag: [u8; 8],
}

/// La sesión distingue a cada PC: el mismo puede contestar desde dos de sus direcciones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Here {
    pub tag: [u8; 8],
    pub name: String,
}

/// El celular pide unirse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub spake: [u8; 32],
    /// De cerca: el PC tiene que pedir un número. Si no, trae un código, y uno que ya venció no debe
    /// parecer otra cosa.
    pub near: bool,
    pub kind: DeviceKind,
    /// Nombre visible, por ejemplo "moto g(60)".
    pub name: String,
}

impl Ask {
    /// El que abre un cuerpo, y lo que le sigue.
    pub fn take(body: &[u8]) -> Option<(Self, &[u8])> {
        postcard::take_from_bytes(body).ok()
    }
}

/// Con qué demuestra el PC que es él y que sabe el secreto.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcProof {
    pub public_key: [u8; 32],
    pub name: String,
    #[serde(with = "serde_bytes")]
    pub signature: [u8; 64],
}

/// Con qué demuestra el celular que es él y que sabe el secreto.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneProof {
    pub public_key: [u8; 32],
    #[serde(with = "serde_bytes")]
    pub signature: [u8; 64],
}

/// Falta que el usuario acepte en Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirm {
    /// Principio del SHA-256 del `PhoneProof` al que contesta. El celular lo cifra de nuevo cada vez que lo repite, así
    /// que sabe cuándo salió ese: un aviso guardado y entregado más tarde no pasa por uno de ahora.
    pub proof: [u8; 8],
}

/// Ya están unidos: lo que al celular le conviene saber del PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accept {
    pub addrs: Vec<SocketAddr>,
    /// Para encenderlo por la red.
    pub macs: Vec<[u8; 6]>,
    pub cloud_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// El usuario dijo que no en Windows.
    Declined,
    /// Nadie contestó a tiempo, o el código dejó de valer.
    Expired,
    /// Hubo demasiados intentos y el PC ya no atiende a nadie.
    TooMany,
}

/// Las cifras que escribió el usuario en el PC no eran las del celular.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrong {
    /// Principio del SHA-256 del datagrama `PcProof` que no se entendió: si llega tarde o repetido, no
    /// se toma por un fallo del número siguiente.
    pub proof: [u8; 8],
}

// ---------------------------------------------------------------- El código

/// Principio del código; el resto es base45, que un QR guarda en su modo alfanumérico. El número cambia con lo que
/// lleve dentro: así el de otra versión se distingue de uno dañado o ajeno.
pub const INVITE_PREFIX: &str = "SLIPCAST1:";
/// Direcciones que lleva como mucho.
pub const INVITE_IPS: usize = 2;

/// Marcas del primer byte: cuántas direcciones lleva, si es para el cable y si dice el puerto.
const IPS_MARK: u8 = 0b0011;
const CABLE_MARK: u8 = 0b0100;
const PORT_MARK: u8 = 0b1000;

/// Lo que enseña el PC en el código QR o entrega por adb:
/// `marcas(1) | secreto(16) | huella(12) | hasta dos IPv4(4 cada una) | puerto(2) si no es el de siempre`.
///
/// Con las dos direcciones son 66 letras: 29×29 cuadros con corrección L, 33×33 con M.
#[derive(Clone, PartialEq, Eq)]
pub struct PairInvite {
    /// Hecha para el cable: no exige estar en la misma red, y solo vale si llegó por adb.
    pub cable: bool,
    pub secret: [u8; 16],
    /// Principio del identificador del PC: con él, nadie puede contestar en su lugar.
    pub pc: [u8; 12],
    /// Direcciones del PC, [`INVITE_IPS`] como mucho.
    pub ips: Vec<Ipv4Addr>,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    #[error("el código no es de Slipcast")]
    NotAnInvite,
    #[error("el código está dañado o incompleto")]
    Corrupt,
    #[error("el código es de otra versión de Slipcast: hay que actualizar los dos equipos")]
    Outdated,
}

impl PairInvite {
    pub fn to_text(&self) -> String {
        let ips = &self.ips[..self.ips.len().min(INVITE_IPS)];
        let (cable, port) = (u8::from(self.cable) * CABLE_MARK, u8::from(self.port != PC_PORT) * PORT_MARK);
        let mut bytes = vec![ips.len() as u8 | cable | port];
        bytes.extend(self.secret.iter().chain(&self.pc));
        ips.iter().for_each(|ip| bytes.extend(ip.octets()));
        if port != 0 {
            bytes.extend(self.port.to_be_bytes());
        }
        format!("{INVITE_PREFIX}{}", to_base45(&bytes))
    }

    /// Admite también un enlace `https://…#SLIPCAST1:…`. Dentro de él, `%` y el espacio van como manda
    /// la norma, `%25` y `%20`; el código usa los dos.
    pub fn from_text(text: &str) -> Result<Self, InviteError> {
        let text = text.trim();
        let is_link = text.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("https://"));
        let link = text.split_once('#').filter(|_| is_link);
        let code = match link {
            None => text.to_owned(),
            Some((_, code)) if code.starts_with(INVITE_PREFIX) => {
                unescape(code).ok_or(InviteError::Corrupt)?
            }
            Some((_, code)) => unescape(code).ok_or(InviteError::NotAnInvite)?,
        };
        let Some(code) = code.strip_prefix(INVITE_PREFIX) else {
            let other = is_of_another_version(&code);
            return Err(if other { InviteError::Outdated } else { InviteError::NotAnInvite });
        };
        from_base45(code).and_then(|bytes| Self::from_bytes(&bytes)).ok_or(InviteError::Corrupt)
    }

    /// Cada código tiene una sola forma de escribirse: ni sobra nada ni se dice lo que se da por hecho.
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&[marks], rest) = bytes.split_first_chunk()?;
        let (&secret, rest) = rest.split_first_chunk()?;
        let (&pc, rest) = rest.split_first_chunk()?;
        let (count, own_port) = (usize::from(marks & IPS_MARK), marks & PORT_MARK != 0);
        if marks & !(IPS_MARK | CABLE_MARK | PORT_MARK) != 0 || count > INVITE_IPS {
            return None;
        }
        let (ips, rest) = rest.split_at_checked(count * 4)?;
        let port = match rest {
            [] if !own_port => PC_PORT,
            &[high, low] if own_port => {
                Some(u16::from_be_bytes([high, low])).filter(|p| ![0, PC_PORT].contains(p))?
            }
            _ => return None,
        };
        let ips = ips.as_chunks::<4>().0.iter().map(|ip| Ipv4Addr::from(*ip)).collect();
        Some(Self { cable: marks & CABLE_MARK != 0, secret, pc, ips, port })
    }

    /// Si la hizo ese PC.
    pub fn is_from(&self, pc: DeviceId) -> bool {
        pc.0.starts_with(&self.pc)
    }
}

/// El código detrás de la dirección de una página, que ofrece descargar la app. Así sirve también leído con la cámara
/// del celular, y lo que va detrás de `#` el navegador no se lo cuenta al servidor. Lo entiende [`PairInvite::from_text`].
pub fn invite_link(page: &str, code: &str) -> String {
    format!("{}/#{}", page.trim_end_matches('/'), code.replace('%', "%25").replace(' ', "%20"))
}

/// Si empieza como los nuestros, pero con otro número.
fn is_of_another_version(code: &str) -> bool {
    let word = INVITE_PREFIX.trim_end_matches(|c: char| c == ':' || c.is_ascii_digit());
    let number = code.strip_prefix(word).and_then(|rest| rest.split_once(':')).map(|(number, _)| number);
    number.is_some_and(|number| !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()))
}

/// Deshace los `%XX` de un enlace.
fn unescape(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut clear = parts.next()?.to_owned();
    for part in parts {
        let (hex, rest) = part.split_at_checked(2)?;
        clear.push(u8::from_str_radix(hex, 16).ok().filter(u8::is_ascii)?.into());
        clear.push_str(rest);
    }
    Some(clear)
}

impl std::fmt::Debug for PairInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { cable, secret: _, pc: _, ips, port } = self;
        f.debug_struct("PairInvite")
            .field("cable", cable)
            .field("ips", ips)
            .field("port", port)
            .finish_non_exhaustive()
    }
}

const BASE45: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

/// RFC 9285: cada dos bytes, tres letras; si sobra uno, dos.
fn to_base45(bytes: &[u8]) -> String {
    let mut text = String::new();
    for group in bytes.chunks(2) {
        let mut value = group.iter().fold(0, |value, byte| value << 8 | usize::from(*byte));
        for _ in 0..=group.len() {
            text.push(BASE45[value % 45].into());
            value /= 45;
        }
    }
    text
}

fn from_base45(text: &str) -> Option<Vec<u8>> {
    let digit = |letter: u8| BASE45.iter().position(|known| *known == letter);
    let digits: Vec<usize> = text.bytes().map(digit).collect::<Option<_>>()?;
    let mut bytes = Vec::new();
    for group in digits.chunks(3) {
        let value = group.iter().rev().fold(0, |value, digit| value * 45 + digit);
        match group.len() {
            3 => bytes.extend(u16::try_from(value).ok()?.to_be_bytes()),
            2 => bytes.push(u8::try_from(value).ok()?),
            _ => return None,
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: PairSession = [1, 2, 3, 4, 5, 6, 7, 8];

    /// Bytes distintos en cada llamada, y los mismos en cada ejecución.
    fn dice(state: &mut u64) -> u8 {
        *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (*state >> 56) as u8
    }

    fn invite(state: &mut u64) -> PairInvite {
        PairInvite {
            cable: false,
            secret: std::array::from_fn(|_| dice(state)),
            pc: std::array::from_fn(|_| dice(state)),
            ips: vec![[192, 168, 1, dice(state)].into(), [10, 0, dice(state), 7].into()],
            port: PC_PORT,
        }
    }

    fn raw(bytes: &[u8]) -> String {
        format!("{INVITE_PREFIX}{}", to_base45(bytes))
    }

    /// Los ejemplos de la norma, RFC 9285.
    #[test]
    fn el_base45_es_el_de_la_norma() {
        for (clear, coded) in [
            ("AB", "BB8"),
            ("Hello!!", "%69 VD92EX0"),
            ("base-45", "UJCLQE7W581"),
            ("ietf!", "QED8WEX0"),
            ("", ""),
        ] {
            assert_eq!(to_base45(clear.as_bytes()), coded);
            assert_eq!(from_base45(coded).as_deref(), Some(clear.as_bytes()), "{coded}");
        }
        assert_eq!(from_base45("FGW").as_deref(), Some(&[0xFF, 0xFF][..]));
        assert_eq!(from_base45("U5").as_deref(), Some(&[0xFF][..]));
        // Lo que ningún codificador produce: grupos imposibles, letras ajenas y minúsculas.
        for bad in ["GGW", ":::", "V5", "::", "B", "BB8B", "bb8", "BB8\n", "BBÑ", "BB_"] {
            assert_eq!(from_base45(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn el_codigo_ida_y_vuelta() {
        let mut state = 7;
        for cable in [false, true] {
            for ips in 0..=INVITE_IPS {
                for port in [PC_PORT, 1, 50_123, u16::MAX] {
                    let mut invite = PairInvite { cable, port, ..invite(&mut state) };
                    invite.ips.truncate(ips);
                    let text = invite.to_text();
                    assert_eq!(PairInvite::from_text(&format!("  {text}\r\n")), Ok(invite), "{text}");
                }
            }
        }
    }

    /// Entre sus letras está el espacio: quitarle los de los extremos no puede estropearlo.
    #[test]
    fn el_codigo_nunca_termina_en_espacio() {
        let mut state = 1;
        let mut spaces = 0;
        for _ in 0..5_000 {
            let invite = invite(&mut state);
            let text = invite.to_text();
            spaces += usize::from(text.contains(' '));
            assert!(!text.ends_with(' '));
            assert_eq!(PairInvite::from_text(&text), Ok(invite));
        }
        assert!(spaces > 1_000, "la prueba no prueba nada: {spaces}");
    }

    /// Lo que cabe, medido con la biblioteca que dibuja el código: 77 letras en 29×29 con corrección
    /// L y 90 en 33×33 con M. Con más, o fuera del modo alfanumérico, crece.
    #[test]
    fn el_codigo_cabe_en_pocos_cuadros() {
        let mut invite = invite(&mut 3);
        assert_eq!(invite.to_text().len(), 66);
        (invite.port, invite.cable) = (50_123, true);
        assert_eq!(invite.to_text().len(), 69);
        invite.ips.extend([Ipv4Addr::new(172, 16, 0, 1), Ipv4Addr::new(172, 16, 0, 2)]);
        assert_eq!(invite.to_text().len(), 69, "las direcciones de más se quedan fuera");
        let plain = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || " $%*+-./:".contains(c);
        assert!(invite.to_text().chars().all(plain));
    }

    #[test]
    fn lo_que_sobra_falta_o_no_se_conoce_se_rechaza() {
        // Cuánto ha de seguir a cada marca. Las que no están aquí no existen.
        let known = [(0, 28), (1, 32), (2, 36), (4, 28), (5, 32), (6, 36), (8, 30), (9, 34), (10, 38)];
        let known: Vec<(u8, usize)> = known.into_iter().chain([(12, 30), (13, 34), (14, 38)]).collect();
        for marks in 0..=u8::MAX {
            let len = known.iter().find(|(known, _)| *known == marks).map(|(_, len)| *len);
            for rest in 0..=60 {
                let text = raw(&[&[marks][..], &vec![7; rest]].concat());
                let read = PairInvite::from_text(&text);
                if len == Some(rest) {
                    assert!(read.is_ok(), "marcas {marks:#b} con {rest} bytes");
                } else {
                    assert_eq!(read, Err(InviteError::Corrupt), "marcas {marks:#b} con {rest} bytes");
                }
            }
        }
        assert_eq!(PairInvite::from_text(&raw(&[])), Err(InviteError::Corrupt));
        // Un puerto que no hacía falta decir, o que no existe.
        for port in [PC_PORT, 0] {
            let mut wordy = [&[8][..], &[7; 28]].concat();
            wordy.extend(port.to_be_bytes());
            assert_eq!(PairInvite::from_text(&raw(&wordy)), Err(InviteError::Corrupt), "puerto {port}");
        }
    }

    #[test]
    fn distingue_codigo_ajeno_danado_y_de_otra_version() {
        for strange in [
            "",
            "https://otra.app",
            "https://otra.app/#seccion",
            "SLIPCAST",
            "SLIPCAST:ABC",
            "SLIPCAST7",
            "SLIPCASTX:ABC",
            "slipcast1:ABC",
            "#SLIPCAST1:",
        ] {
            assert_eq!(PairInvite::from_text(strange), Err(InviteError::NotAnInvite), "{strange:?}");
        }
        // Las que vengan llevarán otro número.
        for other in
            ["SLIPCAST7:ABC", "SLIPCAST7:", "SLIPCAST10:abc-_DEF", "https://ejemplo.app/u#SLIPCAST7:ABC"]
        {
            assert_eq!(PairInvite::from_text(other), Err(InviteError::Outdated), "{other}");
        }
        let text = invite(&mut 9).to_text();
        for len in INVITE_PREFIX.len()..text.len() {
            assert_eq!(PairInvite::from_text(&text[..len]), Err(InviteError::Corrupt), "recortado a {len}");
        }
        assert_eq!(PairInvite::from_text(&format!("{text}0")), Err(InviteError::Corrupt));
        assert_eq!(PairInvite::from_text(&text.to_lowercase()), Err(InviteError::NotAnInvite));
    }

    #[test]
    fn el_codigo_tambien_se_lee_de_un_enlace() {
        let mut state = 5;
        for _ in 0..500 {
            let invite = invite(&mut state);
            let text = invite.to_text();
            let escaped = text.replace('%', "%25").replace(' ', "%20");
            let ours = invite_link("https://ejemplo.app", &text);
            assert_eq!(ours, format!("https://ejemplo.app/#{escaped}"));
            assert_eq!(invite_link("https://ejemplo.app/", &text), ours);
            let allowed = |c: char| c.is_ascii_alphanumeric() || "$%*+-./:".contains(c);
            assert!(escaped.chars().all(allowed), "cabe en un enlace: {ours}");
            // Quien arma enlaces puede escapar de más, y el principio no distingue mayúsculas.
            let all: String = text.bytes().map(|byte| format!("%{byte:02X}")).collect();
            for link in [
                ours,
                format!("https://ejemplo.app/u#{escaped}"),
                format!("HTTPS://EJEMPLO.APP/U?x=1#{escaped}"),
                format!("https://ejemplo.app/u#{all}"),
            ] {
                assert_eq!(PairInvite::from_text(&link).as_ref(), Ok(&invite), "{link}");
            }
        }
        let half = PairInvite::from_text("https://ejemplo.app/u#SLIPCAST1:AB%2");
        assert_eq!(half, Err(InviteError::Corrupt), "un escape a medias");
        assert_eq!(PairInvite::from_text("https://ejemplo.app/u#%zz"), Err(InviteError::NotAnInvite));
    }

    #[test]
    fn el_codigo_dice_de_que_pc_es() {
        let pc = DeviceId::from_public_key(&[3; 32]);
        let mut invite = invite(&mut 2);
        assert!(!invite.is_from(pc));
        invite.pc.copy_from_slice(&pc.0[..12]);
        assert!(invite.is_from(pc) && !invite.is_from(DeviceId::from_public_key(&[4; 32])));
    }

    #[test]
    fn el_secreto_no_sale_al_imprimirlo() {
        let invite = PairInvite { secret: [201; 16], pc: [202; 12], ..invite(&mut 2) };
        let text = format!("{invite:?}");
        assert!(text.contains("192.168.1") && !text.contains("201") && !text.contains("202"), "{text}");
    }

    #[test]
    fn cada_mensaje_lleva_su_numero_y_su_sesion() {
        for (kind, number) in PairKind::ALL.into_iter().zip(1..) {
            let datagram = pair_datagram(kind, SESSION, &Seek { tag: [9; 8] });
            assert_eq!(datagram[..3], [0xF6, 3, number]);
            assert_eq!(datagram[..PAIR_HEADER_LEN], pair_header(kind, SESSION));
            let packet = PairPacket::read(&datagram).unwrap();
            assert_eq!((packet.kind, packet.session, packet.body), (kind, SESSION, &[9; 8][..]));
        }
        assert_eq!(pair_datagram(PairKind::Prompt, SESSION, &()).len(), PAIR_HEADER_LEN, "no dice nada más");
    }

    #[test]
    fn lo_que_no_es_de_esta_version_no_se_lee() {
        let good = pair_datagram(PairKind::Seek, SESSION, &Seek { tag: [9; 8] });
        for (at, value) in [(0, 0xF5), (1, 2), (1, 4), (2, 0), (2, 11), (2, 0xFF)] {
            let mut other = good.clone();
            other[at] = value;
            assert_eq!(PairPacket::read(&other), None, "byte {at} con {value}");
        }
        for len in 0..PAIR_HEADER_LEN {
            assert_eq!(PairPacket::read(&good[..len]), None);
        }
        let long = |len: usize| [&good[..], &vec![0; len - good.len()]].concat();
        assert!(PairPacket::read(&long(MAX_PAIR_LEN)).is_some());
        assert_eq!(PairPacket::read(&long(MAX_PAIR_LEN + 1)), None);
    }

    #[test]
    fn la_peticion_se_puede_leer_aunque_le_siga_algo() {
        let ask = Ask { spake: [5; 32], near: true, kind: DeviceKind::Phone, name: "moto g(60)".into() };
        let body = [&crate::encode(&ask)[..], b"y lo cifrado"].concat();
        assert_eq!(Ask::take(&body), Some((ask, &b"y lo cifrado"[..])));
        assert_eq!(Ask::take(&body[..20]), None);
        assert!(crate::decode::<Ask>(&body).is_err(), "sola, no admite que le sobre nada");
    }

    /// Con los nombres más largos que se admiten y todo lo que un PC puede contar.
    #[test]
    fn los_mensajes_mas_largos_caben_en_un_datagrama() {
        let name = "\u{1F642}".repeat(64);
        let ask = Ask { spake: [5; 32], near: false, kind: DeviceKind::Phone, name: name.clone() };
        let proof = PcProof { public_key: [1; 32], name, signature: [2; 64] };
        let v6 = "[fd00:1234:5678:9abc:def0:1234:5678:9abc]:65535".parse().unwrap();
        let accept = Accept { addrs: vec![v6; 8], macs: vec![[9; 6]; 8], cloud_url: Some("u".repeat(512)) };
        let sealed = PAIR_HEADER_LEN + 24 + 16;
        let signed = PhoneProof { public_key: [1; 32], signature: [2; 64] };
        let lengths = [
            sealed + 32 + crate::encode(&proof).len(),
            sealed + crate::encode(&ask).len() + crate::encode(&signed).len(),
            sealed + crate::encode(&accept).len(),
        ];
        assert!(lengths.iter().all(|len| *len <= MAX_PAIR_LEN), "{lengths:?}");
        assert_eq!(crate::decode::<PcProof>(&crate::encode(&proof)).unwrap(), proof);
        assert_eq!(crate::decode::<PhoneProof>(&crate::encode(&signed)).unwrap(), signed);
        assert_eq!(crate::decode::<Accept>(&crate::encode(&accept)).unwrap(), accept);
    }
}
