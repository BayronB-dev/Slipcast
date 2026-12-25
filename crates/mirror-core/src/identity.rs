//! Identidad del dispositivo: una clave Ed25519 y el identificador que sale de ella.

use crate::api::IdentitySeed;
use crate::crypto::{hkdf_sha256, random};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use mirror_proto::cloud::{gone_text, pass_text, CloudAuth};
use mirror_proto::{DeviceId, DeviceKind};

#[derive(Clone)]
pub struct Identity {
    key: SigningKey,
    id: DeviceId,
}

impl Identity {
    pub fn from_seed(seed: &IdentitySeed) -> Self {
        let key = SigningKey::from_bytes(&seed.0);
        let id = DeviceId::from_public_key(key.verifying_key().as_bytes());
        Self { key, id }
    }

    pub fn generate_seed() -> IdentitySeed {
        IdentitySeed(random())
    }

    pub fn id(&self) -> DeviceId {
        self.id
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    pub(crate) fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.key.sign(message).to_bytes()
    }

    /// Clave con la que hablan entre sí dos equipos emparejados con este PC. Se calcula igual cada
    /// vez, así que no hay que guardarla, y quien conoce la suya no puede deducir otra.
    pub fn friend_key(&self, one: DeviceId, other: DeviceId) -> [u8; 32] {
        let (first, second) = if one < other { (one, other) } else { (other, one) };
        hkdf_sha256(self.key.as_bytes(), &[b"mirror-friend-key", &first.0[..], &second.0].concat())
    }

    /// Valor de la cabecera [`mirror_proto::cloud::AUTH_HEADER`] para entrar en `server`, que solo admite unos
    /// minutos de diferencia entre `now_ms` y su reloj. `pass`: si no es el PC del grupo, la clave pública de ese PC
    /// y el pase que dio, en base64url.
    pub fn cloud_auth(
        &self,
        server: &str,
        kind: DeviceKind,
        pass: Option<(&[u8; 32], &str)>,
        now_ms: u64,
    ) -> String {
        let group = pass.map_or(self.id, |(pc, _)| DeviceId::from_public_key(pc));
        let auth = CloudAuth {
            v: 2,
            kind,
            pk: URL_SAFE_NO_PAD.encode(self.public_key()),
            ts_ms: now_ms,
            sig: self.signature(&CloudAuth::signed_text(server, group, self.id, kind, now_ms)),
            pc: pass.map(|(pc, _)| URL_SAFE_NO_PAD.encode(pc)),
            pass: pass.map(|(_, pass)| pass.to_owned()),
        };
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&auth).expect("CloudAuth siempre es JSON válido"))
    }

    /// Con qué puede `guest` llamar al grupo de este PC. Sale siempre igual: no hay que guardarlo.
    pub fn cloud_pass(&self, guest: DeviceId) -> [u8; 64] {
        self.sign(pass_text(self.id, guest).as_bytes())
    }

    /// Constancia de que este PC olvidó a `guest`. `pair`: [`pair_tag`].
    pub(crate) fn cloud_gone(&self, guest: DeviceId, pair: &str) -> String {
        self.signature(&gone_text(self.id, guest, pair))
    }

    fn signature(&self, text: &str) -> String {
        URL_SAFE_NO_PAD.encode(self.sign(text.as_bytes()))
    }
}

/// Si el PC de esa clave le dio ese pase a `guest`.
pub(crate) fn is_pass(pc: &[u8; 32], guest: DeviceId, pass: &[u8; 64]) -> bool {
    is_signed_by(pc, pass_text(DeviceId::from_public_key(pc), guest).as_bytes(), pass)
}

/// Nombra una unión sin decir nada de su clave: unirse otra vez con el mismo equipo da otro nombre.
pub(crate) fn pair_tag(pair_key: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(hkdf_sha256::<8>(pair_key, b"mirror-union-nombre"))
}

