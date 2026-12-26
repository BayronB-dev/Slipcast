//! Sobre cifrado de la señalización y protección contra repeticiones.

use crate::clock::unix_ms;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use hkdf::Hkdf;
use mirror_proto::signal::*;
use mirror_proto::{DeviceId, PROTOCOL_VERSION};
use sha2::Sha256;
use std::collections::{HashMap, HashSet, VecDeque};

pub(crate) const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("el sistema no entrega números aleatorios");
    bytes
}

/// `N` bytes que dependen de todo `material` y de `info`.
pub(crate) fn hkdf_sha256<const N: usize>(material: &[u8], info: &[u8]) -> [u8; N] {
    let mut key = [0u8; N];
    Hkdf::<Sha256>::new(None, material).expand(info, &mut key).expect("HKDF-SHA256 da hasta 8160 bytes");
    key
}

/// `cabecera | nonce | cifrado+etiqueta`. La cabecera va a la vista pero autenticada.
pub(crate) fn encrypt(key: &[u8; 32], header: &[u8], plain: &[u8]) -> Vec<u8> {
    encrypt_with(random(), key, header, plain)
}

/// Como [`encrypt`], pero repetible. Con la misma clave, el mismo `nonce` no puede servir para dos
/// contenidos distintos.
pub(crate) fn encrypt_with(nonce: [u8; NONCE_LEN], key: &[u8; 32], header: &[u8], plain: &[u8]) -> Vec<u8> {
    let sealed = XChaCha20Poly1305::new(key.into())
        .encrypt((&nonce).into(), Payload { msg: plain, aad: header })
        .expect("solo falla con mensajes de más de 256 GB");
    [header, &nonce, &sealed].concat()
}

/// Contenido de un datagrama hecho con [`encrypt`], o `None` si no es auténtico.
pub(crate) fn decrypt(key: &[u8; 32], header_len: usize, datagram: &[u8]) -> Option<Vec<u8>> {
    let (header, rest) = datagram.split_at_checked(header_len)?;
    let (nonce, sealed) = rest.split_first_chunk::<NONCE_LEN>()?;
    XChaCha20Poly1305::new(key.into()).decrypt(nonce.into(), Payload { msg: sealed, aad: header }).ok()
}

/// Cifra un mensaje para `to` con la clave del par.
pub fn seal(key: &[u8; 32], from: DeviceId, to: DeviceId, signal: &Signal) -> Vec<u8> {
    let header = [&[ENVELOPE_MAGIC, PROTOCOL_VERSION], &from.0[..], &to.0[..]].concat();
    let datagram = encrypt(key, &header, &mirror_proto::encode(signal));
    if datagram.len() > MAX_ENVELOPE_LEN {
        log::warn!("sobre de {} bytes: puede perderse si la red no admite fragmentos", datagram.len());
    }
    datagram
}

struct Header {
    version: u8,
    from: DeviceId,
    to: DeviceId,
}

fn read_header(datagram: &[u8]) -> Option<Header> {
    let (&[magic, version], rest) = datagram.split_first_chunk()?;
    let (&from, rest) = rest.split_first_chunk()?;
    let (&to, rest) = rest.split_first_chunk()?;
    let plausible = magic == ENVELOPE_MAGIC && rest.len() >= NONCE_LEN + TAG_LEN;
    plausible.then_some(Header { version, from: DeviceId(from), to: DeviceId(to) })
}

/// Emisor y receptor de un sobre, sin descifrarlo. Hasta que [`open`] lo
/// acepte son solo lo que dice quien lo envió: sirven para elegir la clave.
pub fn addresses(datagram: &[u8]) -> Option<(DeviceId, DeviceId)> {
    read_header(datagram).map(|h| (h.from, h.to))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("no es un sobre de Slipcast")]
    NotAnEnvelope,
    #[error("alterado o cifrado con otra clave")]
    Forged,
    /// El sobre es auténtico: el otro equipo tiene otra versión de Slipcast, o la tenía al enviarlo.
    #[error("el otro equipo usa la versión {version} del protocolo")]
    Version { version: u8, ts_ms: Option<u64> },
    #[error("contenido mal formado")]
    Malformed,
}

