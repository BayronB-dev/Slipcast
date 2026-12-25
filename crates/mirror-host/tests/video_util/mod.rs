//! Utilidades de prueba: imágenes en memoria y lectura de texturas.
#![allow(dead_code)]

use mirror_host::agent::video::gpu::Gpu;
use mirror_host::agent::video::screens::Layout;
use openh264::formats::YUVSource;
use std::ops::Deref;
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::Win32::Graphics::Direct3D11::*;

/// Las pruebas con GPU van de una en una: el equipo tiene poca memoria.
static TURN: Mutex<()> = Mutex::new(());

pub struct TestGpu {
    gpu: Gpu,
    _turn: MutexGuard<'static, ()>,
}

impl Deref for TestGpu {
    type Target = Gpu;

    fn deref(&self) -> &Gpu {
        &self.gpu
    }
}

pub fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn gpu() -> TestGpu {
    let turn = turn();
    TestGpu { gpu: open_gpu(), _turn: turn }
}

/// La tarjeta de la pantalla principal.
pub fn open_gpu() -> Gpu {
    Gpu::open_on(Layout::read().unwrap().place(0).unwrap()).unwrap()
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// 0xRRGGBB, por filas.
    pub pixels: Vec<u32>,
}

impl Picture {
    pub fn draw(width: u32, height: u32, color: impl Fn(u32, u32) -> u32) -> Self {
        let color = &color;
        let pixels = (0..height).flat_map(|y| (0..width).map(move |x| color(x, y))).collect();
        Self { width, height, pixels }
    }
}

pub struct Nv12 {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
    /// Cb y Cr alternados.
    pub chroma: Vec<u8>,
}

impl Nv12 {
    /// Luma del píxel y color de su bloque de 2x2.
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let block = (y / 2 * self.width + x / 2 * 2) as usize;
        [self.luma[(y * self.width + x) as usize], self.chroma[block], self.chroma[block + 1]]
    }
}

impl Nv12 {
    /// Relación señal a ruido con las tres componentes, como las pesa un 4:2:0.
    pub fn psnr(&self, other: &Self) -> f64 {
        assert_eq!((self.width, self.height), (other.width, other.height));
        let ours = self.luma.iter().chain(&self.chroma);
        let theirs = other.luma.iter().chain(&other.chroma);
        let error: u64 = ours.zip(theirs).map(|(a, b)| (a.abs_diff(*b) as u64).pow(2)).sum();
        let mean = error as f64 / (self.luma.len() + self.chroma.len()) as f64;
        if mean == 0.0 {
            99.0
        } else {
            10.0 * (255.0 * 255.0 / mean).log10()
        }
    }
}

pub struct Decoder(openh264::decoder::Decoder);

impl Decoder {
    pub fn new() -> Self {
        Self(openh264::decoder::Decoder::new().unwrap())
    }

    pub fn decode(&mut self, data: &[u8]) -> Option<Nv12> {
        let picture = self.0.decode(&allow_gaps(data)).ok()??;
        let (width, height) = picture.dimensions();
        let (y_stride, u_stride, v_stride) = picture.strides();
        let plane = |data: &[u8], stride: usize, w: usize, h: usize| -> Vec<u8> {
            (0..h).flat_map(|row| data[row * stride..][..w].to_vec()).collect()
        };
        let u = plane(picture.u(), u_stride, width / 2, height / 2);
        let v = plane(picture.v(), v_stride, width / 2, height / 2);
        Some(Nv12 {
            width: width as u32,
            height: height as u32,
            luma: plane(picture.y(), y_stride, width, height),
            chroma: u.into_iter().zip(v).flat_map(|(u, v)| [u, v]).collect(),
        })
    }
}

/// Activa `gaps_in_frame_num_value_allowed_flag`: sin él, openh264 rechaza lo que
/// sigue a una pérdida aunque no dependa de ella. Los celulares no lo necesitan.
fn allow_gaps(data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    if let Some(start) = data.windows(4).position(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7) {
        let bit = Sps::parse(nal_units(&data[start..])[0]).gaps_bit;
        let body = &mut data[start + 4..];
        assert!(body[..=bit / 8].windows(3).all(|w| w != [0, 0, 3]), "hay bytes de relleno por medio");
        body[bit / 8] |= 0x80 >> (bit % 8);
    }
    data
}

/// Unidades de un flujo Annex B, sin sus prefijos.
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> =
        data.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    let ends = starts.iter().skip(1).copied().chain([data.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(start, end)| {
            let unit = &data[start + 3..end];
            &unit[..unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1)]
        })
        .collect()
}

