//! Contratos de Slipcast.
//!
//! Todo lo que viaja entre equipos o entre procesos se define aquí y solo aquí.
//! Reglas para cambiar estos tipos:
//! - El formato binario es `postcard`, que identifica las variantes por su
//!   posición: las variantes y los campos nuevos se añaden SIEMPRE al final.
//! - Un cambio incompatible obliga a subir [`PROTOCOL_VERSION`]. Una variante nueva no lo es:
//!   quien no la conoce la descarta como si no hubiera llegado, y quien la envía debe contar
//!   con eso. Un campo nuevo en un mensaje que ya existía, sí.

pub mod cloud;
pub mod ids;
pub mod ipc;
pub mod language;
pub mod pairing;
pub mod report;
pub mod session;
pub mod signal;
pub mod video;

pub use ids::{DeviceId, DeviceKind};
pub use language::Language;

/// Versión del protocolo entre equipos. La 2 añadió `SessionOffer::asked`.
pub const PROTOCOL_VERSION: u8 = 2;
/// Puerto UDP en el que escucha el PC, si no lo tiene otro programa.
pub const PC_PORT: u16 = PC_PORTS[0];
/// Los que prueba el PC, por orden, antes de quedarse con uno cualquiera. El celular pregunta a todos. Van de
/// dos en dos para no pisar [`PHONE_PORT`].
pub const PC_PORTS: [u16; 5] = [47820, 47822, 47824, 47826, 47828];
/// Puerto UDP en el que escucha el celular (llamadas del PC en la red local).
pub const PHONE_PORT: u16 = 47821;

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("mensaje mal formado: {0}")]
    Malformed(#[from] postcard::Error),
    #[error("mensaje con bytes sobrantes")]
    TrailingBytes,
}

/// Serializa con el formato binario común.
pub fn encode<T: serde::Serialize>(value: &T) -> Vec<u8> {
    // Solo falla si el tipo no es serializable, lo que sería un error de programación.
    postcard::to_stdvec(value).expect("tipo del protocolo no serializable")
}

/// Lee un mensaje completo; rechaza los que traen bytes de más.
pub fn decode<'a, T: serde::Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, CodecError> {
    let (value, rest) = postcard::take_from_bytes(bytes)?;
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(CodecError::TrailingBytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El de siempre va el primero: es el que conocen los códigos, el instalador y los celulares ya unidos.
    #[test]
    fn el_puerto_de_siempre_va_primero_y_ninguno_es_el_del_celular() {
        assert_eq!((PC_PORT, PC_PORTS[0]), (47820, 47820));
        assert!(PC_PORTS.is_sorted() && !PC_PORTS.contains(&PHONE_PORT));
    }
}