/// Descifra un sobre. Quien llama debe comprobar antes, con [`addresses`], que
/// va dirigido a este equipo: la clave es la misma en ambos sentidos y alguien
/// podría devolvernos un sobre nuestro.
pub fn open(key: &[u8; 32], datagram: &[u8]) -> Result<Signal, OpenError> {
    let header = read_header(datagram).ok_or(OpenError::NotAnEnvelope)?;
    let plain = decrypt(key, ENVELOPE_AAD_LEN, datagram).ok_or(OpenError::Forged)?;
    if header.version != PROTOCOL_VERSION {
        let ts_ms = Signal::time_of_any_version(&plain);
        return Err(OpenError::Version { version: header.version, ts_ms });
    }
    mirror_proto::decode(&plain).map_err(|_| OpenError::Malformed)
}

/// Mensajes que se recuerdan de cada emisor.
const WINDOW: usize = 8192;

/// Lo que puede atrasar el reloj de un celular sin que lo que le pide a un PC parezca anterior a su
/// arranque. Reiniciar un PC tarda más: la orden que lo apagó sigue sin valer al volver.
const BEHIND_MS: u64 = 30_000;

/// Lo que puede tardar una despedida por la vía más lenta, con otras cosas del mismo equipo ya oídas por otra.
const LATE_BYE_MS: u64 = 15_000;

/// Rechaza mensajes auténticos pero repetidos. Consultar solo después de [`open`].
///
/// Un reloj mal puesto no impide conectar: la hora solo se exige a lo que haría daño si
/// alguien lo guardara y lo repitiera más tarde, sobre todo las órdenes. Por eso tampoco
/// vale lo anterior a la creación del guardián: apagar o reiniciar el equipo borra su
/// memoria, y la misma orden serviría otra vez en cada arranque.
pub struct ReplayGuard {
    senders: HashMap<DeviceId, Seen>,
    /// De lo anterior no hay memoria: pudo atenderlo otra ejecución del programa.
    since_ms: u64,
}

impl Default for ReplayGuard {
    fn default() -> Self {
        Self::new(unix_ms())
    }
}

#[derive(Default)]
struct Seen {
    ids: HashSet<u64>,
    /// `(msg_id, ts_ms)` por orden de llegada.
    order: VecDeque<(u64, u64)>,
    /// La hora más reciente entre los mensajes que ya salieron de la ventana.
    forgotten_ms: u64,
    /// La más reciente de todas.
    latest_ms: u64,
    /// Ya se avisó de que las horas de los dos equipos no coinciden.
    warned: bool,
}

impl ReplayGuard {
    pub fn new(now_ms: u64) -> Self {
        Self { senders: HashMap::new(), since_ms: now_ms }
    }

    /// Si algo es de ahora y no de una grabación, aunque no se pueda leer su número.
    pub fn is_recent(&self, ts_ms: u64, now_ms: u64) -> bool {
        ts_ms.abs_diff(now_ms) <= MAX_CLOCK_SKEW_MS && ts_ms >= self.since_ms.min(now_ms)
    }