/// Si el dueño de `public_key` firmó ese mensaje. No admite claves débiles, con las que una misma firma
/// valdría para muchos.
pub(crate) fn is_signed_by(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(public_key)
        .is_ok_and(|key| key.verify_strict(message, &Signature::from_bytes(signature)).is_ok())
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Identity({})", self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_semilla_define_la_identidad() {
        let seed = Identity::generate_seed();
        let identity = Identity::from_seed(&seed);
        assert_eq!(identity.public_key(), Identity::from_seed(&seed).public_key());
        assert_eq!(identity.id(), DeviceId::from_public_key(&identity.public_key()));
        assert_ne!(identity.id(), Identity::from_seed(&Identity::generate_seed()).id());
    }

    /// Los mismos que comprueba el servidor con WebCrypto en `cloud/test/contrato.test.ts`: si algo cambia, dejan de
    /// entenderse.
    #[test]
    fn firma_lo_que_espera_el_servidor() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../../../cloud/test/vectores.json")).unwrap();
        let (server, now) = (vectors["server"].as_str().unwrap(), vectors["now_ms"].as_u64().unwrap());
        let pc = Identity::from_seed(&IdentitySeed([1; 32]));
        for (seed, kind) in [(1, DeviceKind::Pc), (2, DeviceKind::Phone), (3, DeviceKind::Watcher)] {
            let me = Identity::from_seed(&IdentitySeed([seed; 32]));
            let expected = &vectors["devices"][kind.as_str()];
            let (key, pass) = (pc.public_key(), URL_SAFE_NO_PAD.encode(pc.cloud_pass(me.id())));
            let pass = (kind != DeviceKind::Pc).then_some((&key, &pass[..]));
            assert_eq!(expected["header"], me.cloud_auth(server, kind, pass, now), "{kind:?}");
            assert_eq!(expected["id"], me.id().to_string());
        }
        let (phone, pair) = (Identity::from_seed(&IdentitySeed([2; 32])).id(), pair_tag(&[7; 32]));
        assert_eq!(
            (&vectors["gone"]["pair"], &vectors["gone"]["sig"]),
            (&pair.clone().into(), &pc.cloud_gone(phone, &pair).into())
        );
        for case in vectors["addresses"].as_array().unwrap() {
            let at = mirror_proto::cloud::CloudAddress::parse(case["url"].as_str().unwrap());
            assert_eq!(case["server"].as_str(), at.as_ref().map(|at| at.server()), "{case}");
            assert_eq!(case["socket"].as_str(), at.as_ref().map(|at| at.socket()).as_deref(), "{case}");
        }
    }

    #[test]
    fn un_pase_solo_vale_para_un_equipo_y_de_un_pc() {
        let [pc, other_pc, phone, other_phone] =
            [1, 2, 3, 4].map(|n| Identity::from_seed(&IdentitySeed([n; 32])));
        let pass = pc.cloud_pass(phone.id());
        assert!(is_pass(&pc.public_key(), phone.id(), &pass));
        assert!(!is_pass(&pc.public_key(), other_phone.id(), &pass));
        assert!(!is_pass(&other_pc.public_key(), phone.id(), &pass));
        assert!(!is_pass(&phone.public_key(), phone.id(), &pass));
        assert!(!is_pass(&pc.public_key(), phone.id(), &[0; 64]));
        // Lo que el PC firma para otra cosa no sirve de pase.
        assert!(!is_pass(&pc.public_key(), phone.id(), &pc.sign(phone.id().to_string().as_bytes())));
    }

    #[test]
    fn la_clave_de_cada_pareja_es_siempre_la_misma_y_distinta_de_las_demas() {
        let pc = Identity::from_seed(&IdentitySeed([1; 32]));
        let [a, b, c] = [1, 2, 3].map(|n| DeviceId([n; 16]));
        let key = pc.friend_key(a, b);
        assert_eq!(key, pc.friend_key(b, a), "a los dos les llega la misma");
        assert_eq!(key, Identity::from_seed(&IdentitySeed([1; 32])).friend_key(a, b));
        let others =
            [pc.friend_key(a, c), pc.friend_key(b, c), pc.friend_key(a, a), [1; 32], pc.public_key()];
        assert!(!others.contains(&key));
        assert_ne!(Identity::from_seed(&IdentitySeed([2; 32])).friend_key(a, b), key, "ni la de otro PC");
        // Si cambiara, los ya presentados dejarían de entenderse hasta que el PC volviera a encenderse.
        assert_eq!(key[..4], [221, 123, 212, 194]);
    }

    #[test]
    fn una_firma_solo_vale_para_su_mensaje_y_su_autor() {
        let (one, other) =
            (Identity::from_seed(&IdentitySeed([1; 32])), Identity::from_seed(&IdentitySeed([2; 32])));
        let signature = one.sign(b"hola");
        assert!(is_signed_by(&one.public_key(), b"hola", &signature));
        assert!(!is_signed_by(&one.public_key(), b"Hola", &signature));
        assert!(!is_signed_by(&other.public_key(), b"hola", &signature));
        for at in 0..64 {
            let mut altered = signature;
            altered[at] ^= 1;
            assert!(!is_signed_by(&one.public_key(), b"hola", &altered), "byte {at}");
        }
        // Con estas claves, la firma `R = identidad, S = 0` valdría para cualquier mensaje.
        let mut free = [0; 64];
        free[0] = 1;
        for weak in [[0; 32], {
            let mut one = [0; 32];
            one[0] = 1;
            one
        }] {
            assert!(!is_signed_by(&weak, b"cualquier cosa", &free));
        }
    }

    #[test]
    fn al_imprimirla_solo_se_ve_el_identificador() {
        let identity = Identity::from_seed(&IdentitySeed([1; 32]));
        assert_eq!(format!("{identity:?}"), format!("Identity({})", identity.id()));
    }
}
