//! Vectores de prueba para el punto de encuentro. Ver Cargo.toml.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signer, SigningKey};
use mirror_proto::cloud::*;
use mirror_proto::signal::{FarewellReason, MAX_CLOCK_SKEW_MS};
use mirror_proto::{DeviceId, DeviceKind};
use serde_json::{json, Value};

const TS_MS: u64 = 1_798_000_000_123;
const SERVER: &str = "encuentro.ejemplo.app";
/// `mirror_core::identity::pair_tag` de la clave de par `[7; 32]`: lo comprueba allí una prueba.
const PAIR: &str = "-opiF6gMubU";

struct Device {
    key: SigningKey,
    id: DeviceId,
    kind: DeviceKind,
}

impl Device {
    fn new(seed: u8, kind: DeviceKind) -> Self {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let id = DeviceId::from_public_key(key.verifying_key().as_bytes());
        Self { key, id, kind }
    }

    fn pk(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key.verifying_key().as_bytes())
    }

    fn sign(&self, text: &str) -> String {
        URL_SAFE_NO_PAD.encode(self.key.sign(text.as_bytes()).to_bytes())
    }

    /// Con qué entra en el grupo de `pc`.
    fn auth(&self, pc: &Device) -> CloudAuth {
        self.auth_with(pc, SERVER, self.kind, TS_MS)
    }

    fn auth_with(&self, pc: &Device, server: &str, kind: DeviceKind, ts_ms: u64) -> CloudAuth {
        let guest = self.id != pc.id;
        CloudAuth {
            v: 2,
            kind,
            pk: self.pk(),
            ts_ms,
            sig: self.sign(&CloudAuth::signed_text(server, pc.id, self.id, kind, ts_ms)),
            pc: guest.then(|| pc.pk()),
            pass: guest.then(|| pc.sign(&pass_text(pc.id, self.id))),
        }
    }

    fn describe(&self, pc: &Device) -> Value {
        let auth = self.auth(pc);
        let mut out = json!({
            "seed": hex(self.key.as_bytes()),
            "group": pc.id,
            "id": self.id,
            "signed_text": CloudAuth::signed_text(SERVER, pc.id, self.id, self.kind, TS_MS),
            "auth": auth,
            "header": header(&auth),
        });
        if self.id != pc.id {
            out["pass_text"] = json!(pass_text(pc.id, self.id));
        }
        out
    }
}

