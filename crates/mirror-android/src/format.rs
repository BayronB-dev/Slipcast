//! Lo que hay que saber de un cuadro clave para abrir un decodificador: tamaño y
//! cabeceras. Se lee del propio cuadro porque `StreamInfo` viaja por otro canal y
//! puede llegar después.

use mirror_proto::session::Codec;

/// Más allá no hay pantalla: protege de un tamaño corrupto.
const MAX_SIDE: u32 = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamFormat {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// `csd-0`, `csd-1`: las cabeceras tal como las pide MediaCodec, con su prefijo.
    pub headers: Vec<Vec<u8>>,
}

impl StreamFormat {
    /// `None` si el cuadro no trae cabeceras legibles.
    pub fn of_keyframe(codec: Codec, data: &[u8]) -> Option<Self> {
        let find = |kind: u8| nal_units(data).find(|unit| kind_of(codec, unit) == Some(kind));
        let ((width, height), headers) = match codec {
            Codec::H264 => {
                let (sps, pps) = (find(H264_SPS)?, find(H264_PPS)?);
                (h264_size(sps)?, vec![with_prefix(&[sps]), with_prefix(&[pps])])
            }
            Codec::Hevc => {
                let (vps, sps, pps) = (find(HEVC_VPS)?, find(HEVC_SPS)?, find(HEVC_PPS)?);
                (hevc_size(sps)?, vec![with_prefix(&[vps, sps, pps])])
            }
        };
        let valid = |side: u32| (1..=MAX_SIDE).contains(&side);
        (valid(width) && valid(height)).then_some(Self { codec, width, height, headers })
    }

    /// Si un decodificador abierto para `self` sirve también para `other`.
    pub fn accepts(&self, other: &Self) -> bool {
        (self.codec, self.width, self.height) == (other.codec, other.width, other.height)
    }
}

pub const H264_SPS: u8 = 7;
const H264_PPS: u8 = 8;
const HEVC_VPS: u8 = 32;
pub const HEVC_SPS: u8 = 33;
const HEVC_PPS: u8 = 34;

/// Si el cuadro ya trae sus cabeceras delante.
pub fn has_headers(codec: Codec, data: &[u8]) -> bool {
    let sps = match codec {
        Codec::H264 => H264_SPS,
        Codec::Hevc => HEVC_SPS,
    };
    // Van siempre al principio: no hace falta recorrer el cuadro entero.
    nal_units(&data[..data.len().min(512)]).any(|unit| kind_of(codec, unit) == Some(sps))
}

fn kind_of(codec: Codec, unit: &[u8]) -> Option<u8> {
    let first = *unit.first()?;
    Some(match codec {
        Codec::H264 => first & 0x1F,
        Codec::Hevc => first >> 1 & 0x3F,
    })
}

fn with_prefix(units: &[&[u8]]) -> Vec<u8> {
    units.iter().flat_map(|unit| [&[0, 0, 0, 1], *unit].concat()).collect()
}

/// Unidades de un flujo Annex B, sin sus prefijos `00 00 01`.
fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let next_start = |from: usize| {
        let tail = data.get(from..)?;
        tail.windows(3).position(|w| w == [0, 0, 1]).map(|at| from + at)
    };
    let mut start = next_start(0).map(|at| at + 3);
    std::iter::from_fn(move || {
        let from = start?;
        let next = next_start(from);
        start = next.map(|at| at + 3);
        let unit = &data[from..next.unwrap_or(data.len())];
        // Los ceros finales son relleno o parte del prefijo siguiente.
        let len = unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        Some(&unit[..len])
    })
}

