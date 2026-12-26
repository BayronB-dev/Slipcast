//! Señalización: los saludos cifrados que permiten a dos equipos encontrarse.
//!
//! El mismo mensaje viaja por UDP (red local o dirección pública) o dentro de
//! un sobre opaco por el punto de encuentro.
//!
//! Sobre: `magic(1) | versión(1) | emisor(16) | receptor(16) | nonce(24) | cifrado+etiqueta`.
//! Se cifra con XChaCha20-Poly1305 usando la clave del par; los 34 primeros
//! bytes van como datos autenticados.

use crate::ids::{DeviceId, DeviceKind};
use crate::session::{Codec, ViewRequest};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// Distinto de los primeros bytes de STUN (0-3), DTLS (20-63) y RTP (128-191),
/// así un solo puerto UDP sirve para todo.
pub const ENVELOPE_MAGIC: u8 = 0xF5;
pub const ENVELOPE_AAD_LEN: usize = 1 + 1 + 16 + 16;
pub const ENVELOPE_HEADER_LEN: usize = ENVELOPE_AAD_LEN + 24;
/// Diferencia de reloj tolerada entre equipos.
pub const MAX_CLOCK_SKEW_MS: u64 = 10 * 60 * 1000;
/// Un sobre debe caber en un datagrama sin fragmentarse.
pub const MAX_ENVELOPE_LEN: usize = 1200;
/// Equipos de cada tipo que presenta un PC. Si conoce más, valen los últimos emparejados.
pub const MAX_FRIENDS: usize = 6;
/// Con estos límites, la presentación más larga cabe en un sobre.
pub const MAX_FRIEND_NAME_LEN: usize = 60;
pub const MAX_FRIEND_ADDRS: usize = 2;

pub type SessionId = u64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signal {
    /// Hora Unix en milisegundos. Con `msg_id`, impide repetir mensajes capturados. Va la primera en
    /// todas las versiones del protocolo: ver [`Self::time_of_any_version`].
    pub ts_ms: u64,
    pub msg_id: u64,
    pub body: SignalBody,
}

