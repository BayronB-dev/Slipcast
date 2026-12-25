//! Lo justo de STUN (RFC 8489) para saber con qué dirección nos ve internet:
//! una petición Binding y la lectura de su respuesta.

use std::net::{IpAddr, SocketAddr};

const BINDING_REQUEST: [u8; 2] = [0x00, 0x01];
const BINDING_SUCCESS: [u8; 2] = [0x01, 0x01];
const MAGIC_COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const MAPPED_ADDRESS: u16 = 0x0001;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// `tx` debe ser aleatorio en cada petición: es lo único que impide que otro
/// falsifique la respuesta.
pub fn binding_request(tx: &[u8; 12]) -> [u8; 20] {
    let mut packet = [0u8; 20];
    packet[..2].copy_from_slice(&BINDING_REQUEST);
    packet[4..8].copy_from_slice(&MAGIC_COOKIE);
    packet[8..].copy_from_slice(tx);
    packet
}

/// Dirección reflejada, o `None` si el paquete no es la respuesta a `tx`.
pub fn parse_binding_response(packet: &[u8], tx: &[u8; 12]) -> Option<SocketAddr> {
    let (header, mut attributes) = packet.split_first_chunk::<20>()?;
    let expected = attributes.len() == u16::from_be_bytes([header[2], header[3]]) as usize
        && header[..2] == BINDING_SUCCESS
        && header[4..8] == MAGIC_COOKIE
        && header[8..] == *tx;
    if !expected {
        return None;
    }
    let mut mask = [0u8; 16];
    mask.copy_from_slice(&header[4..]);

    let mut plain = None;
    while let Some((&[t0, t1, l0, l1], rest)) = attributes.split_first_chunk() {
        let len = u16::from_be_bytes([l0, l1]) as usize;
        let value = rest.get(..len)?;
        match u16::from_be_bytes([t0, t1]) {
            XOR_MAPPED_ADDRESS => return read_address(value, &mask),
            // Solo la usan servidores antiguos, y algunos routers la reescriben.
            MAPPED_ADDRESS => plain = read_address(value, &[0; 16]),
            _ => {}
        }
        attributes = rest.get(len.next_multiple_of(4)..)?;
    }
    plain
}

fn read_address(value: &[u8], mask: &[u8; 16]) -> Option<SocketAddr> {
    let (&[_, family, p0, p1], ip) = value.split_first_chunk()?;
    let port = u16::from_be_bytes([p0 ^ mask[0], p1 ^ mask[1]]);
    let ip: IpAddr = match family {
        1 => unmask(<[u8; 4]>::try_from(ip).ok()?, mask).into(),
        2 => unmask(<[u8; 16]>::try_from(ip).ok()?, mask).into(),
        _ => return None,
    };
    (port != 0 && !ip.is_unspecified()).then_some(SocketAddr::new(ip, port))
}

