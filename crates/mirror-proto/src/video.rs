//! Formato propio de los paquetes de video dentro de RTP.
//!
//! Cada cuadro codificado se parte en trozos de tamaño casi igual. Cada trozo
//! lleva esta cabecera fija de 20 bytes (enteros en little endian), de modo que
//! el receptor conoce el tamaño del cuadro con solo recibir uno.

use crate::session::{Codec, StreamKind};

pub const CHUNK_HEADER_LEN: usize = 20;
/// Datos de video por paquete: con cabeceras RTP, SRTP, UDP e IPv6 queda por
/// debajo de 1280 bytes, que atraviesa cualquier red.
pub const CHUNK_PAYLOAD_LEN: usize = 1120;

pub const FLAG_KEYFRAME: u8 = 1 << 0;
/// El cuadro solo depende de cuadros anteriores a la pérdida notificada.
pub const FLAG_RECOVERY: u8 = 1 << 1;
/// Trozo de corrección de errores, no de datos.
pub const FLAG_FEC: u8 = 1 << 2;
/// En un cuadro con [`FLAG_RECOVERY`], los 5 bits altos de `flags` valen `n`: solo
/// depende de cuadros anteriores a `frame_id - n`. A quien le falte alguno de esos
/// no le sirve.
pub const RECOVERY_REACH_SHIFT: u32 = 3;
pub const MAX_RECOVERY_REACH: u32 = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkHeader {
    pub flags: u8,
    pub stream: StreamKind,
    pub codec: Codec,
    /// Trozos de corrección que acompañan al cuadro (0 = ninguno).
    pub fec_count: u8,
    pub frame_id: u32,
    /// Reloj monótono del emisor en microsegundos, 32 bits bajos.
    pub capture_us: u32,
    pub index: u16,
    pub count: u16,
    pub frame_len: u32,
}

impl ChunkHeader {
    pub fn write(&self, out: &mut [u8; CHUNK_HEADER_LEN]) {
        out[0] = self.flags;
        out[1] = self.stream as u8;
        out[2] = self.codec as u8;
        out[3] = self.fec_count;
        out[4..8].copy_from_slice(&self.frame_id.to_le_bytes());
        out[8..12].copy_from_slice(&self.capture_us.to_le_bytes());
        out[12..14].copy_from_slice(&self.index.to_le_bytes());
        out[14..16].copy_from_slice(&self.count.to_le_bytes());
        out[16..20].copy_from_slice(&self.frame_len.to_le_bytes());
    }

    /// Devuelve la cabecera y los datos, o `None` si el paquete no es coherente.
    pub fn read(packet: &[u8]) -> Option<(Self, &[u8])> {
        if packet.len() <= CHUNK_HEADER_LEN {
            return None;
        }
        let (h, data) = packet.split_at(CHUNK_HEADER_LEN);
        let u16_at = |i: usize| u16::from_le_bytes([h[i], h[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let header = Self {
            flags: h[0],
            stream: StreamKind::from_u8(h[1])?,
            codec: Codec::from_u8(h[2])?,
            fec_count: h[3],
            frame_id: u32_at(4),
            capture_us: u32_at(8),
            index: u16_at(12),
            count: u16_at(14),
            frame_len: u32_at(16),
        };
        let total = header.count as u32 + header.fec_count as u32;
        let coherent = header.count > 0
            && (header.index as u32) < total
            && header.frame_len > 0
            && header.frame_len as usize <= header.count as usize * CHUNK_PAYLOAD_LEN
            && data.len() <= CHUNK_PAYLOAD_LEN;
        coherent.then_some((header, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> ChunkHeader {
        ChunkHeader {
            flags: FLAG_KEYFRAME,
            stream: StreamKind::PcScreen,
            codec: Codec::H264,
            fec_count: 0,
            frame_id: 0xDEAD_BEEF,
            capture_us: 123_456_789,
            index: 2,
            count: 3,
            frame_len: 2500,
        }
    }

    fn packet(h: ChunkHeader, data: usize) -> Vec<u8> {
        let mut head = [0u8; CHUNK_HEADER_LEN];
        h.write(&mut head);
        head.into_iter().chain(std::iter::repeat_n(7u8, data)).collect()
    }

    #[test]
    fn cabecera_ida_y_vuelta() {
        let bytes = packet(header(), 260);
        let (read, data) = ChunkHeader::read(&bytes).unwrap();
        assert_eq!(read, header());
        assert_eq!(data.len(), 260);
    }

    #[test]
    fn descarta_paquetes_incoherentes() {
        assert!(ChunkHeader::read(&[]).is_none());
        assert!(ChunkHeader::read(&packet(header(), 0)).is_none(), "sin datos");
        assert!(ChunkHeader::read(&packet(ChunkHeader { index: 3, ..header() }, 9)).is_none());
        assert!(ChunkHeader::read(&packet(ChunkHeader { count: 0, index: 0, ..header() }, 9)).is_none());
        assert!(ChunkHeader::read(&packet(ChunkHeader { frame_len: u32::MAX, ..header() }, 9)).is_none());
        let mut bytes = packet(header(), 9);
        bytes[2] = 99;
        assert!(ChunkHeader::read(&bytes).is_none(), "códec desconocido");
    }
}