impl Signal {
    /// Cuándo se envió un mensaje que por lo demás no se entiende. Sin saberlo, uno grabado antes de
    /// actualizar pasaría por reciente.
    pub fn time_of_any_version(bytes: &[u8]) -> Option<u64> {
        postcard::take_from_bytes(bytes).ok().map(|(ts_ms, _)| ts_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalBody {
    /// "¿Estás ahí?" en la red local.
    Probe,
    ProbeAck {
        probe: u64,
        state: HostState,
    },
    /// Siempre lo envía el celular.
    Hello(SessionOffer),
    Welcome(SessionAnswer),
    Reject {
        session: SessionId,
        reason: RejectReason,
    },
    /// Candidato descubierto después del saludo.
    Candidate {
        session: SessionId,
        candidate: IceCandidate,
    },
    /// El PC pide al celular que se conecte.
    Call {
        want: SessionWant,
    },
    CallAck {
        call: u64,
    },
    /// Despedida con motivo; permite distinguir "apagado" de "sin conexión".
    Farewell {
        reason: FarewellReason,
    },
    Power {
        action: PowerAction,
        force: bool,
    },
    PowerAck {
        request: u64,
        result: PowerResult,
    },
    /// Para el ayudante: enviar el paquete de encendido a estas direcciones.
    Wake {
        target: DeviceId,
        macs: Vec<[u8; 6]>,
    },
    WakeAck {
        request: u64,
        sent: bool,
    },
    /// El emisor dejó de confiar en el receptor.
    Unpair,
    /// El PC presenta a quienes no están emparejados entre sí: a un celular, los ayudantes que
    /// pueden encender ese PC; a un ayudante, los celulares que se lo pueden pedir. La lista va
    /// siempre completa y sustituye a la anterior del mismo PC.
    Introduce {
        friends: Vec<Friend>,
    },
    /// Confirma [`Self::Introduce`], [`Self::Here`] o [`Self::Pass`].
    IntroduceAck {
        request: u64,
    },
    /// Deshace lo pedido con [`Self::Power`] durante el aviso. Se contesta con [`Self::PowerAck`].
    CancelPower,
    /// Quién es ahora el emisor; se lo cuenta al PC al arrancar y cuando cambia. Un celular puede
    /// convertirse en ayudante; un ayudante no vuelve a ser celular sin emparejarse otra vez.
    Here {
        kind: DeviceKind,
        name: String,
        /// Dónde está un ayudante en la red local: nunca abre sesiones, así que el PC no lo sabría.
        addrs: Vec<SocketAddr>,
    },
    /// Con qué entra el receptor en el grupo de este PC del punto de encuentro, y dónde está. Lo manda al
    /// unirse, con el primer mensaje de cada equipo tras arrancar y en cada saludo. Se confirma con
    /// [`Self::IntroduceAck`].
    Pass {
        /// Vacía si este PC no usa ninguno.
        cloud_url: Option<String>,
        /// Firma del PC sobre `mirror_proto::cloud::pass_text`.
        #[serde(with = "serde_bytes")]
        pass: [u8; 64],
    },
    /// Una notificación del celular, para enseñarla en el PC. Se confirma con [`Self::IntroduceAck`].
    Alert(Alert),
    /// Esa notificación ya no está en el celular. Se confirma igual.
    AlertGone {
        key: u64,
    },
}

/// Una notificación de otra app del celular. Su contenido es de la persona: no se escribe en ningún registro.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    /// La identifica mientras esté a la vista en el celular: si llega otra con la misma, la sustituye.
    pub key: u64,
    /// El identificador de la app que la puso, como `com.whatsapp`. Vacío si no cabe.
    pub package: String,
    /// Cómo se llama esa app.
    pub app: String,
    pub title: String,
    pub text: String,
}

impl Alert {
    /// Con estos límites, en bytes, la más larga cabe en un sobre.
    pub const MAX_PACKAGE: usize = 100;
    pub const MAX_APP: usize = 60;
    pub const MAX_TITLE: usize = 160;
    pub const MAX_TEXT: usize = 700;

    /// Recortada para que quepa, sin partir ninguna letra.
    pub fn fitting(mut self) -> Self {
        if self.package.len() > Self::MAX_PACKAGE {
            self.package.clear();
        }
        shorten(&mut self.app, Self::MAX_APP);
        shorten(&mut self.title, Self::MAX_TITLE);
        shorten(&mut self.text, Self::MAX_TEXT);
        self
    }
}

impl std::fmt::Debug for Alert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Alert").finish_non_exhaustive()
    }
}

fn shorten(text: &mut String, most: usize) {
    const REST: &str = "…";
    if text.len() <= most {
        return;
    }
    let mut end = most - REST.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.truncate(text.trim_end().len());
    text.push_str(REST);
}

/// Un equipo que el PC presenta a otro, con la clave para que hablen entre ellos aunque él esté
/// apagado.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub id: DeviceId,
    pub kind: DeviceKind,
    pub name: String,
    pub public_key: [u8; 32],
    pub pair_key: [u8; 32],
    /// Dónde encontrarlo en la red local. Solo las de los ayudantes: ellos nunca llaman a nadie.
    pub addrs: Vec<SocketAddr>,
}