    pub fn accept(&mut self, from: DeviceId, signal: &Signal, now_ms: u64) -> bool {
        // Si este equipo atrasa su reloj, vale la hora corregida.
        self.since_ms = self.since_ms.min(now_ms);
        let seen = self.senders.entry(from).or_default();
        if !seen.ids.insert(signal.msg_id) {
            return false;
        }
        // Las horas futuras no cuentan: si el celular iba adelantado y se
        // corrige, sus órdenes quedarían bloqueadas hasta ese día.
        let future_ms = now_ms.saturating_add(MAX_CLOCK_SKEW_MS);
        let before_ms = seen.latest_ms;
        if signal.ts_ms <= future_ms {
            seen.latest_ms = seen.latest_ms.max(signal.ts_ms);
        }
        seen.order.push_back((signal.msg_id, signal.ts_ms));
        if seen.order.len() > WINDOW {
            if let Some((msg_id, ts_ms)) = seen.order.pop_front() {
                seen.ids.remove(&msg_id);
                if ts_ms <= future_ms {
                    seen.forgotten_ms = seen.forgotten_ms.max(ts_ms);
                }
            }
        }
        match signal.body {
            // Va a toda la red, y repetida otro día cortaría la conexión. El reloj del otro puede estar mal, pero
            // avanza: la que es de antes que lo último que dijo no es de ahora.
            SignalBody::Farewell { .. } => signal.ts_ms.saturating_add(LATE_BYE_MS) >= before_ms,
            SignalBody::Power { .. }
            | SignalBody::CancelPower
            | SignalBody::Wake { .. }
            | SignalBody::Unpair
            | SignalBody::Introduce { .. }
            | SignalBody::Here { .. }
            // Repetida otro día, enseñaría en el PC algo que la persona ya leyó y quitó.
            | SignalBody::Alert(_)
            | SignalBody::AlertGone { .. } => {
                let in_time = signal.ts_ms.abs_diff(now_ms) <= MAX_CLOCK_SKEW_MS;
                if !in_time && !std::mem::replace(&mut seen.warned, true) {
                    let minutes = signal.ts_ms.abs_diff(now_ms) / 60_000;
                    log::warn!("orden rechazada: la hora de los dos equipos difiere en {minutes} minutos");
                }
                let behind_ms = match signal.body {
                    SignalBody::Power { .. }
                    | SignalBody::CancelPower
                    | SignalBody::Unpair
                    | SignalBody::Alert(_)
                    | SignalBody::AlertGone { .. } => BEHIND_MS,
                    // Lo de los ayudantes, no: ellos vuelven en segundos.
                    _ => 0,
                };
                let since_ms = self.since_ms.saturating_sub(behind_ms);
                in_time && signal.ts_ms > seen.forgotten_ms && signal.ts_ms >= since_ms
            }
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use mirror_proto::DeviceKind;

    const KEY: [u8; 32] = [7; 32];
    const A: DeviceId = DeviceId([0xA; 16]);
    const B: DeviceId = DeviceId([0xB; 16]);
    const NOW: u64 = 1_798_000_000_000;
    const DAY: u64 = 24 * 60 * 60 * 1000;

    fn signal(msg_id: u64, ts_ms: u64, body: SignalBody) -> Signal {
        Signal { ts_ms, msg_id, body }
    }

    fn power() -> SignalBody {
        SignalBody::Power { action: PowerAction::Shutdown, force: false }
    }

    fn hello() -> SignalBody {
        SignalBody::Hello(SessionOffer {
            session: 9,
            want: SessionWant { view_pc: true, view_phone: false },
            ice: IceParams {
                ufrag: "usuario".into(),
                pwd: "clave".into(),
                fingerprint: [3; 32],
                sctp_init: vec![1, 2, 3],
                candidates: vec![IceCandidate {
                    addr: "192.168.1.33:47820".parse().unwrap(),
                    kind: CandidateKind::Host,
                }],
            },
            view: None,
            app_version: "0.1.0".into(),
            asked: true,
        })
    }

    #[test]
    fn sobre_ida_y_vuelta() {
        let signal = signal(1, NOW, hello());
        let datagram = seal(&KEY, A, B, &signal);
        assert_eq!(datagram.len(), ENVELOPE_HEADER_LEN + mirror_proto::encode(&signal).len() + TAG_LEN);
        assert_eq!(datagram[..2], [ENVELOPE_MAGIC, PROTOCOL_VERSION]);
        assert_eq!(addresses(&datagram), Some((A, B)));
        assert_eq!(open(&KEY, &datagram), Ok(signal.clone()));
        assert_ne!(seal(&KEY, A, B, &signal), datagram, "cada sobre lleva su propio nonce");
    }

    #[test]
    fn sobre_alterado_se_rechaza() {
        let datagram = seal(&KEY, A, B, &signal(1, NOW, hello()));
        for index in 0..datagram.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut altered = datagram.clone();
                altered[index] ^= flip;
                assert!(open(&KEY, &altered).is_err(), "byte {index}");
            }
        }
        for len in 0..datagram.len() {
            assert!(open(&KEY, &datagram[..len]).is_err(), "recortado a {len}");
        }
        assert!(open(&KEY, &[&datagram[..], &[0]].concat()).is_err(), "con un byte de más");
    }