/// Lo que interesa del SPS de H.264, tal como lo lee un decodificador.
#[derive(Debug)]
pub struct Sps {
    pub profile: u32,
    pub level: u32,
    pub ref_frames: u32,
    pub width: u32,
    pub height: u32,
    /// Rango completo, primarios, transferencia y matriz.
    pub color: Option<(bool, u32, u32, u32)>,
    pub max_reorder_frames: Option<u32>,
    pub max_dec_frame_buffering: Option<u32>,
    /// Posición del bit que autoriza saltos en la numeración.
    gaps_bit: usize,
}

impl Sps {
    pub fn parse(unit: &[u8]) -> Self {
        // Quita los bytes 3 que evitan falsos prefijos.
        let mut bytes = Vec::new();
        for (i, byte) in unit.iter().enumerate().skip(1) {
            if !(*byte == 3 && i >= 2 && unit[i - 2..i] == [0, 0]) {
                bytes.push(*byte);
            }
        }
        let mut bits = Bits { bytes, at: 0 };
        let profile = bits.take(8);
        bits.take(8);
        let level = bits.take(8);
        bits.golomb();
        if profile == 100 {
            assert_eq!(bits.golomb(), 1, "4:2:0");
            assert_eq!((bits.golomb(), bits.golomb()), (0, 0), "8 bits");
            bits.take(1);
            assert_eq!(bits.take(1), 0, "sin matrices de escala");
        }
        bits.golomb();
        match bits.golomb() {
            0 => _ = bits.golomb(),
            2 => {}
            other => panic!("pic_order_cnt_type {other}"),
        }
        let ref_frames = bits.golomb();
        let gaps_bit = bits.at;
        bits.take(1);
        let (width, height) = ((bits.golomb() + 1) * 16, (bits.golomb() + 1) * 16);
        assert_eq!(bits.take(1), 1, "sin entrelazar");
        bits.take(1);
        let (mut right, mut bottom) = (0, 0);
        if bits.take(1) == 1 {
            bits.golomb();
            right = bits.golomb() * 2;
            bits.golomb();
            bottom = bits.golomb() * 2;
        }
        let mut sps = Self {
            profile,
            level,
            ref_frames,
            width: width - right,
            height: height - bottom,
            color: None,
            max_reorder_frames: None,
            max_dec_frame_buffering: None,
            gaps_bit,
        };
        if bits.take(1) == 1 {
            sps.read_vui(&mut bits);
        }
        sps
    }

    fn read_vui(&mut self, bits: &mut Bits) {
        if bits.take(1) == 1 && bits.take(8) == 255 {
            bits.take(32);
        }
        if bits.take(1) == 1 {
            bits.take(1);
        }
        if bits.take(1) == 1 {
            bits.take(3);
            let full = bits.take(1) == 1;
            if bits.take(1) == 1 {
                self.color = Some((full, bits.take(8), bits.take(8), bits.take(8)));
            }
        }
        if bits.take(1) == 1 {
            assert_eq!((bits.golomb(), bits.golomb()), (0, 0), "color alineado a la izquierda");
        }
        if bits.take(1) == 1 {
            bits.take(32);
            bits.take(32);
            bits.take(1);
        }
        assert_eq!((bits.take(1), bits.take(1)), (0, 0), "sin parámetros HRD");
        bits.take(1);
        if bits.take(1) == 1 {
            bits.take(1);
            for _ in 0..4 {
                bits.golomb();
            }
            self.max_reorder_frames = Some(bits.golomb());
            self.max_dec_frame_buffering = Some(bits.golomb());
        }
    }
}

struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn take(&mut self, count: usize) -> u32 {
        (0..count).fold(0, |value, _| {
            let bit = self.bytes[self.at / 8] >> (7 - self.at % 8) & 1;
            self.at += 1;
            value << 1 | bit as u32
        })
    }

    fn golomb(&mut self) -> u32 {
        let zeros = std::iter::repeat_with(|| self.take(1)).take_while(|bit| *bit == 0).count();
        (1 << zeros) - 1 + self.take(zeros)
    }
}

impl TestGpu {
    pub fn upload(&self, picture: &Picture) -> ID3D11Texture2D {
        mirror_host::agent::video::synthetic::texture(self, picture.width, picture.height, &picture.pixels)
            .unwrap()
    }

    pub fn download(&self, texture: &ID3D11Texture2D) -> Nv12 {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let (width, height) = (desc.Width, desc.Height);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        unsafe {
            let mut staging = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            self.context.CopyResource(&staging, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let rows = |first: u32, count: u32| {
                (first..first + count)
                    .flat_map(|y| {
                        let row = map.pData.cast::<u8>().add((y * map.RowPitch) as usize);
                        std::slice::from_raw_parts(row, width as usize).to_vec()
                    })
                    .collect()
            };
            let frame = Nv12 { width, height, luma: rows(0, height), chroma: rows(height, height / 2) };
            self.context.Unmap(&staging, 0);
            frame
        }
    }
}