fn header(auth: &impl serde::Serialize) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(auth).unwrap())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn text(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

/// Cabeceras que el servidor debe rechazar, y con qué motivo.
fn rejected(pc: &Device, phone: &Device, watcher: &Device) -> Vec<Value> {
    use DeviceKind::*;
    let other_pc = Device::new(4, Pc);
    let good = phone.auth(pc);
    let case = |name: &str, why: Why, auth: CloudAuth| json!({ "name": name, "why": why, "header": header(&auth) });
    vec![
        case("firmada para otro servidor", Why::Auth, phone.auth_with(pc, "otro.ejemplo.app", Phone, TS_MS)),
        case("servidor con mayúsculas", Why::Auth, phone.auth_with(pc, "Encuentro.ejemplo.app", Phone, TS_MS)),
        case("dice ser otro tipo de equipo", Why::Auth, CloudAuth { kind: Watcher, ..good.clone() }),
        case("dice ser el PC", Why::Auth, CloudAuth { kind: Pc, ..good.clone() }),
        case("otra hora que la firmada", Why::Auth, CloudAuth { ts_ms: TS_MS + 1, ..good.clone() }),
        case("la clave de otro equipo", Why::Auth, CloudAuth { pk: watcher.pk(), ..good.clone() }),
        case("el PC de otro grupo", Why::Auth, CloudAuth { pc: Some(other_pc.pk()), ..good.clone() }),
        case("sin decir de qué PC", Why::Auth, CloudAuth { pc: None, ..good.clone() }),
        case("se da el pase a sí mismo", Why::Auth, {
            let sig = phone.sign(&CloudAuth::signed_text(SERVER, phone.id, phone.id, Phone, TS_MS));
            let pass = phone.sign(&pass_text(phone.id, phone.id));
            CloudAuth { sig, pc: Some(phone.pk()), pass: Some(pass), ..good.clone() }
        }),
        case("otra versión", Why::Auth, CloudAuth { v: 3, ..good.clone() }),
        case("hora de hace 10 minutos y 1 ms", Why::Clock, phone.auth_with(pc, SERVER, Phone, TS_MS - MAX_CLOCK_SKEW_MS - 1)),
        case("sin pase", Why::Pass, CloudAuth { pass: None, ..good.clone() }),
        case("el pase de otro equipo", Why::Pass, CloudAuth { pass: watcher.auth(pc).pass, ..good.clone() }),
        case("el pase de otro PC", Why::Pass, CloudAuth { pass: phone.auth(&other_pc).pass, ..good }),
    ]
}

fn addresses() -> Vec<Value> {
    [
        "https://encuentro.ejemplo.app",
        " https://Encuentro.Ejemplo.app/ ",
        "https://encuentro.ejemplo.app:443",
        "https://encuentro.ejemplo.app:8443/",
        "wss://encuentro.ejemplo.app",
        "http://127.0.0.1:8787",
        "http://127.0.0.1:80",
        "http://[::1]:8787",
        "",
        "encuentro.ejemplo.app",
        "ftp://encuentro.ejemplo.app",
        "https://",
        "https:///ruta",
        "https://a b",
        "https://encuentro.ejemplo.app/ruta",
        "https://encuentro.ejemplo.app?a=1",
        "https://encuentro.ejemplo.app/#a",
        "https://usuario@encuentro.ejemplo.app",
    ]
    .into_iter()
    .map(|url| match CloudAddress::parse(url) {
        Some(at) => json!({ "url": url, "server": at.server(), "socket": at.socket() }),
        None => json!({ "url": url, "server": null }),
    })
    .collect()
}

fn main() {
    let pc = Device::new(1, DeviceKind::Pc);
    let phone = Device::new(2, DeviceKind::Phone);
    let watcher = Device::new(3, DeviceKind::Watcher);

    let mut ids: Vec<Value> = Vec::new();
    let mut push = |id: DeviceId| ids.push(json!({ "hex": hex(id.as_bytes()), "text": id.to_string() }));
    push(DeviceId([0; 16]));
    push(DeviceId([0xff; 16]));
    push(DeviceId(std::array::from_fn(|i| i as u8)));
    // Un solo bit encendido en cada posición: descubre cualquier desplazamiento.
    for bit in 0..128 {
        push(DeviceId((1u128 << bit).to_be_bytes()));
    }

    let candidates = [
        String::new(),
        "a".repeat(25),
        "a".repeat(27),
        "A".repeat(26),
        "b".repeat(26),
        format!("{}b", "a".repeat(25)),
        format!("{}c", "a".repeat(25)),
        format!("{}e", "a".repeat(25)),
        format!("{}7", "7".repeat(25)),
        format!("{}4", "7".repeat(25)),
        format!("{}1", "a".repeat(25)),
        format!("{}0", "a".repeat(25)),
        format!("{}=", "a".repeat(25)),
        format!("ñ{}", "a".repeat(24)),
        format!("{}\n", "a".repeat(25)),
        format!("{}\n", "a".repeat(26)),
    ];
    let parse: Vec<Value> =
        candidates.iter().map(|t| json!({ "text": t, "valid": t.parse::<DeviceId>().is_ok() })).collect();

    let reasons = [
        FarewellReason::Shutdown,
        FarewellReason::Restart,
        FarewellReason::Suspend,
        FarewellReason::ServiceStop,
    ];
    let gone = pc.sign(&gone_text(pc.id, phone.id, PAIR));
    let allow = |device: &Device| CloudUp::Allow {
        id: device.id,
        pk: device.pk(),
        kind: device.kind,
        pair: PAIR.into(),
    };
    let mut up = vec![
        text(&CloudUp::Send { to: phone.id, d: "abc-_9".into() }),
        text(&allow(&phone)),
        text(&allow(&watcher)),
        text(&CloudUp::Revoke { id: phone.id, pair: None, sig: None }),
        text(&CloudUp::Revoke { id: phone.id, pair: Some(PAIR.into()), sig: Some(gone.clone()) }),
        text(&CloudUp::Who),
        text(&CloudUp::Erase),
    ];
    up.extend(reasons.map(|reason| text(&CloudUp::Farewell { reason })));

    let member = |d: &Device, online, last_seen_ms, farewell| MemberPresence {
        id: d.id,
        kind: d.kind,
        online,
        last_seen_ms,
        farewell,
    };
    let codes = [
        CloudErrorCode::NotAllowed,
        CloudErrorCode::BadMessage,
        CloudErrorCode::TooLarge,
        CloudErrorCode::RateLimited,
        CloudErrorCode::Full,
    ];

    let out = json!({
        "auth_header": AUTH_HEADER,
        "time_header": TIME_HEADER,
        "why_header": WHY_HEADER,
        "ping_header": PING_HEADER,
        "ping": PING,
        "pong": PONG,
        "max_clock_skew_ms": MAX_CLOCK_SKEW_MS,
        "close": { "stale": CLOSE_STALE, "replaced": CLOSE_REPLACED, "revoked": CLOSE_REVOKED, "flood": CLOSE_FLOOD, "erased": CLOSE_ERASED },
        "ids": ids,
        "parse": parse,
        "server": SERVER,
        "now_ms": TS_MS,
        "devices": { "pc": pc.describe(&pc), "phone": phone.describe(&pc), "watcher": watcher.describe(&pc) },
        "rejected": rejected(&pc, &phone, &watcher),
        "addresses": addresses(),
        "gone": { "pair": PAIR, "text": gone_text(pc.id, phone.id, PAIR), "sig": gone },
        "up": up,
        "down": {
            "msg": text(&CloudDown::Msg { from: pc.id, d: "abc-_9".into() }),
            "offline": text(&CloudDown::Offline { id: phone.id }),
            "presence": text(&CloudDown::Presence { members: vec![
                member(&pc, false, 5, Some(FarewellReason::ServiceStop)),
                member(&phone, true, TS_MS, None),
            ] }),
            "errors": codes.map(|code| text(&CloudDown::Error { code })),
            "gone": text(&CloudDown::Gone { id: phone.id, pair: PAIR.into(), sig: gone.clone() }),
            "erased": text(&CloudDown::Erased),
        },
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