    #[test]
    fn sobre_con_otra_clave_se_rechaza() {
        let datagram = seal(&KEY, A, B, &signal(1, NOW, SignalBody::Probe));
        assert_eq!(open(&[8; 32], &datagram), Err(OpenError::Forged));
    }

    #[test]
    fn sobre_basura_no_entra_en_panico() {
        for len in 0..=200 {
            let junk = random::<200>();
            assert_eq!(open(&KEY, &junk[..len]).ok(), None);
            let _ = addresses(&junk[..len]);
            // Con principio válido, para llegar hasta el descifrado.
            let mut plausible = junk;
            plausible[..2].copy_from_slice(&[ENVELOPE_MAGIC, PROTOCOL_VERSION]);
            assert!(open(&KEY, &plausible[..len]).is_err());
            assert_eq!(addresses(&plausible[..len]).is_some(), len >= ENVELOPE_HEADER_LEN + TAG_LEN);
        }
        // Bien cifrado pero sin sentido: lo enviaría un equipo emparejado con un fallo.
        let datagram = seal(&KEY, A, B, &signal(1, NOW, SignalBody::Probe));
        let nonsense = encrypt(&KEY, &datagram[..ENVELOPE_AAD_LEN], &[0xFF; 40]);
        assert_eq!(open(&KEY, &nonsense), Err(OpenError::Malformed));
    }

    #[test]
    fn otra_version_solo_se_anuncia_si_es_autentica() {
        let mut header = seal(&KEY, A, B, &signal(1, NOW, SignalBody::Probe))[..ENVELOPE_AAD_LEN].to_vec();
        header[1] = PROTOCOL_VERSION + 1;
        let datagram = encrypt(&KEY, &header, &mirror_proto::encode(&(NOW, "formato futuro")));
        assert_eq!(addresses(&datagram), Some((A, B)));
        let future = OpenError::Version { version: PROTOCOL_VERSION + 1, ts_ms: Some(NOW) };
        assert_eq!(open(&KEY, &datagram), Err(future));
        assert_eq!(open(&[8; 32], &datagram), Err(OpenError::Forged));
    }

    #[test]
    fn repeticion_se_rechaza() {
        let mut guard = ReplayGuard::new(NOW - DAY);
        for (id, body) in [SignalBody::Probe, hello(), power()].into_iter().enumerate() {
            let signal = signal(id as u64, NOW, body);
            assert!(guard.accept(A, &signal, NOW));
            assert!(!guard.accept(A, &signal, NOW));
            assert!(!guard.accept(A, &signal, NOW + 60_000));
            assert!(guard.accept(B, &signal, NOW), "cada emisor lleva su cuenta");
        }
    }

    #[test]
    fn la_ventana_recuerda_miles_de_mensajes() {
        let mut guard = ReplayGuard::default();
        let first = signal(u64::MAX, NOW, hello());
        assert!(guard.accept(A, &first, NOW));
        for id in 0..4095 {
            assert!(guard.accept(A, &signal(id, NOW + id, SignalBody::Probe), NOW + id));
        }
        assert!(!guard.accept(A, &first, NOW + 4096));
        assert!(!guard.accept(A, &signal(0, NOW, SignalBody::Probe), NOW + 4096));
    }