fn unmask<const N: usize>(mut bytes: [u8; N], mask: &[u8; 16]) -> [u8; N] {
    bytes.iter_mut().zip(mask).for_each(|(b, m)| *b ^= m);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Transacción de los ejemplos de RFC 5769.
    const TX: [u8; 12] = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];

    /// RFC 5769, 2.2: respuesta IPv4 con SOFTWARE (11 bytes y uno de relleno) delante.
    #[rustfmt::skip]
    const RESPONSE_V4: [u8; 80] = [
        0x01, 0x01, 0x00, 0x3c, 0x21, 0x12, 0xa4, 0x42, 0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86,
        0xfa, 0x87, 0xdf, 0xae, 0x80, 0x22, 0x00, 0x0b, 0x74, 0x65, 0x73, 0x74, 0x20, 0x76, 0x65, 0x63,
        0x74, 0x6f, 0x72, 0x20, 0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43,
        0x00, 0x08, 0x00, 0x14, 0x2b, 0x91, 0xf5, 0x99, 0xfd, 0x9e, 0x90, 0xc3, 0x8c, 0x74, 0x89, 0xf9,
        0x2a, 0xf9, 0xba, 0x53, 0xf0, 0x6b, 0xe7, 0xd7, 0x80, 0x28, 0x00, 0x04, 0xc0, 0x7d, 0x4c, 0x96,
    ];

    /// RFC 5769, 2.3: la misma respuesta con dirección IPv6.
    #[rustfmt::skip]
    const RESPONSE_V6: [u8; 92] = [
        0x01, 0x01, 0x00, 0x48, 0x21, 0x12, 0xa4, 0x42, 0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86,
        0xfa, 0x87, 0xdf, 0xae, 0x80, 0x22, 0x00, 0x0b, 0x74, 0x65, 0x73, 0x74, 0x20, 0x76, 0x65, 0x63,
        0x74, 0x6f, 0x72, 0x20, 0x00, 0x20, 0x00, 0x14, 0x00, 0x02, 0xa1, 0x47, 0x01, 0x13, 0xa9, 0xfa,
        0xa5, 0xd3, 0xf1, 0x79, 0xbc, 0x25, 0xf4, 0xb5, 0xbe, 0xd2, 0xb9, 0xd9, 0x00, 0x08, 0x00, 0x14,
        0xa3, 0x82, 0x95, 0x4e, 0x4b, 0xe6, 0x7b, 0xf1, 0x17, 0x84, 0xc9, 0x7c, 0x82, 0x92, 0xc2, 0x75,
        0xbf, 0xe3, 0xed, 0x41, 0x80, 0x28, 0x00, 0x04, 0xc8, 0xfb, 0x0b, 0x4c,
    ];

    /// Respuesta de éxito a `TX` con los atributos indicados.
    fn response(attributes: &[u8]) -> Vec<u8> {
        let mut packet = vec![0x01, 0x01];
        packet.extend_from_slice(&(attributes.len() as u16).to_be_bytes());
        packet.extend_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
        packet.extend_from_slice(&TX);
        packet.extend_from_slice(attributes);
        packet
    }

    #[test]
    fn la_peticion_es_una_cabecera_sin_atributos() {
        let request = binding_request(&TX);
        assert_eq!(request[..8], [0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        assert_eq!(request[8..], TX);
    }

    #[test]
    fn stun_ipv4() {
        assert_eq!(parse_binding_response(&RESPONSE_V4, &TX), Some("192.0.2.1:32853".parse().unwrap()));
    }

    #[test]
    fn stun_ipv6() {
        let expected = "[2001:db8:1234:5678:11:2233:4455:6677]:32853".parse().unwrap();
        assert_eq!(parse_binding_response(&RESPONSE_V6, &TX), Some(expected));
    }

    #[test]
    fn stun_otra_transaccion_se_ignora() {
        let mut other = TX;
        other[11] ^= 1;
        assert_eq!(parse_binding_response(&RESPONSE_V4, &other), None);
    }

    #[test]
    fn acepta_servidores_antiguos_que_no_disfrazan_la_direccion() {
        let mapped = [0, 1, 0, 8, 0, 1, 0x80, 0x55, 192, 0, 2, 1];
        assert_eq!(parse_binding_response(&response(&mapped), &TX), Some("192.0.2.1:32853".parse().unwrap()));
        // Si vienen las dos, manda la disfrazada: algunos routers reescriben la otra.
        let both = [&[0, 1, 0, 8, 0, 1, 0x80, 0x55, 10, 0, 0, 1][..], &RESPONSE_V4[36..48]].concat();
        assert_eq!(parse_binding_response(&response(&both), &TX), Some("192.0.2.1:32853".parse().unwrap()));
    }

    #[test]
    fn solo_vale_una_respuesta_de_exito_y_coherente() {
        let with = |index: usize, value: u8| {
            let mut packet = RESPONSE_V4;
            packet[index] = value;
            parse_binding_response(&packet, &TX)
        };
        assert_eq!(with(0, 0x00), None, "una petición no es una respuesta");
        assert_eq!(with(1, 0x11), None, "respuesta de error");
        assert_eq!(with(4, 0x20), None, "sin la marca de STUN");
        assert_eq!(with(3, 0x3d), None, "longitud que no es múltiplo de 4");
        assert_eq!(with(3, 0x40), None, "dice medir más de lo que mide");
        assert_eq!(with(41, 0x03), None, "familia de direcciones desconocida");
        assert_eq!(with(41, 0x02), None, "IPv6 en un atributo de 8 bytes");
        assert_eq!(parse_binding_response(&response(&[]), &TX), None, "sin dirección");
    }

    #[test]
    fn paquetes_recortados_o_basura_no_entran_en_panico() {
        for packet in [&RESPONSE_V4[..], &RESPONSE_V6[..]] {
            for len in 0..packet.len() {
                assert_eq!(parse_binding_response(&packet[..len], &TX), None, "{len} bytes");
            }
        }
        for len in 0..200 {
            let mut junk = crate::crypto::random::<200>();
            let _ = parse_binding_response(&junk[..len], &TX);
            // Cabecera válida y atributos al azar: recorre también los valores.
            let whole = len & !3;
            junk[20..].iter_mut().for_each(|b| *b &= 0x2f);
            let _ = parse_binding_response(&response(&junk[..whole]), &TX);
        }
    }
}
