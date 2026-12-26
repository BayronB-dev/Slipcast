//! Lo que hay que saber del H.264 que manda un celular para guardarlo en un archivo: sus unidades, sus cabeceras y su
//! tamaño. Se lee del propio cuadro porque el aviso de un giro viaja por otro camino y puede llegar después.

/// Más allá no hay pantalla: protege de un tamaño corrupto.
const MAX_SIDE: u32 = 8192;

const IDR: u8 = 5;
const SPS: u8 = 7;
const PPS: u8 = 8;
/// Separadores, finales y el relleno con el que algunos cumplen la tasa: en un archivo no pintan nada.
const USELESS: [u8; 4] = [9, 10, 11, 12];

/// Con lo que se abre un decodificador.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Headers {
    pub sps: Vec<u8>,
    pub pps: Vec<Vec<u8>>,
    pub format: Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub width: u16,
    pub height: u16,
    /// 1 es 4:2:0, lo de siempre.
    pub chroma: u8,
    /// Bits de más, sobre 8, en la luz y en el color.
    pub depth: (u8, u8),
}

/// Un cuadro como lo quiere un MP4: sin prefijos, con el largo delante de cada unidad.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    /// Un decodificador puede empezar aquí.
    pub key: bool,
    pub headers: Option<Headers>,
    pub data: Vec<u8>,
}

impl Picture {
    /// De uno en Annex B, con sus prefijos `00 00 01`. Las cabeceras hacen falta aparte, para el principio del archivo, y
    /// también se quedan donde están: si el celular las cambia sin cambiar de tamaño, cada clave sigue teniendo las suyas.
    pub fn read(frame: &[u8]) -> Self {
        let mut picture = Self { data: Vec::with_capacity(frame.len() + 8), ..Self::default() };
        let (mut sps, mut pps) = (None, Vec::new());
        for unit in units(frame) {
            let Some(kind) = unit.first().map(|first| first & 0x1F).filter(|kind| !USELESS.contains(kind))
            else {
                continue;
            };
            match kind {
                SPS => sps = Some(unit),
                PPS => pps.push(unit.to_vec()),
                IDR => picture.key = true,
                _ => {}
            }
            picture.data.extend((unit.len() as u32).to_be_bytes());
            picture.data.extend_from_slice(unit);
        }
        if let (Some(sps), false) = (sps, pps.is_empty()) {
            picture.headers = format(sps).map(|format| Headers { sps: sps.to_vec(), pps, format });
        }
        picture
    }
}

/// Las unidades de un cuadro, sin sus prefijos.
fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut start = next_prefix(data, 0).map(|at| at + 3);
    std::iter::from_fn(move || {
        let from = start?;
        let next = next_prefix(data, from);
        start = next.map(|at| at + 3);
        let unit = &data[from..next.unwrap_or(data.len())];
        // Los ceros finales son del prefijo siguiente.
        let len = unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
        Some(&unit[..len])
    })
}

/// Dónde está el siguiente `00 00 01`.
fn next_prefix(data: &[u8], mut at: usize) -> Option<usize> {
    while let Some(&[first, second, third]) = data.get(at..at + 3) {
        if (first, second, third) == (0, 0, 1) {
            return Some(at);
        }
        // Tras un byte mayor que 1 no puede haber prefijo hasta pasarlo entero.
        at += if third > 1 { 3 } else { 1 };
    }
    None
}

fn format(sps: &[u8]) -> Option<Format> {
    let mut bits = Bits::new(sps);
    let profile = bits.take(8)?;
    bits.take(16)?;
    bits.golomb()?;
    let (mut chroma, mut depth) = (1, (0, 0));
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        chroma = bits.golomb()?;
        if chroma == 3 {
            bits.take(1)?;
        }
        depth = (bits.golomb()?, bits.golomb()?);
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
    let side = |side: u32| (1..=MAX_SIDE).contains(&side).then_some(side as u16);
    let small = |value: u32, most: u32| (value <= most).then_some(value as u8);
    Some(Format {
        width: side(width)?,
        height: side(height)?,
        chroma: small(chroma, 3)?,
        depth: (small(depth.0, 6)?, small(depth.1, 6)?),
    })
}

/// Lector de bits que devuelve `None` al pasarse del final.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    /// Salta la cabecera de la unidad y quita los bytes 3 que evitan falsos prefijos.
    fn new(unit: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for byte in unit.iter().skip(1) {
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
mod tests {
    use super::*;

    /// Cabeceras de verdad, de un codificador de NVIDIA.
    const REAL: [(u16, u16, &str); 3] = [
        (1920, 1080, "67640032ac2b300f0044fcb80b5010101f00000303e80001d4c08f1c2a68"),
        (1366, 768, "6764002aac2b300ac0c3cde02d4040407c00000fa0000753023c70a9a0"),
        (1080, 608, "67640020ac2b3008809bcbe02d4040407c00000fa0000753023c70a9a0"),
    ];
    const PICTURE_SET: &[u8] = &[0x68, 0xEE, 0x3C, 0xB0];

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    fn joined(units: &[&[u8]]) -> Vec<u8> {
        units.iter().flat_map(|unit| [&[0, 0, 0, 1], *unit].concat()).collect()
    }

    #[test]
    fn lee_el_tamano_en_las_cabeceras() {
        for (width, height, sps) in REAL {
            let sps = hex(sps);
            let picture = Picture::read(&joined(&[&sps, PICTURE_SET, &[0x65, 1, 2, 3]]));
            assert_eq!(
                picture.data.len(),
                sps.len() + PICTURE_SET.len() + 4 + 3 * 4,
                "y siguen en el cuadro"
            );
            let headers = picture.headers.unwrap();
            assert_eq!((headers.format.width, headers.format.height), (width, height));
            assert_eq!((headers.format.chroma, headers.format.depth), (1, (0, 0)));
            assert_eq!((headers.sps, headers.pps), (sps, vec![PICTURE_SET.to_vec()]));
            assert!(picture.key);
        }
    }

    #[test]
    fn cada_unidad_queda_con_su_largo_y_sin_relleno() {
        let slice: &[u8] = &[0x41, 9, 0, 0, 3, 1, 8];
        let frame = [
            // Un separador, dos trozos de imagen con prefijos de los dos tipos, y relleno.
            &[0, 0, 0, 1, 9, 0xF0, 0, 0, 1][..],
            slice,
            &[0, 0, 0, 1],
            slice,
            &[0, 0, 0, 1, 12, 0xFF, 0xFF, 0x80],
        ]
        .concat();
        let one = [&[0, 0, 0, 7], slice].concat();
        let expected = Picture { key: false, headers: None, data: [&one[..], &one].concat() };
        assert_eq!(Picture::read(&frame), expected);
        assert_eq!(Picture::read(&[]), Picture::default());
        assert_eq!(Picture::read(&[7; 100]), Picture::default());
    }

    #[test]
    fn cabeceras_danadas_no_rompen_ni_dan_tamanos_absurdos() {
        for (.., sps) in REAL {
            let good = joined(&[&hex(sps), PICTURE_SET]);
            for at in 0..good.len() {
                for value in [0, 1, 3, 0x7F, 0xFF, good[at] ^ 0x10] {
                    let mut bad = good.clone();
                    bad[at] = value;
                    if let Some(Headers { format, .. }) = Picture::read(&bad).headers {
                        assert!(format.width as u32 <= MAX_SIDE && format.height as u32 <= MAX_SIDE);
                    }
                }
                let _ = Picture::read(&good[..at]);
            }
        }
    }
}
