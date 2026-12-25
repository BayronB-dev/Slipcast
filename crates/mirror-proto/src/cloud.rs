//! Mensajes JSON entre un dispositivo y el punto de encuentro de Cloudflare.
//!
//! Cada PC es un grupo; su identificador es el del propio PC. El servidor solo
//! reenvía sobres opacos y lleva la cuenta de quién está conectado.
//!
//! Se entra con `GET https://{servidor}/v2/ws` y la cabecera [`AUTH_HEADER`]: un [`CloudAuth`] en JSON y
//! base64url. No hay ninguna clave compartida. El PC demuestra que el grupo es suyo; los demás traen además su
//! pase: la firma del PC sobre [`pass_text`]. Con eso el servidor descarta a un extraño sin consultar nada, pero
//! entrar lo decide la lista de admitidos ([`CloudUp::Allow`]).

use crate::ids::{DeviceId, DeviceKind};
use crate::signal::FarewellReason;
use serde::de::{value, IntoDeserializer};
use serde::{Deserialize, Serialize};

pub const AUTH_HEADER: &str = "x-mirror-auth";
/// Por qué no se deja entrar: ver [`Why`].
pub const WHY_HEADER: &str = "x-mirror-why";
/// Al entrar, cada cuántos segundos hay que latir, dentro de [`PING_SECS`]. Sin ella, [`PING_INTERVAL_SECS`].
pub const PING_HEADER: &str = "x-mirror-ping";
pub const PING_SECS: std::ops::RangeInclusive<u64> = 15..=300;
/// Latido de texto; el servidor contesta [`PONG`] sin despertar.
pub const PING: &str = "ping";
pub const PONG: &str = "pong";
pub const PING_INTERVAL_SECS: u64 = 20;
/// En un 401 por tener mal la hora, la hora del servidor (Unix en ms, en texto).
pub const TIME_HEADER: &str = "x-mirror-time";
/// Códigos con los que el servidor cierra la conexión.
pub const CLOSE_STALE: u16 = 4000;
/// Otra conexión del mismo equipo tomó su lugar.
pub const CLOSE_REPLACED: u16 = 4001;
/// El PC lo olvidó: no volver a conectar hasta emparejar de nuevo.
pub const CLOSE_REVOKED: u16 = 4003;
/// Insistió pasado el límite.
pub const CLOSE_FLOOD: u16 = 4008;
/// El PC pidió borrar el grupo, o caducó.
pub const CLOSE_ERASED: u16 = 4010;

/// Quién entra. Su identificador y el del grupo no viajan: el servidor los calcula de las claves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAuth {
    /// Siempre 2.
    pub v: u8,
    pub kind: DeviceKind,
    /// Su clave pública. Todo lo de aquí va en base64url sin relleno.
    pub pk: String,
    pub ts_ms: u64,
    /// Su firma sobre [`Self::signed_text`].
    pub sig: String,
    /// Clave pública del PC del grupo y el pase que firmó. No van si quien entra es ese PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
}

impl CloudAuth {
    /// `server`: [`CloudAddress::server`]. Lo firmado para un servidor no sirve en otro.
    pub fn signed_text(server: &str, group: DeviceId, id: DeviceId, kind: DeviceKind, ts_ms: u64) -> String {
        format!("mirror-ws2|{server}|{group}|{id}|{}|{ts_ms}", kind.as_str())
    }
}

/// Lo que firma el PC para que otro equipo pueda llamar a su grupo. No caduca ni nombra al servidor: solo
/// dice de quién es el equipo.
pub fn pass_text(group: DeviceId, id: DeviceId) -> String {
    format!("mirror-pase|{group}|{id}")
}

/// Lo que firma el PC al olvidar a un equipo. `pair` distingue esa unión de otra posterior con el mismo
/// equipo. El servidor se lo devuelve si más tarde vuelve a admitirlo con la misma unión: es que se restauró
/// de una copia. Va sin horas, que en un PC recién restaurado pueden estar mal.
pub fn gone_text(group: DeviceId, id: DeviceId, pair: &str) -> String {
    format!("mirror-fuera|{group}|{id}|{pair}")
}

