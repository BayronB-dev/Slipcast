//! El acuerdo por el que un celular y un PC se unen, visto desde los dos lados. Ninguno hace E/S:
//! reciben y devuelven datagramas. A quién se atiende y cuánto se insiste lo decide `endpoint`.
//!
//! Los dos parten del mismo secreto: el del código, el del cable o las seis cifras que enseña el
//! celular. SPAKE2 saca de él una clave que nadie más puede calcular, aunque el secreto sea corto:
//! quien se ponga en medio solo puede probar suerte una vez por respuesta, y no se lleva nada con lo
//! que seguir adivinando por su cuenta. Después cada parte firma con su identidad todo lo dicho, así
//! que saber el secreto no permite hacerse pasar por el PC ni por otro celular.
#![forbid(unsafe_code)]

use crate::api::{PairingError, PeerRecord};
use crate::crypto::{decrypt, encrypt, encrypt_with, hkdf_sha256, random, NONCE_LEN};
use crate::identity::{is_signed_by, Identity};
use hkdf::Hkdf;
use mirror_proto::pairing::*;
use mirror_proto::{decode, encode, DeviceId, DeviceKind};
use rand_core::{CryptoRng, RngCore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Password, Spake2};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const MAX_NAME_CHARS: usize = 64;
/// Lo que va a la vista en `PcProof`: la cabecera y el mensaje de SPAKE2.
const PC_PROOF_HEADER_LEN: usize = PAIR_HEADER_LEN + 32;

// ---------------------------------------------------------------- El secreto

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Way {
    Code,
    Near,
    Cable,
}

/// Lo que los dos lados comparten antes de hablar, y de dónde salió: el de una vía no vale en otra.
#[derive(Clone)]
pub(crate) struct Secret {
    way: Way,
    bytes: Zeroizing<Vec<u8>>,
}

impl Secret {
    /// El de un código, para la cámara o para el cable.
    pub fn of_code(cable: bool, secret: &[u8; 16]) -> Self {
        let way = if cable { Way::Cable } else { Way::Code };
        Self { way, bytes: Zeroizing::new(secret.to_vec()) }
    }

    pub fn of_digits(digits: &Digits) -> Self {
        Self { way: Way::Near, bytes: Zeroizing::new(digits.as_str().into()) }
    }

    /// La sesión de quien usa un código. Sale de su secreto, así que el PC la reconoce sin más.
    pub fn session(&self) -> PairSession {
        hkdf_sha256(&self.bytes, b"mirror union 3|sesion")
    }
}

/// Las cifras que enseña el celular y que el usuario escribe en el PC.
pub(crate) struct Digits(Zeroizing<String>);

impl Digits {
    pub fn random() -> Self {
        let number = u64::from_le_bytes(random()) % 10u64.pow(PAIR_DIGITS as u32);
        Self(Zeroizing::new(format!("{number:0PAIR_DIGITS$}")))
    }