    #[test]
    fn la_memoria_no_crece_sin_limite() {
        let mut guard = ReplayGuard::default();
        for id in 0..50_000 {
            guard.accept(A, &signal(id, NOW + id, SignalBody::Probe), NOW + id);
        }
        assert_eq!(guard.senders[&A].order.len(), WINDOW);
        assert_eq!(guard.senders[&A].ids.len(), WINDOW);
    }

    #[test]
    fn reloj_desfasado_permite_conectar() {
        let mut guard = ReplayGuard::default();
        for (id, ts) in [NOW - 3 * DAY, NOW + 3 * DAY, 0, u64::MAX].into_iter().enumerate() {
            assert!(guard.accept(A, &signal(id as u64, ts, hello()), NOW), "hora {ts}");
        }
    }

    /// Una presentación vieja devolvería el permiso a un celular ya olvidado, y un «soy un celular»
    /// viejo dejaría la casa sin ayudante.
    fn sensitive() -> [SignalBody; 8] {
        [
            power(),
            SignalBody::CancelPower,
            SignalBody::Wake { target: B, macs: vec![[1, 2, 3, 4, 5, 6]] },
            SignalBody::Unpair,
            SignalBody::Introduce { friends: Vec::new() },
            SignalBody::Here { kind: DeviceKind::Phone, name: "moto".into(), addrs: Vec::new() },
            alert(),
            SignalBody::AlertGone { key: 1 },
        ]
    }

    fn alert() -> SignalBody {
        let (package, app) = ("com.ejemplo".into(), "Ejemplo".into());
        SignalBody::Alert(Alert { key: 1, package, app, title: "Ana".into(), text: "Hola".into() })
    }

    #[test]
    fn reloj_desfasado_impide_apagar() {
        let mut guard = ReplayGuard::new(NOW - DAY);
        let mut id = 0;
        let mut accepts = |ts: u64, body: SignalBody| {
            id += 1;
            guard.accept(A, &signal(id, ts, body), NOW)
        };
        for body in sensitive() {
            for skew in [3 * DAY, MAX_CLOCK_SKEW_MS + 1] {
                assert!(!accepts(NOW - skew, body.clone()), "{skew} ms de retraso");
                assert!(!accepts(NOW + skew, body.clone()), "{skew} ms de adelanto");
            }
            for skew in [0, 9 * 60_000, MAX_CLOCK_SKEW_MS] {
                assert!(accepts(NOW - skew, body.clone()), "{skew} ms de retraso");
                assert!(accepts(NOW + skew, body.clone()), "{skew} ms de adelanto");
            }
        }
    }

    #[test]
    fn una_orden_olvidada_no_se_puede_repetir() {
        let mut guard = ReplayGuard::new(NOW - DAY);
        let order = signal(u64::MAX, NOW, power());
        assert!(guard.accept(A, &order, NOW));
        for id in 0..20_000 {
            guard.accept(A, &signal(id, NOW + 1 + id, SignalBody::Probe), NOW + 1 + id);
        }
        assert!(!guard.accept(A, &order, NOW + 30_000), "ya no está en la ventana, pero su hora la delata");
        assert!(guard.accept(A, &signal(u64::MAX - 1, NOW + 30_000, power()), NOW + 30_000));
    }

