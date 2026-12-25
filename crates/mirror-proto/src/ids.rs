//! Identidad de los dispositivos.

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{fmt, str::FromStr};

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
/// 16 bytes en base32 sin relleno.
const TEXT_LEN: usize = 26;

/// Identificador público de un dispositivo: los primeros 16 bytes del SHA-256
/// de su clave pública Ed25519. En JSON viaja como texto; en binario, como bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub [u8; 16]);

impl DeviceId {
    pub fn from_public_key(public_key: &[u8; 32]) -> Self {
        let digest = Sha256::digest(public_key);
        let mut id = [0u8; 16];
        id.copy_from_slice(&digest[..16]);
        Self(id)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = u128::from_be_bytes(self.0);
        let mut out = [0u8; TEXT_LEN];
        for (i, slot) in out.iter_mut().enumerate() {
            // 26 símbolos de 5 bits son 130: los 2 bits que sobran van al final, en cero.
            let shift = 123i32 - 5 * i as i32;
            let bits = if shift >= 0 { value >> shift } else { value << -shift };
            *slot = ALPHABET[(bits & 31) as usize];
        }
        f.write_str(std::str::from_utf8(&out).expect("alfabeto ASCII"))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({self})")
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("identificador de dispositivo no válido")]
pub struct InvalidDeviceId;

impl FromStr for DeviceId {
    type Err = InvalidDeviceId;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() != TEXT_LEN {
            return Err(InvalidDeviceId);
        }
        let mut value: u128 = 0;
        for (i, c) in s.bytes().enumerate() {
            let digit = match c {
                b'a'..=b'z' => c - b'a',
                b'2'..=b'7' => c - b'2' + 26,
                _ => return Err(InvalidDeviceId),
            } as u128;
            let shift = 123i32 - 5 * i as i32;
            if shift >= 0 {
                value |= digit << shift;
            } else {
                if digit & 3 != 0 {
                    return Err(InvalidDeviceId);
                }
                value |= digit >> -shift;
            }
        }
        Ok(Self(value.to_be_bytes()))
    }
}

impl Serialize for DeviceId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            s.collect_str(self)
        } else {
            self.0.serialize(s)
        }
    }
}

impl<'de> Deserialize<'de> for DeviceId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            String::deserialize(d)?.parse().map_err(de::Error::custom)
        } else {
            Ok(Self(<[u8; 16]>::deserialize(d)?))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Pc,
    Phone,
    /// Equipo encendido en casa que envía el paquete de encendido.
    Watcher,
}

impl DeviceKind {
    /// Como va en JSON y en lo que se firma.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pc => "pc",
            Self::Phone => "phone",
            Self::Watcher => "watcher",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_ida_y_vuelta() {
        for seed in 0u8..64 {
            let id = DeviceId::from_public_key(&[seed; 32]);
            let text = id.to_string();
            assert_eq!(text.len(), TEXT_LEN);
            assert_eq!(text.parse::<DeviceId>().unwrap(), id);
        }
        assert_eq!(DeviceId([0xff; 16]).to_string().parse(), Ok(DeviceId([0xff; 16])));
    }

    #[test]
    fn rechaza_textos_no_validos() {
        assert!("".parse::<DeviceId>().is_err());
        assert!("A".repeat(26).parse::<DeviceId>().is_err());
        assert!("b".repeat(26).parse::<DeviceId>().is_err(), "bits sobrantes distintos de cero");
        assert!("a".repeat(27).parse::<DeviceId>().is_err());
    }

    /// Va en lo que se firma: si no fuera igual que en JSON, el servidor no reconocería la firma.
    #[test]
    fn cada_tipo_se_llama_igual_en_json_y_en_lo_que_se_firma() {
        for kind in [DeviceKind::Pc, DeviceKind::Phone, DeviceKind::Watcher] {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
        }
    }

    #[test]
    fn json_es_texto_y_binario_son_16_bytes() {
        let id = DeviceId::from_public_key(&[7; 32]);
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{id}\""));
        assert_eq!(crate::encode(&id).len(), 16);
        assert_eq!(crate::decode::<DeviceId>(&crate::encode(&id)).unwrap(), id);
    }
}