/// Por qué el servidor no deja entrar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// La cabecera o la firma no valen.
    Auth,
    /// La hora está mal; la buena viene en [`TIME_HEADER`].
    Clock,
    /// Falta el pase, o no es de ese PC.
    Pass,
    /// El PC no lo ha admitido.
    Member,
    /// El PC lo olvidó.
    Revoked,
    /// El PC de ese grupo aún no ha entrado nunca, o hace tanto que se borró.
    Group,
    /// Apartado a mano por quien lleva el servidor.
    Blocked,
    /// Demasiadas conexiones.
    Limit,
    /// No se admiten PC nuevos por ahora.
    Closed,
    /// Hoy no puede atender a nadie más: ya no caben más PC nuevos, o agotó su cupo del día. Lo segundo le pasa
    /// también a quien ya estaba dentro.
    Busy,
}

/// Como llega en [`WHY_HEADER`]. Un servidor más nuevo puede dar un motivo que aquí no se conozca.
impl std::str::FromStr for Why {
    type Err = value::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::deserialize(text.into_deserializer())
    }
}

/// Dónde está el punto de encuentro: `https://servidor`, sin nada detrás.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudAddress {
    secure: bool,
    server: String,
}

impl CloudAddress {
    /// Sin cifrar solo se admite para pruebas.
    pub fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.trim().split_once("://")?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" | "wss" => true,
            "http" | "ws" => false,
            _ => return None,
        };
        let server = rest.strip_suffix('/').unwrap_or(rest).to_ascii_lowercase();
        let usual = if secure { ":443" } else { ":80" };
        let server = server.strip_suffix(usual).unwrap_or(&server).to_owned();
        let host = server.rsplit_once(':').map_or(&server[..], |(host, port)| {
            if port.parse::<u16>().is_ok() {
                host
            } else {
                &server
            }
        });
        let plain = |c: char| c.is_ascii_alphanumeric() || "-._:[]".contains(c);
        let valid = !host.is_empty() && server.chars().all(plain);
        valid.then_some(Self { secure, server })
    }

    /// Su nombre como lo ve el propio servidor (`URL.host`): en minúsculas y con el puerto solo si no es el
    /// de siempre.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// Por dónde se entra.
    pub fn socket(&self) -> String {
        format!("{}://{}/v2/ws", if self.secure { "wss" } else { "ws" }, self.server)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum CloudUp {
    /// Reenviar un sobre cifrado (base64url) a otro miembro.
    Send { to: DeviceId, d: String },
    /// Solo el PC dueño del grupo: admitir o expulsar a un miembro.
    Allow {
        id: DeviceId,
        pk: String,
        kind: DeviceKind,
        /// Qué unión es: 8 bytes que salen de la clave del par. Si es una que ya se olvidó, el servidor
        /// contesta [`CloudDown::Gone`] y no lo admite.
        pair: String,
    },
    Revoke {
        id: DeviceId,
        /// Qué unión se olvida, y la firma del PC sobre [`gone_text`]. No van si este PC no lo tenía por
        /// unido.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pair: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sig: Option<String>,
    },
    /// Despedida antes de cerrar.
    Farewell { reason: FarewellReason },
    /// Pide el estado actual de todos los miembros.
    Who,
    /// Solo el PC: borrar todo lo que el servidor sabe de su grupo. Contesta [`CloudDown::Erased`].
    Erase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum CloudDown {
    Msg {
        from: DeviceId,
        d: String,
    },
    /// El destinatario de un `send` no está conectado.
    Offline {
        id: DeviceId,
    },
    /// Al conectar, al pedirlo con `who` y cada vez que cambia.
    Presence {
        members: Vec<MemberPresence>,
    },
    Error {
        code: CloudErrorCode,
    },
    /// Al PC: ya había olvidado esa unión con ese equipo. `sig` es su propia firma.
    Gone {
        id: DeviceId,
        pair: String,
        sig: String,
    },
    Erased,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberPresence {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub online: bool,
    /// Última señal de vida, hora Unix en milisegundos.
    pub last_seen_ms: u64,
    /// Motivo de la última despedida, si la hubo.
    pub farewell: Option<FarewellReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudErrorCode {
    NotAllowed,
    BadMessage,
    TooLarge,
    RateLimited,
    /// No caben más equipos en el grupo.
    Full,
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use sha2::{Digest, Sha256};

    #[test]
    fn json_estable_para_el_servidor() {
        let id = DeviceId([0; 16]);
        let up = CloudUp::Send { to: id, d: "abc".into() };
        assert_eq!(
            serde_json::to_string(&up).unwrap(),
            r#"{"t":"send","to":"aaaaaaaaaaaaaaaaaaaaaaaaaa","d":"abc"}"#
        );
        let bye = CloudUp::Farewell { reason: FarewellReason::Shutdown };
        assert_eq!(serde_json::to_string(&bye).unwrap(), r#"{"t":"farewell","reason":"shutdown"}"#);
        assert_eq!(serde_json::to_string(&CloudUp::Who).unwrap(), r#"{"t":"who"}"#);
        let down: CloudDown = serde_json::from_str(
            r#"{"t":"presence","members":[{"id":"aaaaaaaaaaaaaaaaaaaaaaaaaa","kind":"pc","online":false,"last_seen_ms":5,"farewell":"restart"}]}"#,
        )
        .unwrap();
        let CloudDown::Presence { members } = down else { panic!("variante equivocada") };
        assert_eq!(members[0].farewell, Some(FarewellReason::Restart));
    }

    /// Letra por letra: la otra mitad está en `cloud/src/protocol.ts`.
    #[test]
    fn admitir_y_olvidar_se_escriben_como_los_lee_el_servidor() {
        let id = DeviceId([0; 16]);
        let (pair, sig) = ("-opiF6gMubU".to_owned(), Some("ZmlybWE".to_owned()));
        let allow = CloudUp::Allow { id, pk: "cGs".into(), kind: DeviceKind::Phone, pair: pair.clone() };
        let me = r#""id":"aaaaaaaaaaaaaaaaaaaaaaaaaa""#;
        let down = |json: &str| serde_json::from_str::<CloudDown>(json).unwrap();
        for (up, json) in [
            (allow, format!(r#"{{"t":"allow",{me},"pk":"cGs","kind":"phone","pair":"-opiF6gMubU"}}"#)),
            (
                CloudUp::Revoke { id, pair: Some(pair), sig },
                format!(r#"{{"t":"revoke",{me},"pair":"-opiF6gMubU","sig":"ZmlybWE"}}"#),
            ),
            // De quien no se tenía por unido no hay unión que nombrar.
            (CloudUp::Revoke { id, pair: None, sig: None }, format!(r#"{{"t":"revoke",{me}}}"#)),
            (CloudUp::Erase, r#"{"t":"erase"}"#.into()),
        ] {
            assert_eq!(serde_json::to_string(&up).unwrap(), json);
        }
        assert_eq!(
            down(&format!(r#"{{"t":"gone",{me},"pair":"-opiF6gMubU","sig":"ZmlybWE"}}"#)),
            CloudDown::Gone { id, pair: "-opiF6gMubU".into(), sig: "ZmlybWE".into() }
        );
        assert_eq!(down(r#"{"t":"erased"}"#), CloudDown::Erased);
        assert_eq!(down(r#"{"t":"error","code":"full"}"#), CloudDown::Error { code: CloudErrorCode::Full });
    }

    /// Los mismos equipos que `cloud/test/vectores.json`. La huella de la cabecera fija hasta el orden de los
    /// campos.
    #[test]
    fn la_cabecera_es_la_acordada() {
        const PC: &str = "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w";
        let id = |pk: &str| {
            let pk: [u8; 32] = URL_SAFE_NO_PAD.decode(pk).unwrap().try_into().unwrap();
            DeviceId::from_public_key(&pk)
        };
        let phone = (
            "gTl3Dqh9F19Wo1Rmw0x-zMuNipG07jeiXfYPW4_Js5Q",
            "RavIA7lshh5jyWSxMmXKVQpTMageTl25DMyvaDdlnGobRl9Z5_PpdDWHlPfIkwRm9jOMTFhZe3RUCtr0t_GECA",
        );
        for (kind, pk, pass, sig, text, digest) in [
            (
                DeviceKind::Pc,
                PC,
                None,
                "_OzLX760kl99HfC7TNc_UjiNtPATV0SqlTPA5x6Xp4yHkPuJnL7VpKKOpgyeGbRaslQrNNEGDxCbY5vpreRlBw",
                "gr2q7gf5lh6pzfdnurnkvputhm|gr2q7gf5lh6pzfdnurnkvputhm|pc",
                "5805345675f7e9d9d27220013c2ef03ca349c523599bd2f932eaf4e2f44852f8",
            ),
            (
                DeviceKind::Phone,
                phone.0,
                Some(phone.1),
                "lWyrYfe68TbTwptjhQBblhtZ6LTD5WTczDMivgE0A6ss4R4fSLZA2AQXaBgPG6JgJBbOsnOlgjIGk0ORt_2ZAw",
                "gr2q7gf5lh6pzfdnurnkvputhm|ni4ahvpqlgicuhdnv66jxjdssi|phone",
                "0dc7e7c9248f6aa394f532113e1d32119dca632dd3794b248d7faedc94e476dc",
            ),
        ] {
            let ts_ms = 1_798_000_000_123;
            let signed = CloudAuth::signed_text("encuentro.ejemplo.app", id(PC), id(pk), kind, ts_ms);
            assert_eq!(signed, format!("mirror-ws2|encuentro.ejemplo.app|{text}|1798000000123"));
            let auth = CloudAuth {
                v: 2,
                kind,
                pk: pk.into(),
                ts_ms,
                sig: sig.into(),
                pc: pass.map(|_| PC.into()),
                pass: pass.map(Into::into),
            };
            let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&auth).unwrap());
            let found: String = Sha256::digest(header).iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(found, digest, "{kind:?}");
        }
        let (group, guest) = (id(PC), id(phone.0));
        assert_eq!(
            pass_text(group, guest),
            "mirror-pase|gr2q7gf5lh6pzfdnurnkvputhm|ni4ahvpqlgicuhdnv66jxjdssi"
        );
        assert_eq!(
            gone_text(group, guest, "-opiF6gMubU"),
            "mirror-fuera|gr2q7gf5lh6pzfdnurnkvputhm|ni4ahvpqlgicuhdnv66jxjdssi|-opiF6gMubU"
        );
    }

    #[test]
    fn cada_rechazo_se_lee_de_su_cabecera() {
        let names =
            ["auth", "clock", "pass", "member", "revoked", "group", "blocked", "limit", "closed", "busy"];
        for name in names {
            let why: Why = name.parse().unwrap();
            assert_eq!(serde_json::to_value(why).unwrap(), name);
        }
        assert!("".parse::<Why>().is_err() && "uno-nuevo".parse::<Why>().is_err());
    }

    #[test]
    fn la_direccion_es_solo_el_servidor() {
        let read = |url: &str| CloudAddress::parse(url).map(|at| (at.server().to_owned(), at.socket()));
        for url in [
            "https://Encuentro.Ejemplo.app",
            " https://encuentro.ejemplo.app/ ",
            "wss://encuentro.ejemplo.app:443",
        ] {
            let expected = ("encuentro.ejemplo.app".into(), "wss://encuentro.ejemplo.app/v2/ws".into());
            assert_eq!(read(url), Some(expected), "{url}");
        }
        assert_eq!(read("https://ejemplo.app:8443").unwrap().0, "ejemplo.app:8443");
        assert_eq!(read("http://127.0.0.1:8787").unwrap().1, "ws://127.0.0.1:8787/v2/ws");
        for bad in [
            "",
            "ejemplo.app",
            "https://",
            "https:///",
            "https://:443",
            "ftp://ejemplo.app",
            "https://a@b.app",
            "https://a.app?y",
            "https://a.app#y",
            "https://a.app/x",
            "https://a.app/x/",
            "https://a.app//",
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
    }
}