    /// Nada si no son exactamente seis cifras.
    pub fn parse(text: &str) -> Option<Self> {
        let right = text.len() == PAIR_DIGITS && text.bytes().all(|c| c.is_ascii_digit());
        right.then(|| Self(Zeroizing::new(text.into())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// ---------------------------------------------------------------- Las claves

/// El azar que hay en una semilla, repartido siempre igual. Guardando la semilla, que se borra al
/// soltarla, se puede rehacer un lado de SPAKE2: el estado que da la biblioteca ni se copia ni se borra.
struct Seeded<'a> {
    seed: &'a [u8; 32],
    taken: u64,
}

impl RngCore for Seeded<'_> {
    fn next_u32(&mut self) -> u32 {
        rand_core::impls::next_u32_via_fill(self)
    }

    fn next_u64(&mut self) -> u64 {
        rand_core::impls::next_u64_via_fill(self)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        let info = [b"mirror union 3|azar|", &self.taken.to_be_bytes()[..]].concat();
        Hkdf::<Sha256>::new(None, self.seed).expand(&info, dest).expect("SPAKE2 pide 64 bytes");
        self.taken += 1;
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

/// La semilla sale del generador del sistema.
impl CryptoRng for Seeded<'_> {}

/// La letra que SPAKE2 pone delante de los mensajes de cada lado. No viaja: el tipo del datagrama ya
/// dice de quién es.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Phone = b'A' as isize,
    Pc = b'B' as isize,
}

fn spake(side: Side, secret: &Secret, seed: &[u8; 32]) -> (Spake2<Ed25519Group>, [u8; 32]) {
    let password = Password::new(&*secret.bytes);
    let [phone, pc] = [&b"mirror|celular"[..], b"mirror|pc"].map(spake2::Identity::new);
    let rng = Seeded { seed, taken: 0 };
    let (state, message) = match side {
        Side::Phone => Spake2::start_a_with_rng(&password, &phone, &pc, rng),
        Side::Pc => Spake2::start_b_with_rng(&password, &phone, &pc, rng),
    };
    (state, message[1..].try_into().expect("una letra y 32 bytes"))
}

/// El mensaje de ese lado y la clave a la que llega con el del otro, si ese es válido.
fn agree(
    side: Side,
    secret: &Secret,
    seed: &[u8; 32],
    theirs: &[u8; 32],
) -> Option<([u8; 32], Zeroizing<Vec<u8>>)> {
    let (state, message) = spake(side, secret, seed);
    let other = if side == Side::Pc { Side::Phone } else { Side::Pc };
    let shared = state.finish(&[&[other as u8][..], theirs].concat()).ok()?;
    Some((message, Zeroizing::new(shared)))
}

/// Todo lo dicho, en orden y sin ambigüedad. Entra en las claves y en las firmas: si algo cambia por el
/// camino, cada lado acaba con otras.
#[derive(Clone)]
struct Said(Vec<u8>);

impl Said {
    fn new(way: Way, session: PairSession, ask: &Ask, pc_spake: &[u8; 32]) -> Self {
        Self(encode(&(PAIR_VERSION, way, session, ask, pc_spake)))
    }

    fn add(&mut self, more: &impl Serialize) {
        self.0.extend(encode(more));
    }

    /// Con para qué se va a usar delante: lo que vale para una cosa no vale para otra.
    fn meant_for(&self, purpose: &str) -> Vec<u8> {
        [b"mirror union 3|", purpose.as_bytes(), b"|", &self.0].concat()
    }
}

const PC_SIGNS: &str = "firma del pc";
const PHONE_SIGNS: &str = "firma del celular";

struct Keys {
    /// De aquí salen todas.
    material: Zeroizing<Vec<u8>>,
    to_phone: Zeroizing<[u8; 32]>,
    to_pc: Zeroizing<[u8; 32]>,
}

impl Keys {
    fn new(shared: &[u8], secret: &Secret, said: &Said) -> Self {
        // El de un código es largo: añadirlo protege aunque algún día fallara el acuerdo. Seis cifras
        // no añadirían nada.
        let long: &[u8] = if secret.way == Way::Near { &[] } else { &secret.bytes };
        let material = Zeroizing::new([shared, long].concat());
        let key = |purpose| Zeroizing::new(hkdf_sha256(&material, &said.meant_for(purpose)));
        Self { to_phone: key("clave hacia el celular"), to_pc: key("clave hacia el pc"), material }
    }

    /// La que se queda: la de los dos equipos, cuando ya se ha dicho todo.
    fn pair(&self, said: &Said) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(hkdf_sha256(&self.material, &said.meant_for("clave del par")))
    }
}

/// Quién resultó ser el otro equipo, y la clave con la que se hablarán desde ahora.
#[derive(Clone)]
pub(crate) struct Partner {
    pub public_key: [u8; 32],
    pub kind: DeviceKind,
    pub name: String,
    pair_key: Zeroizing<[u8; 32]>,
}

impl Partner {
    pub fn id(&self) -> DeviceId {
        DeviceId::from_public_key(&self.public_key)
    }

    /// Si es el mismo equipo y se presenta igual.
    pub fn is(&self, other: &Self) -> bool {
        (self.public_key, self.kind, &self.name) == (other.public_key, other.kind, &other.name)
    }

    /// Lo que se guarda de él, a falta de saber dónde está.
    pub fn record(&self, now_ms: u64) -> PeerRecord {
        PeerRecord {
            id: self.id(),
            kind: self.kind,
            name: self.name.clone(),
            public_key: self.public_key,
            pair_key: *self.pair_key,
            paired_at_ms: now_ms,
            known_addrs: Vec::new(),
            macs: Vec::new(),
            cloud_url: None,
            cloud_pass: None,
            via: None,
        }
    }
}

// ---------------------------------------------------------------- El PC

/// El lado del PC: su respuesta a un celular que pidió unirse.
pub(crate) struct Agreement {
    session: PairSession,
    ask: Ask,
    own_key: [u8; 32],
    keys: Keys,
    /// Hasta lo que dice el PC al demostrar quién es, incluido.
    said: Said,
    proof: Vec<u8>,
}

impl Agreement {
    /// `name`: con el que se presenta el PC. Con la misma semilla, la misma petición recibe siempre la
    /// misma respuesta, y así no hay que recordarla. Nada si la petición no es válida.
    pub fn new(
        identity: &Identity,
        name: &str,
        secret: &Secret,
        seed: &[u8; 32],
        session: PairSession,
        ask: &Ask,
    ) -> Option<Self> {
        if ask.kind == DeviceKind::Pc || ask.near != (secret.way == Way::Near) {
            return None;
        }
        // Otra petición u otro número, otra semilla. Con la misma para dos números, comparando las
        // respuestas se sabría en qué difieren, y de ahí al bueno hay poco.
        let info = Zeroizing::new([&secret.bytes[..], &encode(&(secret.way, session, ask))].concat());
        let seed: Zeroizing<[u8; 32]> = Zeroizing::new(hkdf_sha256(seed, &info));
        let (spake, shared) = agree(Side::Pc, secret, &seed, &ask.spake)?;
        let mut said = Said::new(secret.way, session, ask, &spake);
        let keys = Keys::new(&shared, secret, &said);
        let own_key = identity.public_key();
        said.add(&(name, own_key));
        let content = PcProof {
            public_key: own_key,
            name: name.to_owned(),
            signature: identity.sign(&said.meant_for(PC_SIGNS)),
        };
        let header = [&pair_header(PairKind::PcProof, session)[..], &spake].concat();
        let nonce: [u8; NONCE_LEN] = hkdf_sha256(&seed[..], b"mirror union 3|nonce");
        let proof = encrypt_with(nonce, &keys.to_phone, &header, &encode(&content));
        Some(Self { session, ask: ask.clone(), own_key, keys, said, proof })
    }

    /// Con lo que el PC demuestra quién es: siempre el mismo datagrama.
    pub fn proof(&self) -> &[u8] {
        &self.proof
    }

    /// Quién es el celular, si `datagram` lo demuestra.
    pub fn check(&self, datagram: &[u8]) -> Option<Partner> {
        let packet = PairPacket::read(datagram)?;
        let (ask, sealed) = Ask::take(packet.body)?;
        if (packet.kind, packet.session, &ask) != (PairKind::PhoneProof, self.session, &self.ask) {
            return None;
        }
        let plain = decrypt(&self.keys.to_pc, datagram.len() - sealed.len(), datagram)?;
        let PhoneProof { public_key, signature } = decode(&plain).ok()?;
        let mut said = self.said.clone();
        said.add(&public_key);
        let real =
            public_key != self.own_key && is_signed_by(&public_key, &said.meant_for(PHONE_SIGNS), &signature);
        real.then(|| Partner {
            public_key,
            kind: ask.kind,
            name: clean_name(&ask.name, "Celular"),
            pair_key: self.keys.pair(&said),
        })
    }

    /// Falta que el usuario acepte en Windows. `proof`: [`digest_of`] de lo que se contesta.
    pub fn confirm(&self, proof: [u8; 8]) -> Vec<u8> {
        self.tell(PairKind::Confirm, &Confirm { proof })
    }

    pub fn accept(&self, told: &Accept) -> Vec<u8> {
        self.tell(PairKind::Accept, told)
    }

    pub fn refuse(&self, why: Refusal) -> Vec<u8> {
        self.tell(PairKind::Refuse, &why)
    }

    fn tell(&self, kind: PairKind, content: &impl Serialize) -> Vec<u8> {
        encrypt(&self.keys.to_phone, &pair_header(kind, self.session), &encode(content))
    }
}

/// Con qué se nombra lo que uno dijo al demostrar quién es, para contestarle a eso y no a otra cosa.
pub(crate) fn digest_of(proof: &[u8]) -> [u8; 8] {
    let digest = Sha256::digest(proof);
    std::array::from_fn(|i| digest[i])
}

// ---------------------------------------------------------------- El celular

/// El lado del celular: un intento de unirse a un PC.
pub(crate) struct Joiner {
    identity: Identity,
    secret: Secret,
    seed: Zeroizing<[u8; 32]>,
    session: PairSession,
    ask: Ask,
    /// El PC que hizo el código, cuando se parte de uno.
    expected: Option<[u8; 12]>,
    /// Veces que aún se puede escribir mal el número, y respuestas que ya se contaron.
    left: u8,
    wrong: Vec<[u8; 8]>,
    message: Vec<u8>,
    agreed: Option<Agreed>,
}

/// El PC ya demostró quién es.
struct Agreed {
    keys: Keys,
    pc: Partner,
    /// Con qué lo demuestra este celular, sin cifrar.
    proof: Vec<u8>,
}

pub(crate) enum JoinerStep {
    /// Ajeno a este intento, o no auténtico.
    Ignore,
    /// El PC lo oyó y pide esperar.
    Heard,
    /// Las cifras no coincidieron: hay que contestarle esto, y quedan `left` intentos.
    Wrong {
        reply: Vec<u8>,
        left: u8,
    },
    /// Lo mismo, pero de una respuesta que ya se contó: el aviso anterior se perdió.
    StillWrong {
        reply: Vec<u8>,
    },
    /// El PC demostró quién es: lo que hay que repetir ahora es el nuevo [`Joiner::message`].
    Proven,
    /// Falta que el usuario acepte en Windows. Contesta al mensaje de ese resumen.
    Confirm {
        proof: [u8; 8],
    },
    Accepted {
        pc: Partner,
        told: Accept,
    },
    Refused(PairingError),
}

impl Joiner {
    pub fn with_invite(identity: &Identity, kind: DeviceKind, name: &str, invite: &PairInvite) -> Self {
        let secret = Secret::of_code(invite.cable, &invite.secret);
        let session = secret.session();
        Self::new(identity, kind, name, secret, session, Some(invite.pc))
    }

    /// `digits`: las que se le enseñan al usuario.
    pub fn with_digits(identity: &Identity, kind: DeviceKind, name: &str, digits: &Digits) -> Self {
        Self::new(identity, kind, name, Secret::of_digits(digits), random(), None)
    }

    fn new(
        identity: &Identity,
        kind: DeviceKind,
        name: &str,
        secret: Secret,
        session: PairSession,
        expected: Option<[u8; 12]>,
    ) -> Self {
        let seed = Zeroizing::new(random());
        let (_, spake) = spake(Side::Phone, &secret, &seed);
        let ask = Ask { spake, near: secret.way == Way::Near, kind, name: clean_name(name, "Celular") };
        Self {
            identity: identity.clone(),
            message: pair_datagram(PairKind::Ask, session, &ask),
            secret,
            seed,
            session,
            ask,
            expected,
            left: DIGIT_TRIES,
            wrong: Vec::new(),
            agreed: None,
        }
    }

    pub fn session(&self) -> PairSession {
        self.session
    }

    /// Lo que hay que repetir hasta que el PC diga otra cosa.
    pub fn message(&self) -> &[u8] {
        &self.message
    }

    /// Cifra otra vez con qué demuestra este celular quién es, si está en ese paso. Hay que hacerlo antes de cada
    /// repetición: ver [`Confirm`].
    pub fn renew(&mut self) {
        if let Some(agreed) = &self.agreed {
            self.message = agreed.prove(self.session, &self.ask);
        }
    }

    pub fn handle(&mut self, datagram: &[u8]) -> JoinerStep {
        let packet = PairPacket::read(datagram).filter(|packet| packet.session == self.session);
        let Some(PairPacket { kind, body, .. }) = packet else { return JoinerStep::Ignore };
        match (kind, &self.agreed) {
            (PairKind::Prompt, _) if body.is_empty() => JoinerStep::Heard,
            (PairKind::PcProof, None) if self.left > 0 && body.len() > 32 + NONCE_LEN => {
                self.pc_answered(datagram, body)
            }
            (PairKind::Confirm | PairKind::Accept | PairKind::Refuse, Some(agreed)) => {
                agreed.told(kind, datagram).unwrap_or(JoinerStep::Ignore)
            }
            _ => JoinerStep::Ignore,
        }
    }

    fn pc_answered(&mut self, datagram: &[u8], body: &[u8]) -> JoinerStep {
        if let Some(agreed) = self.read_proof(datagram, body) {
            self.agreed = Some(agreed);
            self.renew();
            return JoinerStep::Proven;
        }
        if self.secret.way != Way::Near {
            // Nadie teclea el secreto de un código, así que no hay error posible: es un impostor. Que se
            // adelante no debe impedir que valga la respuesta del PC.
            return JoinerStep::Ignore;
        }
        let proof = digest_of(datagram);
        let reply = pair_datagram(PairKind::Wrong, self.session, &Wrong { proof });
        if self.wrong.contains(&proof) {
            return JoinerStep::StillWrong { reply };
        }
        self.wrong.push(proof);
        self.left -= 1;
        JoinerStep::Wrong { reply, left: self.left }
    }

    /// Si el PC demuestra quién es, lo acordado y con qué demuestra este celular quién es él.
    fn read_proof(&self, datagram: &[u8], body: &[u8]) -> Option<Agreed> {
        let (pc_spake, _) = body.split_first_chunk()?;
        let (_, shared) = agree(Side::Phone, &self.secret, &self.seed, pc_spake)?;
        let mut said = Said::new(self.secret.way, self.session, &self.ask, pc_spake);
        let keys = Keys::new(&shared, &self.secret, &said);
        let plain = decrypt(&keys.to_phone, PC_PROOF_HEADER_LEN, datagram)?;
        let PcProof { public_key, name, signature } = decode(&plain).ok()?;
        said.add(&(&name, public_key));
        let id = DeviceId::from_public_key(&public_key);
        let expected = self.expected.is_none_or(|pc| pc[..].ct_eq(&id.0[..pc.len()]).into());
        let own_key = self.identity.public_key();
        if !expected
            || public_key == own_key
            || !is_signed_by(&public_key, &said.meant_for(PC_SIGNS), &signature)
        {
            return None;
        }
        said.add(&own_key);
        let content =
            PhoneProof { public_key: own_key, signature: self.identity.sign(&said.meant_for(PHONE_SIGNS)) };
        let pc = Partner {
            public_key,
            kind: DeviceKind::Pc,
            name: clean_name(&name, "PC"),
            pair_key: keys.pair(&said),
        };
        Some(Agreed { keys, pc, proof: encode(&content) })
    }
}

impl Agreed {
    fn prove(&self, session: PairSession, ask: &Ask) -> Vec<u8> {
        encrypt(&self.keys.to_pc, &pair_datagram(PairKind::PhoneProof, session, ask), &self.proof)
    }

    /// Lo que el PC cuenta cuando los dos ya saben quién es el otro.
    fn told(&self, kind: PairKind, datagram: &[u8]) -> Option<JoinerStep> {
        let plain = decrypt(&self.keys.to_phone, PAIR_HEADER_LEN, datagram)?;
        Some(match kind {
            PairKind::Confirm => JoinerStep::Confirm { proof: decode::<Confirm>(&plain).ok()?.proof },
            PairKind::Accept => JoinerStep::Accepted { pc: self.pc.clone(), told: decode(&plain).ok()? },
            _ => JoinerStep::Refused(match decode(&plain).ok()? {
                Refusal::Declined => PairingError::Declined,
                Refusal::Expired => PairingError::Expired,
                Refusal::TooMany => PairingError::TooManyAttempts,
            }),
        })
    }
}

/// El nombre se muestra tal cual en el otro equipo, también en la pregunta que hace Windows.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    // No se ven, pero dan la vuelta al texto que los rodea, lo parten en líneas o dejan un hueco: con
    // ellos, un nombre podría reescribir la frase que lo cita o no verse.
    let hidden = |c| {
        matches!(u32::from(c), 0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
            | 0x200B | 0x200E | 0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164 | 0xFEFF
            | 0xFFA0 | 0xFFF9..=0xFFFB | 0xE0000..=0xE0FFF)
    };
    // Tampoco se ven solos, pero unen emojis y letras: se dejan, y no cuentan como nombre.
    let joins = |c| matches!(u32::from(c), 0x200C | 0x200D | 0xFE00..=0xFE0F);
    let clean: String = name.chars().filter(|c| !c.is_control() && !hidden(*c)).collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(MAX_NAME_CHARS).collect();
    let short = short.trim_end();
    if short.chars().all(|c| c == ' ' || joins(c)) {
        fallback.to_owned()
    } else {
        short.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::IdentitySeed;
    use std::collections::HashSet;

    const DIGITS: &str = "048291";
    const WAYS: [Way; 3] = [Way::Code, Way::Near, Way::Cable];
    const PC_NAME: &str = "PC de la sala";

    fn someone() -> Identity {
        Identity::from_seed(&Identity::generate_seed())
    }

    fn digits(typed: &str) -> Secret {
        Secret::of_digits(&Digits::parse(typed).unwrap())
    }

    /// Un PC y un celular con el mismo secreto.
    struct Scene {
        pc: Identity,
        phone: Identity,
        invite: PairInvite,
        way: Way,
        seed: [u8; 32],
    }

    impl Scene {
        fn new(way: Way) -> Self {
            let pc = someone();
            let id = pc.id();
            let invite = PairInvite {
                cable: way == Way::Cable,
                secret: random(),
                pc: std::array::from_fn(|i| id.0[i]),
                ips: vec![[192, 168, 1, 10].into()],
                port: mirror_proto::PC_PORT,
            };
            // Lo que lee el celular es siempre el texto.
            let invite = PairInvite::from_text(&invite.to_text()).unwrap();
            Self { pc, phone: someone(), invite, way, seed: random() }
        }

        fn secret(&self) -> Secret {
            match self.way {
                Way::Near => digits(DIGITS),
                way => Secret::of_code(way == Way::Cable, &self.invite.secret),
            }
        }

        fn joiner(&self) -> Joiner {
            self.joiner_of(&self.phone, "moto g(60)")
        }

        fn joiner_of(&self, phone: &Identity, name: &str) -> Joiner {
            match self.way {
                Way::Near => {
                    Joiner::with_digits(phone, DeviceKind::Phone, name, &Digits::parse(DIGITS).unwrap())
                }
                _ => Joiner::with_invite(phone, DeviceKind::Phone, name, &self.invite),
            }
        }

        /// Lo que contesta el PC a ese datagrama, si pide unirse.
        fn answer(&self, datagram: &[u8]) -> Option<Agreement> {
            self.answer_as(&self.pc, &self.secret(), datagram)
        }

        fn answer_as(&self, pc: &Identity, secret: &Secret, datagram: &[u8]) -> Option<Agreement> {
            let packet = PairPacket::read(datagram).filter(|packet| packet.kind == PairKind::Ask)?;
            let ask = decode(packet.body).ok()?;
            Agreement::new(pc, PC_NAME, secret, &self.seed, packet.session, &ask)
        }

        /// Los dos demuestran quiénes son. Al final, lo que el PC sabe del celular.
        fn proven(&self) -> (Joiner, Agreement, Partner) {
            let mut joiner = self.joiner();
            let agreement = self.answer(joiner.message()).expect("el PC no contesta");
            assert!(matches!(joiner.handle(agreement.proof()), JoinerStep::Proven));
            let phone = agreement.check(joiner.message()).expect("el PC no lo reconoce");
            (joiner, agreement, phone)
        }
    }

    fn told() -> Accept {
        Accept {
            addrs: vec!["192.168.1.10:47820".parse().unwrap()],
            macs: vec![[1, 2, 3, 4, 5, 6]],
            cloud_url: Some("https://ejemplo.workers.dev".into()),
        }
    }

    /// Cada forma de estropear un datagrama: cambiar un byte, quitarle el final o añadirle algo.
    fn spoiled(datagram: &[u8]) -> Vec<Vec<u8>> {
        let mut all = vec![[datagram, &[0]].concat()];
        all.extend((0..datagram.len()).map(|len| datagram[..len].to_vec()));
        for (at, flip) in (0..datagram.len()).flat_map(|at| [(at, 0x01), (at, 0x80)]) {
            let mut altered = datagram.to_vec();
            altered[at] ^= flip;
            all.push(altered);
        }
        all
    }

    #[test]
    fn por_cualquier_via_los_dos_acaban_con_la_misma_clave() {
        for way in WAYS {
            let scene = Scene::new(way);
            let (mut joiner, agreement, phone) = scene.proven();
            assert_eq!((phone.id(), phone.public_key), (scene.phone.id(), scene.phone.public_key()));
            assert_eq!((phone.kind, phone.name.as_str()), (DeviceKind::Phone, "moto g(60)"));

            // Cada repetición es otro datagrama y dice lo mismo; el PC cuenta a cuál contesta.
            let before = joiner.message().to_vec();
            joiner.renew();
            assert_ne!(joiner.message(), before);
            assert_eq!(agreement.check(joiner.message()).unwrap().id(), scene.phone.id());
            let sent = digest_of(joiner.message());
            let step = joiner.handle(&agreement.confirm(sent));
            assert!(matches!(step, JoinerStep::Confirm { proof } if proof == sent));
            let JoinerStep::Accepted { pc, told: received } = joiner.handle(&agreement.accept(&told()))
            else {
                panic!("no se unieron por {way:?}");
            };
            assert_eq!((pc.id(), pc.public_key), (scene.pc.id(), scene.pc.public_key()));
            assert_eq!((pc.kind, pc.name.as_str(), received), (DeviceKind::Pc, PC_NAME, told()));

            let (at_pc, at_phone) = (phone.record(5), pc.record(6));
            assert_eq!(at_pc.pair_key, at_phone.pair_key);
            assert_ne!(at_pc.pair_key, [0; 32]);
            assert_eq!((at_pc.paired_at_ms, at_phone.paired_at_ms, at_pc.via), (5, 6, None));
            assert_ne!(scene.proven().2.record(5).pair_key, at_pc.pair_key, "otra vez es otra clave");
        }
    }

    #[test]
    fn el_no_del_pc_llega_con_su_motivo() {
        for (why, error) in [
            (Refusal::Declined, PairingError::Declined),
            (Refusal::Expired, PairingError::Expired),
            (Refusal::TooMany, PairingError::TooManyAttempts),
        ] {
            let (mut joiner, agreement, _) = Scene::new(Way::Code).proven();
            let step = joiner.handle(&agreement.refuse(why));
            assert!(matches!(step, JoinerStep::Refused(found) if found == error), "{why:?}");
        }
    }

    #[test]
    fn los_datagramas_siguen_el_formato_acordado() {
        let scene = Scene::new(Way::Code);
        let ask = scene.joiner().message().to_vec();
        let (joiner, agreement, _) = scene.proven();
        let session = scene.secret().session();
        for (datagram, number) in [
            (&ask[..], 3),
            (agreement.proof(), 5),
            (joiner.message(), 6),
            (&agreement.confirm([7; 8]), 7),
            (&agreement.accept(&told()), 8),
            (&agreement.refuse(Refusal::Declined), 9),
        ] {
            assert_eq!(datagram[..3], [0xF6, 3, number]);
            assert_eq!(datagram[3..11], session);
            assert!(datagram.len() < 400, "{number}: {} bytes", datagram.len());
        }
        // Lo que identifica a cada uno no va a la vista.
        for (datagram, key) in [(agreement.proof(), &scene.pc), (joiner.message(), &scene.phone)] {
            assert!(datagram.windows(32).all(|part| part != key.public_key()));
        }
    }

    /// Así el PC no guarda nada de quien solo preguntó.
    #[test]
    fn la_misma_peticion_tiene_siempre_la_misma_respuesta() {
        for way in WAYS {
            let mut scene = Scene::new(way);
            let mut joiner = scene.joiner();
            let first = scene.answer(joiner.message()).unwrap();
            let again = scene.answer(joiner.message()).unwrap();
            assert_eq!(first.proof(), again.proof());
            joiner.handle(first.proof());
            assert!(again.check(joiner.message()).is_some(), "vale la que se rehace");
            let spake = |answer: &Agreement| answer.proof()[PAIR_HEADER_LEN..PC_PROOF_HEADER_LEN].to_vec();
            let next = scene.answer(scene.joiner().message()).unwrap();
            assert_ne!(spake(&next), spake(&first), "a otra petición, otra");
            let ask = pair_datagram(PairKind::Ask, first.session, &first.ask);
            scene.seed = random();
            let other = scene.answer(&ask).unwrap();
            assert_ne!(spake(&other), spake(&first));
            assert!(other.check(joiner.message()).is_none(), "con otra semilla es otro acuerdo");
        }
        // Los números de una misma petición no comparten nada: su diferencia no debe poder calcularse.
        let scene = Scene::new(Way::Near);
        let ask = scene.joiner().message().to_vec();
        let [one, two] = ["111111", "111112"]
            .map(|typed| scene.answer_as(&scene.pc, &digits(typed), &ask).unwrap().proof()[11..43].to_vec());
        assert_ne!(one, two);
        let blinded = |typed: &str| spake(Side::Pc, &digits(typed), &scene.seed).1.to_vec();
        assert!(one != blinded("111111") && two != blinded("111112"), "ni usan la semilla tal cual");
    }

    #[test]
    fn tres_numeros_equivocados_y_se_acaba() {
        let scene = Scene::new(Way::Near);
        let mut joiner = scene.joiner();
        let ask = joiner.message().to_vec();
        for (typed, expected) in [("048290", 2), ("148291", 1), ("000000", 0)] {
            let answer = scene.answer_as(&scene.pc, &digits(typed), &ask).unwrap();
            let JoinerStep::Wrong { reply, left } = joiner.handle(answer.proof()) else { panic!("{typed}") };
            assert_eq!(left, expected);
            let packet = PairPacket::read(&reply).unwrap();
            assert_eq!((packet.kind, packet.session), (PairKind::Wrong, joiner.session));
            assert_eq!(decode::<Wrong>(packet.body).unwrap().proof, digest_of(answer.proof()));
            // La misma respuesta otra vez no es otro intento.
            if left > 0 {
                let step = joiner.handle(answer.proof());
                assert!(matches!(step, JoinerStep::StillWrong { reply: again } if again == reply));
            }
        }
        let good = scene.answer(&ask).unwrap();
        assert!(matches!(joiner.handle(good.proof()), JoinerStep::Ignore), "ya no hay más intentos");
    }

    #[test]
    fn tras_equivocarse_dos_veces_vale_el_numero_bueno() {
        let scene = Scene::new(Way::Near);
        let mut joiner = scene.joiner();
        for typed in ["111111", "222222"] {
            let wrong = scene.answer_as(&scene.pc, &digits(typed), joiner.message());
            assert!(matches!(joiner.handle(wrong.unwrap().proof()), JoinerStep::Wrong { .. }));
        }
        let good = scene.answer(joiner.message()).unwrap();
        assert!(matches!(joiner.handle(good.proof()), JoinerStep::Proven));
        assert!(good.check(joiner.message()).is_some());
    }

    #[test]
    fn solo_valen_seis_cifras() {
        for bad in ["", "12345", "1234567", "12345a", " 12345", "12 345", "１２３４５６", "-12345"] {
            assert!(Digits::parse(bad).is_none(), "{bad:?}");
        }
        let mut seen = HashSet::new();
        for _ in 0..200 {
            let digits = Digits::random().as_str().to_owned();
            assert!(Digits::parse(&digits).is_some(), "{digits}");
            seen.insert(digits);
        }
        assert!(seen.len() > 190, "no son al azar");
    }

    /// Un intruso que cambia algo en cualquier mensaje no consigue nada, ni estropea lo que venga detrás.
    #[test]
    fn nada_cambiado_por_el_camino_se_da_por_bueno() {
        let scene = Scene::new(Way::Code);
        let mut joiner = scene.joiner();
        let ask = joiner.message().to_vec();
        for altered in spoiled(&ask) {
            if let Some(answer) = scene.answer(&altered) {
                assert!(matches!(joiner.handle(answer.proof()), JoinerStep::Ignore), "{altered:?}");
            }
        }
        let agreement = scene.answer(&ask).unwrap();
        for altered in spoiled(agreement.proof()) {
            assert!(matches!(joiner.handle(&altered), JoinerStep::Ignore));
        }
        assert!(matches!(joiner.handle(agreement.proof()), JoinerStep::Proven));
        for altered in spoiled(joiner.message()) {
            assert!(agreement.check(&altered).is_none());
        }
        assert!(agreement.check(joiner.message()).is_some());
        let confirm = agreement.confirm([7; 8]);
        for good in [confirm, agreement.refuse(Refusal::Declined), agreement.accept(&told())] {
            for altered in spoiled(&good) {
                assert!(matches!(joiner.handle(&altered), JoinerStep::Ignore));
            }
            assert!(!matches!(joiner.handle(&good), JoinerStep::Ignore));
        }
    }

    /// Lo que dice un lado no se le puede devolver, ni hacer pasar por otro tipo de mensaje.
    #[test]
    fn cada_mensaje_vale_solo_para_lo_suyo() {
        let (mut joiner, agreement, _) = Scene::new(Way::Code).proven();
        let (ask, proof) =
            (pair_datagram(PairKind::Ask, joiner.session, &joiner.ask), joiner.message().to_vec());
        for own in [&ask, &proof] {
            assert!(matches!(joiner.handle(own), JoinerStep::Ignore));
        }
        let confirm = agreement.confirm([7; 8]);
        let messages = [confirm, agreement.accept(&told()), agreement.refuse(Refusal::Declined)];
        for message in messages.iter().chain([&agreement.proof().to_vec(), &ask, &proof]) {
            for kind in PairKind::ALL.into_iter().filter(|kind| *kind as u8 != message[2]) {
                let mut disguised = message.clone();
                disguised[2] = kind as u8;
                assert!(
                    matches!(joiner.handle(&disguised), JoinerStep::Ignore),
                    "{} como {kind:?}",
                    message[2]
                );
                assert!(agreement.check(&disguised).is_none());
            }
        }
        // Ni sirve en otro intento con el mismo secreto.
        let (mut other, others_agreement, _) = Scene::new(Way::Code).proven();
        for message in &mut messages.clone() {
            message[3..11].copy_from_slice(&other.session);
            assert!(matches!(other.handle(message), JoinerStep::Ignore));
        }
        assert!(others_agreement.check(&proof).is_none());
    }

    /// Alguien fotografió el código y contesta antes que el PC.
    #[test]
    fn saber_el_codigo_no_permite_hacerse_pasar_por_el_pc() {
        for way in [Way::Code, Way::Cable] {
            let scene = Scene::new(way);
            let mut joiner = scene.joiner();
            let intruder = someone();
            let own = scene.answer_as(&intruder, &scene.secret(), joiner.message()).unwrap();
            assert!(matches!(joiner.handle(own.proof()), JoinerStep::Ignore), "su clave no es la del código");

            // Con la clave del PC, pero sin poder firmar por él: firma con la suya, o copia la firma que
            // el PC hizo para el propio intruso, que también sabe unirse.
            let real = scene.answer(scene.joiner_of(&intruder, "intruso").message()).unwrap();
            let copied = decrypt(&real.keys.to_phone, PC_PROOF_HEADER_LEN, real.proof()).unwrap();
            let PcProof { signature: copied, public_key, .. } = decode(&copied).unwrap();
            assert_eq!(public_key, scene.pc.public_key());
            let mut said = own.said.clone();
            said.0.truncate(said.0.len() - 32);
            said.add(&public_key);
            for signature in [intruder.sign(&said.meant_for(PC_SIGNS)), copied, [0; 64]] {
                let content = PcProof { public_key, name: PC_NAME.into(), signature };
                let header = &own.proof()[..PC_PROOF_HEADER_LEN];
                let forged = encrypt(&own.keys.to_phone, header, &encode(&content));
                assert!(matches!(joiner.handle(&forged), JoinerStep::Ignore));
            }
            // Con la firma de verdad sí pasaría: lo anterior falla solo por la firma.
            let content = PcProof {
                public_key,
                name: PC_NAME.into(),
                signature: scene.pc.sign(&said.meant_for(PC_SIGNS)),
            };
            let signed = encrypt(&own.keys.to_phone, &own.proof()[..PC_PROOF_HEADER_LEN], &encode(&content));
            assert!(matches!(scene_joiner_like(&scene, &joiner).handle(&signed), JoinerStep::Proven));

            let good = scene.answer(joiner.message()).unwrap();
            assert!(matches!(joiner.handle(good.proof()), JoinerStep::Proven), "el PC aún puede contestar");
        }
    }

    /// Otro celular en el mismo punto exacto que `joiner`.
    fn scene_joiner_like(scene: &Scene, joiner: &Joiner) -> Joiner {
        Joiner { seed: joiner.seed.clone(), ask: joiner.ask.clone(), ..scene.joiner() }
    }

    /// Alguien con el código quiere ocupar el sitio de un celular ya unido, al que no se le pregunta.
    #[test]
    fn saber_el_codigo_no_permite_hacerse_pasar_por_otro_celular() {
        for way in WAYS {
            let scene = Scene::new(way);
            let victim = &scene.phone;
            let intruder = someone();
            let mut joiner = scene.joiner_of(&intruder, "moto g(60)");
            let agreement = scene.answer(joiner.message()).unwrap();
            joiner.handle(agreement.proof());
            assert_eq!(agreement.check(joiner.message()).unwrap().id(), intruder.id(), "como él mismo, sí");

            // La víctima se unió antes a un PC del intruso, y él guarda la firma que le dio.
            let trap = Scene { pc: someone(), phone: victim.clone(), ..Scene::new(Way::Near) };
            let (victims, trapped, _) = trap.proven();
            let sealed = victims.message().len() - (NONCE_LEN + 32 + 1 + 64 + 16);
            let copied = decrypt(&trapped.keys.to_pc, sealed, victims.message()).unwrap();
            let PhoneProof { signature: copied, public_key } = decode(&copied).unwrap();
            assert_eq!(public_key, victim.public_key());
            let mut said = agreement.said.clone();
            said.add(&public_key);
            let keys = &joiner.agreed.as_ref().unwrap().keys;
            let header = pair_datagram(PairKind::PhoneProof, joiner.session, &joiner.ask);
            let prove =
                |signature| encrypt(&keys.to_pc, &header, &encode(&PhoneProof { public_key, signature }));
            for signature in [intruder.sign(&said.meant_for(PHONE_SIGNS)), copied, [0; 64]] {
                assert!(agreement.check(&prove(signature)).is_none());
            }
            assert!(agreement.check(&prove(victim.sign(&said.meant_for(PHONE_SIGNS)))).is_some());
        }
    }

    /// El PC no puede acabar unido consigo mismo, ni un celular con su propia sombra.
    #[test]
    fn nadie_se_une_consigo_mismo() {
        let scene = Scene::new(Way::Near);
        let mut mirror = scene.joiner_of(&scene.pc, "yo");
        let agreement = scene.answer(mirror.message()).unwrap();
        assert!(!matches!(mirror.handle(agreement.proof()), JoinerStep::Proven));
        let mut honest = scene.joiner();
        let agreement = scene.answer(honest.message()).unwrap();
        honest.handle(agreement.proof());
        let mut said = agreement.said.clone();
        said.add(&scene.pc.public_key());
        let content = PhoneProof {
            public_key: scene.pc.public_key(),
            signature: scene.pc.sign(&said.meant_for(PHONE_SIGNS)),
        };
        let header = pair_datagram(PairKind::PhoneProof, honest.session, &honest.ask);
        let forged = encrypt(&agreement.keys.to_pc, &header, &encode(&content));
        assert!(agreement.check(&forged).is_none());
    }

    #[test]
    fn el_secreto_de_una_via_no_vale_en_otra() {
        let scene = Scene::new(Way::Code);
        let as_cable = Secret::of_code(true, &scene.invite.secret);
        let mut joiner = scene.joiner();
        let answer = scene.answer_as(&scene.pc, &as_cable, joiner.message()).unwrap();
        assert!(matches!(joiner.handle(answer.proof()), JoinerStep::Ignore));
    }

    #[test]
    fn la_clave_depende_de_todo_lo_dicho() {
        let ask = Ask { spake: [1; 32], near: false, kind: DeviceKind::Phone, name: "a".into() };
        let key =
            |way, session, ask: &Ask, spake: [u8; 32], pc: (&str, [u8; 32]), phone: [u8; 32], shared: u8| {
                let secret = Secret { way, bytes: Zeroizing::new(vec![9; 16]) };
                let mut said = Said::new(way, session, ask, &spake);
                let keys = Keys::new(&[shared; 32], &secret, &said);
                said.add(&pc);
                said.add(&phone);
                *keys.pair(&said)
            };
        let base = |ask: &Ask| key(Way::Code, [2; 8], ask, [3; 32], ("b", [4; 32]), [5; 32], 6);
        let keys = [
            base(&ask),
            base(&Ask { spake: [0; 32], ..ask.clone() }),
            base(&Ask { kind: DeviceKind::Watcher, ..ask.clone() }),
            base(&Ask { name: "ab".into(), ..ask.clone() }),
            base(&Ask { near: true, ..ask.clone() }),
            key(Way::Cable, [2; 8], &ask, [3; 32], ("b", [4; 32]), [5; 32], 6),
            key(Way::Near, [2; 8], &ask, [3; 32], ("b", [4; 32]), [5; 32], 6),
            key(Way::Code, [0; 8], &ask, [3; 32], ("b", [4; 32]), [5; 32], 6),
            key(Way::Code, [2; 8], &ask, [0; 32], ("b", [4; 32]), [5; 32], 6),
            key(Way::Code, [2; 8], &ask, [3; 32], ("", [4; 32]), [5; 32], 6),
            key(Way::Code, [2; 8], &ask, [3; 32], ("b", [0; 32]), [5; 32], 6),
            key(Way::Code, [2; 8], &ask, [3; 32], ("b", [4; 32]), [0; 32], 6),
            key(Way::Code, [2; 8], &ask, [3; 32], ("b", [4; 32]), [5; 32], 0),
        ];
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
        assert_eq!(keys[0], base(&ask));
        let (secret, said) = (digits(DIGITS), Said::new(Way::Near, [1; 8], &ask, &[2; 32]));
        let keys = Keys::new(&[3; 32], &secret, &said);
        // Ni la firma de uno sirve como si fuera la del otro.
        assert_ne!(said.meant_for(PC_SIGNS), said.meant_for(PHONE_SIGNS));
        assert!(
            keys.to_pc != keys.to_phone
                && keys.pair(&said) != keys.to_pc
                && keys.pair(&said) != keys.to_phone
        );
    }

    /// Con lo mismo sale siempre lo mismo: quién firma qué, en qué orden y con qué se hace cada clave. Si algo
    /// de esto cambia, una versión de Slipcast deja de poder unirse con otra, y hay que subir `PAIR_VERSION`. Los
    /// valores los dio también un programa aparte, escrito a partir del diseño.
    #[test]
    fn el_acuerdo_es_el_del_diseno() {
        let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let [pc, phone] = [[1; 32], [2; 32]].map(|seed| Identity::from_seed(&IdentitySeed(seed)));
        for (way, proof, pair_key) in [
            (
                Way::Code,
                "d5150c2804b88635",
                "bf75df9ee4805e83e00755152af9f19fe7e568d1ff66c56e1f9307a2c87f28fd",
            ),
            (
                Way::Near,
                "b7a72adb857ec5d3",
                "2e13699615057f0d98250c49d31da5399a771e5e5efeab2bb9bae0ef14cad2f8",
            ),
            (
                Way::Cable,
                "d61115be9f8df9e8",
                "081307423eae083e85dab6db08f4f5b7a7b3277ef13563e481fec8bd05e4462d",
            ),
        ] {
            let secret = match way {
                Way::Near => digits(DIGITS),
                way => Secret::of_code(way == Way::Cable, &[3; 16]),
            };
            let session = if way == Way::Near { [6; 8] } else { secret.session() };
            let mut joiner = Joiner::new(&phone, DeviceKind::Phone, "moto g(60)", secret, session, None);
            joiner.seed = Zeroizing::new([4; 32]);
            joiner.ask.spake = spake(Side::Phone, &joiner.secret, &joiner.seed).1;
            let answer =
                Agreement::new(&pc, PC_NAME, &joiner.secret, &[5; 32], session, &joiner.ask).unwrap();
            assert!(matches!(joiner.handle(answer.proof()), JoinerStep::Proven));
            let key = answer.check(joiner.message()).unwrap().record(0).pair_key;
            assert_eq!((&*hex(&digest_of(answer.proof())), &*hex(&key)), (proof, pair_key), "{way:?}");
        }
    }

    /// Pidió unirse como una cosa y al demostrar quién es dice otra, que no es lo que los dos acordaron.
    #[test]
    fn al_demostrar_quien_es_no_se_puede_decir_otra_cosa() {
        for way in WAYS {
            let (joiner, agreement, _) = Scene::new(way).proven();
            let keys = &joiner.agreed.as_ref().unwrap().keys;
            let sealed = joiner.message().len() - (NONCE_LEN + 32 + 1 + 64 + 16);
            let plain = decrypt(&keys.to_pc, sealed, joiner.message()).unwrap();
            let proves = |session, ask: &Ask| {
                let header = pair_datagram(PairKind::PhoneProof, session, ask);
                agreement.check(&encrypt(&keys.to_pc, &header, &plain)).is_some()
            };
            let ask = &joiner.ask;
            assert!(proves(joiner.session, ask) && !proves([9; 8], ask));
            for other in [
                Ask { name: "otro".into(), ..ask.clone() },
                Ask { kind: DeviceKind::Watcher, ..ask.clone() },
                Ask { near: !ask.near, ..ask.clone() },
                Ask { spake: [9; 32], ..ask.clone() },
            ] {
                assert!(!proves(joiner.session, &other), "{way:?}: {other:?}");
            }
        }
    }

    #[test]
    fn un_pc_o_un_mensaje_imposible_no_se_atienden() {
        let scene = Scene::new(Way::Code);
        let good = scene.joiner().ask;
        let answer = |ask: &Ask| scene.answer(&pair_datagram(PairKind::Ask, [1; 8], ask));
        assert!(answer(&good).is_some());
        assert!(answer(&Ask { kind: DeviceKind::Pc, ..good.clone() }).is_none(), "un PC no se une a otro");
        assert!(answer(&Ask { near: true, ..good.clone() }).is_none(), "dice venir por otra vía");
        // Coordenadas que no son de ningún punto de la curva.
        let off_curve = (0u8..=255).filter(|first| {
            let mut spake = [0; 32];
            (spake[0], spake[1]) = (*first, 7);
            answer(&Ask { spake, ..good.clone() }).is_none()
        });
        assert!((60..200).contains(&off_curve.count()));
    }

    #[test]
    fn la_basura_no_entra_en_panico() {
        for way in WAYS {
            let scene = Scene::new(way);
            let (mut waiting, (mut proven, agreement, _)) = (scene.joiner(), scene.proven());
            for len in 0..=300 {
                let mut junk = random::<300>();
                for kind in [None].into_iter().chain(PairKind::ALL.map(Some)) {
                    if let Some(kind) = kind {
                        junk[..11].copy_from_slice(&pair_header(kind, waiting.session));
                    }
                    let _ = (scene.answer(&junk[..len]), waiting.handle(&junk[..len]));
                    junk[3..11].copy_from_slice(&proven.session);
                    let _ = proven.handle(&junk[..len]);
                    assert!(agreement.check(&junk[..len]).is_none());
                }
            }
        }
    }

    #[test]
    fn los_nombres_ajenos_llegan_limpios() {
        let seen_by_pc = |name: &str| {
            let scene = Scene::new(Way::Near);
            // Quien no usa Slipcast no se molesta en limpiarlo.
            let mut joiner = scene.joiner();
            joiner.ask.name = name.into();
            joiner.message = pair_datagram(PairKind::Ask, joiner.session, &joiner.ask);
            let agreement = scene.answer(joiner.message()).unwrap();
            joiner.handle(agreement.proof());
            agreement.check(joiner.message()).unwrap().name
        };
        assert_eq!(seen_by_pc("  Celular de Ñusta 🙂\n"), "Celular de Ñusta 🙂");
        assert_eq!(seen_by_pc("a\u{7}b\0c"), "abc");
        assert_eq!(seen_by_pc("moto\u{2028}Acepta\u{202E}atpeca\u{2069}"), "motoAceptaatpeca");
        assert_eq!(seen_by_pc(&"ñ".repeat(200)), "ñ".repeat(64));
        assert!(!seen_by_pc("\n").is_empty(), "sin nombre no se podría reconocer en la lista");
    }

    /// Un nombre que no se ve deja un hueco en la lista y en la pregunta de Windows.
    #[test]
    fn un_nombre_que_no_se_ve_no_es_un_nombre() {
        let clean = |name: &str| clean_name(name, "Celular");
        for blank in [
            "\u{200B}",
            "\u{3164}",
            "\u{FEFF}\u{2060}",
            "\u{A0}\u{3000}",
            "\u{200D}\u{FE0F}",
            "\u{2800}\u{AD}",
        ] {
            assert_eq!(clean(blank), "Celular", "{blank:?}");
        }
        assert_eq!(clean("mo\u{200B}to\u{AD} g\u{E0041}"), "moto g");
        assert_eq!(clean("moto\u{A0}\u{2003}   g"), "moto g", "un hueco largo empujaría lo que sigue");
        assert_eq!(
            clean(&format!("{} b", "a".repeat(63))),
            "a".repeat(63),
            "ni acaba en espacio al recortarlo"
        );
        // Estos no se ven, pero sin ellos se estropean emojis y otras escrituras.
        for good in ["👨\u{200D}👩\u{200D}👧", "❤\u{FE0F}", "می\u{200C}خواهم", "Celular de Ñusta"]
        {
            assert_eq!(clean(good), good);
        }
        // Se limpia al enviarlo y al recibirlo: la segunda vez no debe cambiar nada.
        for name in ["  a \u{200B} b  ", "moto\u{202E}\u{3000}g", "❤\u{FE0F} \u{FEFF}"] {
            assert_eq!(clean(&clean(name)), clean(name), "{name:?}");
        }
    }
}