    /// Apagar o reiniciar el PC borra la memoria del guardián: sin esto, quien hubiera
    /// capturado la orden podría repetirla en cada arranque.
    #[test]
    fn una_orden_anterior_al_arranque_no_se_puede_repetir() {
        let mut after = ReplayGuard::new(NOW + 40_000);
        for (id, body) in sensitive().into_iter().enumerate() {
            let old = signal(100 + id as u64, NOW, body);
            assert!(ReplayGuard::new(NOW - DAY).accept(A, &old, NOW + 20));
            assert!(!after.accept(A, &old, NOW + 45_000), "{old:?}");
        }
        assert!(after.accept(A, &signal(8, NOW + 1_000, hello()), NOW + 45_000), "conectar, siempre");
        assert!(after.accept(A, &signal(9, NOW + 44_000, power()), NOW + 45_000));

        // Sin indicar la hora, cuenta la de ahora.
        let (before, later) = (unix_ms() - BEHIND_MS - 1_000, unix_ms() + 60_000);
        let mut guard = ReplayGuard::default();
        assert!(!guard.accept(A, &signal(1, before, power()), later));
        assert!(guard.accept(A, &signal(2, later, power()), later));
    }

    /// El celular va unos segundos atrasado, como tantos, y se le pide algo al PC recién encendido.
    #[test]
    fn un_celular_atrasado_manda_desde_el_primer_momento() {
        let gone = SignalBody::AlertGone { key: 1 };
        for body in [power(), SignalBody::CancelPower, SignalBody::Unpair, alert(), gone] {
            let mut guard = ReplayGuard::new(NOW);
            assert!(guard.accept(A, &signal(1, NOW - 23_000, body.clone()), NOW + 100), "{body:?}");
            assert!(!guard.accept(A, &signal(2, NOW - BEHIND_MS - 1, body), NOW + 100));
        }
    }

    /// El PC arrancó con la hora adelantada y luego la corrigió.
    #[test]
    fn atrasar_el_reloj_propio_no_bloquea_las_ordenes() {
        let mut guard = ReplayGuard::new(NOW + DAY);
        assert!(guard.accept(A, &signal(1, NOW, SignalBody::Probe), NOW + 5));
        assert!(guard.accept(A, &signal(2, NOW + 1_000, power()), NOW + 1_005));
    }

    /// Quien no estaba en casa no la oyó, así que su número no la delata.
    #[test]
    fn una_despedida_de_antes_de_lo_ultimo_que_dijo_no_vale() {
        let bye = |id, ts| signal(id, ts, SignalBody::Farewell { reason: FarewellReason::Shutdown });
        // Su reloj puede ir bien, o días atrasado.
        for skew in [0, 3 * DAY] {
            let (mut guard, sent) = (ReplayGuard::new(NOW), NOW - skew);
            assert!(guard.accept(A, &bye(1, sent), NOW), "sin haber oído nada más, se le cree");
            assert!(guard.accept(A, &signal(2, sent + 60_000, SignalBody::Probe), NOW + 60_000));
            assert!(!guard.accept(A, &bye(3, sent), NOW + 60_010));
            assert!(guard.accept(A, &bye(4, sent + 60_000 - LATE_BYE_MS), NOW + 60_020), "por una vía lenta");
            assert!(guard.accept(A, &bye(5, sent + 70_000), NOW + 70_000));
            assert!(guard.accept(B, &bye(3, sent), NOW + 70_000), "cada uno con su reloj");
        }
    }

    #[test]
    fn corregir_la_hora_del_celular_no_bloquea_nada() {
        let mut guard = ReplayGuard::new(NOW - DAY);
        for id in 0..20_000 {
            assert!(guard.accept(A, &signal(id, NOW + 3 * DAY + id, SignalBody::Probe), NOW + id));
        }
        assert!(guard.accept(A, &signal(u64::MAX, NOW + 30_000, hello()), NOW + 30_000));
        assert!(guard.accept(A, &signal(u64::MAX - 1, NOW + 30_000, power()), NOW + 30_000));
        let bye = SignalBody::Farewell { reason: FarewellReason::Suspend };
        assert!(guard.accept(A, &signal(u64::MAX - 2, NOW + 30_000, bye), NOW + 30_000));
    }
}