impl std::fmt::Debug for Friend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Friend")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionWant {
    pub view_pc: bool,
    pub view_phone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IceParams {
    pub ufrag: String,
    pub pwd: String,
    /// SHA-256 del certificado DTLS.
    pub fingerprint: [u8; 32],
    /// Primer mensaje SCTP, para ahorrar dos viajes de ida y vuelta.
    #[serde(with = "serde_bytes")]
    pub sctp_init: Vec<u8>,
    pub candidates: Vec<IceCandidate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CandidateKind {
    Host,
    /// Vista desde internet mediante STUN.
    Reflexive,
    /// Puerto abierto en el router por UPnP o a mano.
    Mapped,
    Relay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IceCandidate {
    pub addr: SocketAddr,
    pub kind: CandidateKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOffer {
    pub session: SessionId,
    pub want: SessionWant,
    pub ice: IceParams,
    /// Si viene, el PC prepara la captura antes de terminar de conectar.
    pub view: Option<ViewRequest>,
    pub app_version: String,
    /// Lo acaba de pedir el usuario. Si no, es la app la que vuelve por su cuenta tras un
    /// corte o un cambio de red, y no debe quitarle nada a nadie.
    pub asked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAnswer {
    pub session: SessionId,
    pub ice: IceParams,
    pub app_version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    Busy,
    VersionMismatch,
    Disabled,
}

/// Lo que un equipo cuenta de sí mismo a quien ya está emparejado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostState {
    pub kind: DeviceKind,
    pub name: String,
    pub app_version: String,
    /// Hay un usuario con sesión iniciada.
    pub user_session: bool,
    pub locked: bool,
    pub busy: bool,
    /// Vacía: apagado, no hay forma de despertarlo por la red.
    pub macs: Vec<[u8; 6]>,
    /// Windows no dice que falte nada para el encendido por red.
    pub wake_ready: bool,
    /// Puede capturar y manejarse sin tocar el equipo.
    pub remote_ready: bool,
    /// Vacía con `remote_ready`: ese PC sabe que no puede mostrar su pantalla.
    pub codecs: Vec<Codec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FarewellReason {
    Shutdown,
    Restart,
    Suspend,
    ServiceStop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerAction {
    Shutdown,
    Restart,
    Suspend,
    Lock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerResult {
    /// Aceptada; se ejecuta tras el aviso cancelable en el PC.
    Scheduled,
    Done,
    Unsupported,
    Failed,
    /// Ya no queda nada programado.
    Cancelled,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::StreamKind;

    #[test]
    fn el_saludo_cabe_en_un_datagrama() {
        let v4 = |i: u8| IceCandidate {
            addr: format!("192.168.100.{i}:47820").parse().unwrap(),
            kind: CandidateKind::Host,
        };
        let v6 = |i: u8| IceCandidate {
            addr: format!("[2001:db8:1234:5678:9abc:def0:1234:56{i:02}]:47820").parse().unwrap(),
            kind: CandidateKind::Reflexive,
        };
        let hello = Signal {
            ts_ms: u64::MAX,
            msg_id: u64::MAX,
            body: SignalBody::Hello(SessionOffer {
                session: u64::MAX,
                want: SessionWant { view_pc: true, view_phone: true },
                ice: IceParams {
                    ufrag: "x".repeat(32),
                    pwd: "y".repeat(48),
                    fingerprint: [9; 32],
                    sctp_init: vec![0; 160],
                    candidates: (0..8).map(v4).chain((0..8).map(v6)).collect(),
                },
                view: Some(ViewRequest::new(StreamKind::PcScreen)),
                app_version: "10.10.10".into(),
                asked: true,
            }),
        };
        let total = ENVELOPE_HEADER_LEN + crate::encode(&hello).len() + 16;
        assert!(total <= MAX_ENVELOPE_LEN, "{total} bytes");
    }

    #[test]
    fn la_presentacion_mas_larga_cabe_en_un_datagrama() {
        let friend = Friend {
            id: DeviceId([0xFF; 16]),
            kind: DeviceKind::Watcher,
            name: "x".repeat(MAX_FRIEND_NAME_LEN),
            public_key: [0xFF; 32],
            pair_key: [0xFF; 32],
            addrs: vec!["[fd00:1234:5678:9abc:def0:1234:5678:9abc]:65535".parse().unwrap(); MAX_FRIEND_ADDRS],
        };
        let body = SignalBody::Introduce { friends: vec![friend; MAX_FRIENDS] };
        let introduction = Signal { ts_ms: u64::MAX, msg_id: u64::MAX, body };
        let total = ENVELOPE_HEADER_LEN + crate::encode(&introduction).len() + 16;
        assert!(total <= MAX_ENVELOPE_LEN, "{total} bytes");
        assert_eq!(crate::decode::<Signal>(&crate::encode(&introduction)).unwrap(), introduction);
    }

    #[test]
    fn la_notificacion_mas_larga_cabe_en_un_datagrama() {
        let long = |c: &str| c.repeat(2_000);
        let alert = Alert {
            key: u64::MAX,
            package: "x".repeat(100),
            app: long("ñ"),
            title: long("🙂"),
            text: long("á "),
        };
        let alert = alert.fitting();
        assert_eq!(alert.package.len(), 100);
        assert!(alert.app.len() <= 60 && alert.title.len() <= 160 && alert.text.len() <= 700);
        assert!(alert.app.ends_with("ñ…") && alert.title.ends_with("🙂…") && alert.text.ends_with("á…"));
        let signal = Signal { ts_ms: u64::MAX, msg_id: u64::MAX, body: SignalBody::Alert(alert.clone()) };
        let total = ENVELOPE_HEADER_LEN + crate::encode(&signal).len() + 16;
        assert!(total <= MAX_ENVELOPE_LEN, "{total} bytes");
        assert_eq!(crate::decode::<Signal>(&crate::encode(&signal)).unwrap(), signal);
        let short =
            Alert { key: 1, package: "x".repeat(101), app: "a".into(), title: "b".into(), text: "c".into() };
        let fitted = short.fitting();
        assert_eq!((&fitted.package[..], &fitted.app[..], &fitted.text[..]), ("", "a", "c"));
    }

    #[test]
    fn lo_que_dice_una_notificacion_no_sale_al_imprimirla() {
        let secret = |text: &str| text.to_owned();
        let alert = Alert {
            key: 77,
            package: secret("com.x"),
            app: secret("Banco"),
            title: secret("Ana"),
            text: secret("1234"),
        };
        let text = format!("{:?}", SignalBody::Alert(alert));
        assert!(!["77", "com.x", "Banco", "Ana", "1234"].iter().any(|part| text.contains(part)), "{text}");
    }

    /// Los equipos sin actualizar distinguen los mensajes por su posición.
    #[test]
    fn lo_nuevo_va_al_final_y_lo_de_antes_no_se_mueve() {
        let first = |body: &SignalBody| crate::encode(body)[0];
        assert_eq!(first(&SignalBody::Unpair), 13);
        assert_eq!(first(&SignalBody::Introduce { friends: Vec::new() }), 14);
        assert_eq!(first(&SignalBody::IntroduceAck { request: 1 }), 15);
        assert_eq!(first(&SignalBody::CancelPower), 16);
        let here = SignalBody::Here { kind: DeviceKind::Phone, name: String::new(), addrs: Vec::new() };
        assert_eq!(first(&here), 17);
        let pass = SignalBody::Pass { cloud_url: Some("https://ejemplo.app".into()), pass: [9; 64] };
        assert_eq!(first(&pass), 18);
        assert_eq!(crate::decode::<SignalBody>(&crate::encode(&pass)).unwrap(), pass);
        let alert = Alert {
            key: 1,
            package: String::new(),
            app: String::new(),
            title: String::new(),
            text: String::new(),
        };
        assert_eq!(crate::encode(&SignalBody::Alert(alert)), [19, 1, 0, 0, 0, 0]);
        assert_eq!(crate::encode(&SignalBody::AlertGone { key: 1 }), [20, 1]);
        assert_eq!(crate::encode(&PowerResult::Failed), [3]);
        assert_eq!(crate::encode(&PowerResult::Cancelled), [4]);
        let signal = Signal { ts_ms: 1_798_000_000_123, msg_id: u64::MAX, body: SignalBody::Unpair };
        let bytes = crate::encode(&signal);
        assert_eq!(Signal::time_of_any_version(&bytes), Some(signal.ts_ms));
        assert_eq!(Signal::time_of_any_version(&[0xFF; 3]), None);
    }

    #[test]
    fn las_claves_de_un_presentado_no_salen_al_imprimirlo() {
        let friend = Friend {
            id: DeviceId([1; 16]),
            kind: DeviceKind::Phone,
            name: "moto".into(),
            public_key: [201; 32],
            pair_key: [202; 32],
            addrs: Vec::new(),
        };
        let text = format!("{:?}", SignalBody::Introduce { friends: vec![friend] });
        assert!(text.contains("moto") && !text.contains("201") && !text.contains("202"), "{text}");
    }
}
