//! Los equipos se actualizan de uno en uno. Lo que escribe una versión entregada se tiene que leer igual, y lo que
//! ella conoce se tiene que seguir escribiendo byte por byte como entonces.
//!
//! En `muestras/<versión>.txt` hay un mensaje de cada clase: su tipo, cómo viaja y qué dice, en JSON. Los de la
//! nube solo existen en JSON. Al entregar una versión se copia el archivo de la anterior con su número, se le añaden
//! los mensajes nuevos con «?» en lugar de los bytes y se cambia [`FILE`]. Los bytes los pone el código de esa versión:
//!
//! ```bash
//! bash scripts/turno.sh cargo cargo test -p mirror-proto --test version_anterior -- --ignored
//! ```
//!
//! Si algo cambia antes de entregarla, basta con poner «?» en lo que cambie y repetirlo. Después, ya no se toca.

use mirror_proto::cloud::{CloudAuth, CloudDown, CloudUp};
use mirror_proto::pairing::{Accept, Ask, Here, PcProof, PhoneProof, Refusal, Seek, Wrong};
use mirror_proto::session::{BulkMsg, CtlMsg, RtMsg};
use mirror_proto::signal::{Signal, SignalBody};
use mirror_proto::CodecError;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/muestras/0.5.0.txt");

/// La misma función para el tipo que nombra una línea.
macro_rules! for_type {
    ($name:expr, $act:ident($($given:expr),*)) => {
        for_type!(@ $name, $act($($given),*), Signal CtlMsg BulkMsg RtMsg Seek Here Ask PcProof PhoneProof Accept
            Refusal Wrong CloudAuth CloudUp CloudDown)
    };
    (@ $name:expr, $act:ident $given:tt, $($kind:ident)*) => {
        match $name {
            $(stringify!($kind) => $act::<$kind> $given,)*
            other => panic!("tipo desconocido: {other}"),
        }
    };
}

fn samples() -> Vec<[String; 3]> {
    let split = |line: &str| {
        let fields: Vec<String> = line.splitn(3, ' ').map(Into::into).collect();
        fields.try_into().unwrap_or_else(|_| panic!("línea incompleta: {line}"))
    };
    std::fs::read_to_string(FILE).unwrap().lines().map(split).collect()
}

fn read<T: DeserializeOwned>(json: &str) -> T {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"))
}

fn to_bytes(hex: &str) -> Vec<u8> {
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).expect("falta escribir sus bytes");
    (0..hex.len()).step_by(2).map(byte).collect()
}

fn check<T: Serialize + DeserializeOwned>(binary: &str, json: &str) {
    if binary == "-" {
        return assert_eq!(serde_json::to_string(&read::<T>(json)).unwrap(), json);
    }
    let bytes = to_bytes(binary);
    let read: T = mirror_proto::decode(&bytes).unwrap_or_else(|e| panic!("{json}: {e}"));
    assert_eq!(serde_json::to_value(&read).unwrap(), serde_json::from_str::<Value>(json).unwrap());
    assert_eq!(mirror_proto::encode(&read), bytes, "{json}");
}

#[test]
fn lo_de_la_version_anterior_se_lee_y_se_escribe_igual() {
    let samples = samples();
    samples.iter().for_each(|[name, binary, json]| for_type!(&name[..], check(binary, json)));
    assert_eq!(
        samples.len(),
        90,
        "21 señales, 19 órdenes, 11 de archivos, 10 rápidos, 10 de unirse y 19 de la nube"
    );
}

fn write<T: Serialize + DeserializeOwned>(json: &str) -> String {
    mirror_proto::encode(&read::<T>(json)).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Si hay un mensaje de cada clase: van por su número, y el siguiente ya no existe.
fn check_numbers<T: DeserializeOwned>(samples: &[[String; 3]], name: &str, skipped: usize) {
    let same = samples.iter().filter(|[other, ..]| other == name);
    let found: Vec<u8> = same.map(|[_, binary, _]| to_bytes(binary)[skipped]).collect();
    let numbers: Vec<u8> = (0..found.len() as u8).collect();
    assert_eq!(found, numbers, "{name}");
    let next = mirror_proto::decode::<T>(&[found.len() as u8]);
    let unknown = matches!(next, Err(CodecError::Malformed(postcard::Error::SerdeDeCustom)));
    assert!(unknown, "falta un mensaje de {name}");
}

#[test]
#[ignore = "escribe los bytes que falten en las muestras"]
fn escribe_lo_que_falte_en_las_muestras() {
    let mut samples = samples();
    for [name, binary, json] in samples.iter_mut().filter(|[_, binary, _]| binary == "?") {
        *binary = for_type!(&name[..], write(json));
    }
    let text: String = samples.iter().map(|fields| fields.join(" ") + "\n").collect();
    std::fs::write(FILE, text).unwrap();
    // Delante de lo que dice una señal van su hora y su número.
    let header = mirror_proto::encode(&(1_798_000_000_123u64, 300u64)).len();
    check_numbers::<SignalBody>(&samples, "Signal", header);
    check_numbers::<CtlMsg>(&samples, "CtlMsg", 0);
    check_numbers::<BulkMsg>(&samples, "BulkMsg", 0);
    check_numbers::<RtMsg>(&samples, "RtMsg", 0);
    check_numbers::<Refusal>(&samples, "Refusal", 0);
}