fn h264_size(sps: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(sps, 1);
    let profile = bits.take(8)?;
    bits.take(16)?;
    bits.golomb()?;
    let mut chroma = 1;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        chroma = bits.golomb()?;
        if chroma == 3 {
            bits.take(1)?;
        }
        bits.golomb()?;
        bits.golomb()?;
        bits.take(1)?;
        if bits.take(1)? == 1 {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if bits.take(1)? == 1 {
                    bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.golomb()?;
    match bits.golomb()? {
        0 => _ = bits.golomb()?,
        1 => {
            bits.take(1)?;
            bits.golomb()?;
            bits.golomb()?;
            for _ in 0..bits.golomb()?.min(255) {
                bits.golomb()?;
            }
        }
        _ => {}
    }
    bits.golomb()?;
    bits.take(1)?;
    let columns = bits.golomb()?.checked_add(1)?;
    let rows = bits.golomb()?.checked_add(1)?;
    let progressive = bits.take(1)?;
    if progressive == 0 {
        bits.take(1)?;
    }
    bits.take(1)?;
    let (unit_x, unit_y) = if chroma == 1 { (2, 2) } else { (if chroma == 2 { 2 } else { 1 }, 1) };
    let crop = bits.crop(unit_x, unit_y * (2 - progressive))?;
    let width = columns.checked_mul(16)?.checked_sub(crop.0)?;
    let height = rows.checked_mul(16 * (2 - progressive))?.checked_sub(crop.1)?;
    Some((width, height))
}

fn hevc_size(sps: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(sps, 2);
    bits.take(4)?;
    let layers = bits.take(3)?;
    bits.take(1)?;
    // Perfil y nivel generales: 96 bits.
    bits.skip(96)?;
    let present = (0..layers).map(|_| Some((bits.take(1)?, bits.take(1)?))).collect::<Option<Vec<_>>>()?;
    if layers > 0 {
        bits.skip(2 * (8 - layers))?;
    }
    for (profile, level) in present {
        bits.skip(88 * profile + 8 * level)?;
    }
    bits.golomb()?;
    let chroma = bits.golomb()?;
    if chroma == 3 {
        bits.take(1)?;
    }
    let (width, height) = (bits.golomb()?, bits.golomb()?);
    let crop = bits.crop(if matches!(chroma, 1 | 2) { 2 } else { 1 }, if chroma == 1 { 2 } else { 1 })?;
    Some((width.checked_sub(crop.0)?, height.checked_sub(crop.1)?))
}

/// Lector de bits que devuelve `None` al pasarse del final.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    /// Salta la cabecera de la unidad y quita los bytes 3 que evitan falsos prefijos.
    fn new(unit: &[u8], header: usize) -> Self {
        let mut bytes = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for byte in unit.iter().skip(header) {
            if zeros >= 2 && *byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if *byte == 0 { zeros + 1 } else { 0 };
            bytes.push(*byte);
        }
        Self { bytes, at: 0 }
    }

    /// Hasta 32 bits.
    fn take(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.at / 8)?;
            value = value << 1 | (byte >> (7 - self.at % 8) & 1) as u32;
            self.at += 1;
        }
        Some(value)
    }

    fn skip(&mut self, count: u32) -> Option<()> {
        self.at += count as usize;
        (self.at <= self.bytes.len() * 8).then_some(())
    }

    /// Entero de Exp-Golomb sin signo. Uno con signo ocupa lo mismo.
    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.take(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1) as u32 + self.take(zeros)?)
    }

    fn skip_scaling_list(&mut self, len: u32) -> Option<()> {
        let (mut last, mut next) = (8i64, 8i64);
        for _ in 0..len {
            if next != 0 {
                let code = self.golomb()? as i64;
                let delta = if code % 2 == 0 { -(code / 2) } else { (code + 1) / 2 };
                next = (last + delta).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
    }

    /// Recorte en píxeles: lo que sobra a lo ancho y a lo alto.
    fn crop(&mut self, unit_x: u32, unit_y: u32) -> Option<(u32, u32)> {
        if self.take(1)? == 0 {
            return Some((0, 0));
        }
        let (left, right) = (self.golomb()?, self.golomb()?);
        let (top, bottom) = (self.golomb()?, self.golomb()?);
        Some((left.checked_add(right)?.checked_mul(unit_x)?, top.checked_add(bottom)?.checked_mul(unit_y)?))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Cabeceras de verdad, sacadas del codificador del PC (RTX 5060 Ti).
    pub const NVENC: [(Codec, u32, u32, &[&str]); 6] = [
        (Codec::H264, 1920, 1080, &["67640032ac2b300f0044fcb80b5010101f00000303e80001d4c08f1c2a68", "68ee3cb0"]),
        (Codec::H264, 1366, 768, &["6764002aac2b300ac0c3cde02d4040407c00000fa0000753023c70a9a0", "68ee3cb0"]),
        (Codec::H264, 1080, 608, &["67640020ac2b3008809bcbe02d4040407c00000fa0000753023c70a9a0", "68ee3cb0"]),
        (Codec::Hevc, 1920, 1080, &[
            "40010c01ffff01600000030090000003000003007b9b0240",
            "42010101600000030090000003000003007ba003c0801107cb966d29084646f543016a020203c2000003000200000300785f49",
            "4401c1f7c0cc90",
        ]),
        (Codec::Hevc, 1366, 768, &[
            "40010c01ffff2160000003009000000300000300789b0240",
            "420101216000000300900000030000030078a002b080301cde59b4a421191bd50c05a808080f08000003000800000301e17d24",
            "4401c1f7c0cc90",
        ]),
        (Codec::Hevc, 1080, 608, &[
            "40010c01ffff2160000003009000000300000300789b0240",
            "420101216000000300900000030000030078a0022080261cbe59b4a421191bd50c05a808080f08000003000800000301e17d24",
            "4401c1f7c0cc90",
        ]),
    ];

    pub fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// Cuadro clave con esas cabeceras y `len` bytes de imagen inventada.
    pub fn keyframe(sample: usize, len: usize) -> Vec<u8> {
        let (codec, .., units) = NVENC[sample];
        let slice: u8 = if codec == Codec::H264 { 0x65 } else { 0x26 };
        let mut data: Vec<u8> = units.iter().flat_map(|u| [vec![0, 0, 0, 1], hex(u)].concat()).collect();
        data.extend([0, 0, 1, slice]);
        data.extend((0..len).map(|i| (i % 251) as u8 | 1));
        data
    }

    #[test]
    fn lee_las_cabeceras_del_codificador_del_pc() {
        for (i, (codec, width, height, units)) in NVENC.into_iter().enumerate() {
            let data = keyframe(i, 5_000);
            let format = StreamFormat::of_keyframe(codec, &data).unwrap();
            assert_eq!((format.width, format.height), (width, height), "{codec:?}");
            let expected: Vec<Vec<u8>> = units.iter().map(|u| [vec![0, 0, 0, 1], hex(u)].concat()).collect();
            match codec {
                Codec::H264 => assert_eq!(format.headers, expected),
                Codec::Hevc => assert_eq!(format.headers, [expected.concat()]),
            }
            assert!(has_headers(codec, &data));
        }
    }

    #[test]
    fn un_cuadro_sin_cabeceras_no_sirve_para_empezar() {
        let slice = [0, 0, 0, 1, 0x65, 0xB8, 0x04, 0x11];
        assert_eq!(StreamFormat::of_keyframe(Codec::H264, &slice), None);
        assert!(!has_headers(Codec::H264, &slice));
        assert!(!has_headers(Codec::H264, &[]));
    }

    #[test]
    fn cabeceras_danadas_no_rompen_ni_dan_tamanos_absurdos() {
        for (i, (codec, ..)) in NVENC.into_iter().enumerate() {
            let good = keyframe(i, 0);
            for at in 0..good.len() {
                for value in [0, 1, 3, 0x7F, 0xFF, good[at] ^ 0x10] {
                    let mut bad = good.clone();
                    bad[at] = value;
                    if let Some(format) = StreamFormat::of_keyframe(codec, &bad) {
                        assert!(format.width <= MAX_SIDE && format.height <= MAX_SIDE);
                    }
                }
                let _ = StreamFormat::of_keyframe(codec, &good[..at]);
            }
        }
    }
}
