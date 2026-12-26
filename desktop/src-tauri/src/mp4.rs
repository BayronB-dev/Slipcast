//! Escribir un MP4 sin recomprimir nada: el H.264 tal como llega del celular, y AAC.
//!
//! Mientras se graba, el archivo va por fragmentos, cada uno con su índice: si el programa se cierra de golpe, lo ya
//! escrito se puede ver. Al terminar se añade el índice entero, y todo lo anterior pasa a ser, para quien lo lea, un
//! solo bloque de datos. Queda un MP4 corriente, que abre cualquiera y por el que se puede avanzar.

use crate::h264::Headers;
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Las horas de la imagen se cuentan en esta parte de un segundo, la de costumbre.
const PICTURE_RATE: u32 = 90_000;
/// Las del sonido, en muestras.
pub const SOUND_RATE: u32 = 48_000;
/// Muestras por canal que lleva cada trozo de AAC.
pub const SOUND_FRAME: u64 = 1024;
/// La duración del conjunto, en milésimas.
const MOVIE_RATE: u32 = 1000;
const PICTURES: u32 = 1;
const SOUND: u32 = 2;
/// De 1904, donde empiezan las fechas de un MP4, a 1970.
const EPOCH: u64 = 2_082_844_800;
/// Se puede empezar en él, o depende de otros.
const KEY: u32 = 0x0200_0000;
const DELTA: u32 = 0x0101_0000;

/// Donde se escribe.
pub trait Disk {
    fn write_at(&mut self, bytes: &[u8], at: u64) -> io::Result<()>;
    /// Deja solo los primeros `len` bytes.
    fn cut(&mut self, len: u64) -> io::Result<()>;
}

impl Disk for File {
    fn write_at(&mut self, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
        while !bytes.is_empty() {
            match self.seek_write(bytes, at) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => (bytes, at) = (&bytes[written..], at + written as u64),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)
    }
}

/// Un cuadro, o un trozo de sonido.
#[derive(Clone, Copy)]
struct Sample {
    /// En la medida de su pista.
    start: u64,
    size: u32,
    key: bool,
}

/// Trozos seguidos en el archivo.
struct Chunk {
    offset: u64,
    count: usize,
}

#[derive(Default)]
struct Track {
    samples: Vec<Sample>,
    chunks: Vec<Chunk>,
    /// Cuántos están ya en el archivo. Los bytes de los demás esperan en `data`.
    written: usize,
    data: Vec<u8>,
}

impl Track {
    fn push(&mut self, start: u64, key: bool, data: &[u8]) {
        self.samples.push(Sample { start, size: data.len() as u32, key });
        self.data.extend_from_slice(data);
    }

    fn waiting(&self) -> &[Sample] {
        &self.samples[self.written..]
    }

    /// Lo que esperaba ya está en `offset`.
    fn landed(&mut self, offset: u64) {
        let count = self.samples.len() - self.written;
        if count > 0 {
            self.chunks.push(Chunk { offset, count });
        }
        self.written = self.samples.len();
        self.data.clear();
    }

    /// Lo que esperaba no cupo: como si no hubiera llegado.
    fn lose(&mut self) {
        self.samples.truncate(self.written);
        self.data.clear();
    }

    /// Quita lo que empieza después de `end`. Sus bytes se quedan en el archivo, donde nadie los busca.
    fn trim(&mut self, end: u64) {
        let keep = self.samples.partition_point(|sample| sample.start < end);
        self.samples.truncate(keep);
        let mut left = keep;
        self.chunks.retain_mut(|chunk| {
            chunk.count = chunk.count.min(left);
            left -= chunk.count;
            chunk.count > 0
        });
    }
}

pub struct Mp4<D> {
    disk: D,
    headers: Headers,
    /// La descripción del AAC, si lleva sonido.
    sound: Option<Vec<u8>>,
    made: u64,
    pictures: Track,
    audio: Track,
    fragments: u32,
    /// Dónde está el hueco que al terminar convierte todo lo anterior al índice en datos.
    gap: u64,
    /// Hasta aquí el archivo está entero.
    end: u64,
}

impl<D: Disk> Mp4<D> {
    /// `sound` es el `AudioSpecificConfig` del AAC que se le vaya a dar, siempre estéreo.
    pub fn create(disk: D, headers: Headers, sound: Option<Vec<u8>>) -> io::Result<Self> {
        let made = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() + EPOCH);
        let mut mp4 = Self {
            disk,
            headers,
            sound,
            made,
            pictures: Track::default(),
            audio: Track::default(),
            fragments: 0,
            gap: 0,
            end: 0,
        };
        let mut head = Vec::new();
        head.wrap(b"ftyp", |b| {
            b.extend(b"isom");
            b.u32(512);
            b.extend(b"isomiso2avc1mp41mp42");
        });
        mp4.gap = head.len() as u64;
        // Mide lo que mide el principio de un bloque de datos de más de 4 GB.
        head.wrap(b"free", |b| b.u64(0));
        mp4.index(&mut head, None);
        mp4.append(&head)?;
        Ok(mp4)
    }

    /// Un cuadro, con su hora en microsegundos desde el primero, que empieza en cero.
    pub fn picture(&mut self, at_us: u64, key: bool, data: &[u8]) {
        let least = self.pictures.samples.last().map_or(0, |last| last.start + 1);
        self.pictures.push(ticks(at_us, PICTURE_RATE).max(least), key, data);
    }

    /// El siguiente trozo de AAC. El primero empieza en cero, y no puede faltar ninguno.
    pub fn sound(&mut self, data: &[u8]) {
        self.audio.push(self.audio.samples.len() as u64 * SOUND_FRAME, true, data);
    }

    /// Escribe lo que espera. `until_us` es hasta cuándo se sabe que dura el último cuadro.
    pub fn flush(&mut self, until_us: u64) -> io::Result<()> {
        let (pictures, audio) = (self.pictures.waiting(), self.audio.waiting());
        if pictures.is_empty() && audio.is_empty() {
            return Ok(());
        }
        let (base, until) = (self.end, ticks(until_us, PICTURE_RATE));
        // El índice va delante de los datos y dice dónde empiezan, así que primero se mide.
        let index = |data_at: u32| {
            let mut out = Vec::new();
            out.wrap(b"moof", |b| {
                b.full(b"mfhd", 0, 0, |b| b.u32(self.fragments + 1));
                if let Some(first) = pictures.first() {
                    b.wrap(b"traf", |b| {
                        fragment_head(b, PICTURES, base, first.start);
                        // Van el sitio, y de cada uno la duración, el tamaño y si es una clave.
                        b.full(b"trun", 0, 0x701, |b| {
                            b.u32(pictures.len() as u32);
                            b.u32(data_at);
                            for (sample, duration) in lengths(pictures, until) {
                                b.u32(duration);
                                b.u32(sample.size);
                                b.u32(if sample.key { KEY } else { DELTA });
                            }
                        });
                    });
                }
                if let Some(first) = audio.first() {
                    b.wrap(b"traf", |b| {
                        fragment_head(b, SOUND, base, first.start);
                        b.full(b"trun", 0, 0x201, |b| {
                            b.u32(audio.len() as u32);
                            b.u32(data_at + self.pictures.data.len() as u32);
                            audio.iter().for_each(|sample| b.u32(sample.size));
                        });
                    });
                }
            });
            out
        };
        let data_at = index(0).len() + 8;
        let mut out = index(data_at as u32);
        out.wrap(b"mdat", |b| {
            b.extend_from_slice(&self.pictures.data);
            b.extend_from_slice(&self.audio.data);
        });
        self.append(&out)?;
        self.fragments += 1;
        let pictures_at = base + data_at as u64;
        let sound_at = pictures_at + self.pictures.data.len() as u64;
        self.pictures.landed(pictures_at);
        self.audio.landed(sound_at);
        Ok(())
    }

    /// Escribe lo que falte y el índice entero. `end_us` es cuándo deja de verse el último cuadro; lo que suene después
    /// no cuenta. Si no se puede, el archivo queda como estaba, por fragmentos, y también se ve.
    pub fn finish(&mut self, end_us: u64) -> io::Result<()> {
        let flushed = self.flush(end_us);
        if flushed.is_err() {
            // Lo último no cupo. El índice ocupa poco, y puede que sí.
            self.pictures.lose();
            self.audio.lose();
        }
        let last = self.pictures.samples.last().map_or(0, |last| last.start);
        let end = ticks(end_us, PICTURE_RATE).max(last + 1);
        self.audio.trim(convert(end, PICTURE_RATE, SOUND_RATE));
        let mut index = Vec::new();
        self.index(&mut index, Some(end));
        let data = self.end - self.gap;
        self.append(&index)?;
        // Hasta aquí seguía siendo un archivo por fragmentos. Con esto, de una vez, deja de serlo.
        let mut head = Vec::new();
        head.u32(1);
        head.extend(b"mdat");
        head.u64(data);
        self.disk.write_at(&head, self.gap)?;
        flushed
    }

    /// Si en el archivo hay ya algo que ver.
    pub fn is_watchable(&self) -> bool {
        self.pictures.written > 0
    }

    /// Si falla, el archivo se queda como estaba.
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let written = self.disk.write_at(bytes, self.end);
        if written.is_err() {
            let _ = self.disk.cut(self.end);
        }
        written.map(|()| self.end += bytes.len() as u64)
    }

    /// El índice. Sin `end` va vacío, delante de los fragmentos: cada uno trae el suyo.
    fn index(&self, out: &mut Vec<u8>, end: Option<u64>) {
        let length = end.unwrap_or(0);
        let sound_length = self.audio.samples.len() as u64 * SOUND_FRAME;
        out.wrap(b"moov", |b| {
            let movie = convert(length, PICTURE_RATE, MOVIE_RATE);
            b.dated(b"mvhd", 0, self.made, movie, |b, long| {
                b.u32(MOVIE_RATE);
                b.length(movie, long);
                b.u32(0x0001_0000);
                b.u16(0x0100);
                b.zeros(10);
                b.matrix();
                b.zeros(24);
                b.u32(SOUND + 1);
            });
            self.track(b, PICTURES, length, end.map(|_| &self.pictures));
            if let Some(config) = &self.sound {
                self.sound_track(b, config, sound_length, end.map(|_| &self.audio));
            }
            if end.is_none() {
                b.wrap(b"mvex", |b| {
                    let tracks = [(PICTURES, 0, DELTA), (SOUND, SOUND_FRAME as u32, KEY)];
                    for (id, duration, flags) in &tracks[..1 + self.sound.is_some() as usize] {
                        b.full(b"trex", 0, 0, |b| {
                            [*id, 1, *duration, 0, *flags].iter().for_each(|one| b.u32(*one))
                        });
                    }
                });
            }
        });
    }

    fn track(&self, out: &mut Vec<u8>, id: u32, length: u64, track: Option<&Track>) {
        let format = self.headers.format;
        let sides = (format.width, format.height);
        out.track(id, self.made, PICTURE_RATE, length, sides, |b| {
            b.full(b"vmhd", 0, 1, |b| b.zeros(8));
            b.sources();
            b.wrap(b"stbl", |b| {
                b.full(b"stsd", 0, 0, |b| {
                    b.u32(1);
                    b.wrap(b"avc1", |b| self.describe_pictures(b));
                });
                b.table(track, |track| {
                    let durations = lengths(&track.samples, length).map(|(_, duration)| duration);
                    (durations.collect(), true)
                });
            });
        });
    }

    fn sound_track(&self, out: &mut Vec<u8>, config: &[u8], length: u64, track: Option<&Track>) {
        let bytes: u64 = self.audio.samples.iter().map(|sample| sample.size as u64).sum();
        let rate = bytes * 8 * SOUND_RATE as u64 / length.max(1);
        out.track(SOUND, self.made, SOUND_RATE, length, (0, 0), |b| {
            b.full(b"smhd", 0, 0, |b| b.zeros(4));
            b.sources();
            b.wrap(b"stbl", |b| {
                b.full(b"stsd", 0, 0, |b| {
                    b.u32(1);
                    b.wrap(b"mp4a", |b| describe_sound(b, config, rate as u32));
                });
                b.table(track, |track| (vec![SOUND_FRAME as u32; track.samples.len()], false));
            });
        });
    }

    fn describe_pictures(&self, out: &mut Vec<u8>) {
        let Headers { sps, pps, format } = &self.headers;
        out.zeros(6);
        out.u16(1);
        out.zeros(16);
        out.u16(format.width);
        out.u16(format.height);
        // 72 puntos por pulgada, como todos.
        out.u32(0x0048_0000);
        out.u32(0x0048_0000);
        out.u32(0);
        out.u16(1);
        out.zeros(32);
        out.u16(24);
        out.u16(0xFFFF);
        out.wrap(b"avcC", |b| {
            // Versión, perfil, nivel, y largos de cuatro bytes.
            b.extend([1, sps[1], sps[2], sps[3], 0xFF, 0xE1]);
            b.u16(sps.len() as u16);
            b.extend(sps);
            b.push(pps.len() as u8);
            for pps in pps {
                b.u16(pps.len() as u16);
                b.extend(pps);
            }
            if !matches!(sps[1], 66 | 77 | 88) {
                b.extend([0xFC | format.chroma, 0xF8 | format.depth.0, 0xF8 | format.depth.1, 0]);
            }
        });
    }
}

/// `rate` son los bits por segundo, si ya se saben.
fn describe_sound(out: &mut Vec<u8>, config: &[u8], rate: u32) {
    out.zeros(6);
    out.u16(1);
    out.zeros(8);
    out.u16(2);
    out.u16(16);
    out.zeros(4);
    out.u32(SOUND_RATE << 16);
    out.full(b"esds", 0, 0, |b| {
        // Descripciones una dentro de otra, cada una con su número y su largo.
        let (inner, decoder) = (config.len() as u8, 13 + 2 + config.len() as u8);
        b.extend([3, 3 + 2 + decoder + 3, 0, SOUND as u8, 0]);
        // AAC, y sonido.
        b.extend([4, decoder, 0x40, 0x15]);
        b.zeros(3);
        b.u32(rate);
        b.u32(rate);
        b.extend([5, inner]);
        b.extend(config);
        b.extend([6, 1, 2]);
    });
}

/// Lo que dura cada uno: hasta que empieza el siguiente, y el último hasta `end`.
fn lengths(samples: &[Sample], end: u64) -> impl Iterator<Item = (&Sample, u32)> {
    let next = samples.iter().skip(1).map(|sample| sample.start).chain([end]);
    samples.iter().zip(next).map(|(sample, next)| {
        let length = next.saturating_sub(sample.start).clamp(1, u32::MAX as u64);
        (sample, length as u32)
    })
}

fn fragment_head(out: &mut Vec<u8>, id: u32, base: u64, start: u64) {
    // Los sitios se cuentan desde el principio del archivo: de otra forma, no todos los lectores los entienden igual.
    out.full(b"tfhd", 0, 1, |b| {
        b.u32(id);
        b.u64(base);
    });
    out.full(b"tfdt", 1, 0, |b| b.u64(start));
}

fn ticks(us: u64, rate: u32) -> u64 {
    convert(us, 1_000_000, rate)
}

fn convert(value: u64, from: u32, to: u32) -> u64 {
    ((value as u128 * to as u128 + from as u128 / 2) / from as u128) as u64
}

/// Las piezas de las que se hace un MP4: cajas dentro de cajas, cada una con su largo y su nombre delante.
trait Boxes {
    fn u16(&mut self, value: u16);
    fn u32(&mut self, value: u32);
    fn u64(&mut self, value: u64);
    fn zeros(&mut self, count: usize);
    fn wrap(&mut self, name: &[u8; 4], fill: impl FnOnce(&mut Self));
    /// Con versión e indicadores.
    fn full(&mut self, name: &[u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Self));
    /// Con cuándo se hizo. `long` pide los números de 64 bits, si la duración no cabe en 32.
    fn dated(
        &mut self,
        name: &[u8; 4],
        flags: u32,
        made: u64,
        length: u64,
        fill: impl FnOnce(&mut Self, bool),
    );
    fn length(&mut self, length: u64, long: bool);
    /// Sin girar ni estirar nada.
    fn matrix(&mut self);
    /// Los datos están en este mismo archivo.
    fn sources(&mut self);
    fn track(
        &mut self,
        id: u32,
        made: u64,
        rate: u32,
        length: u64,
        sides: (u16, u16),
        fill: impl FnOnce(&mut Self),
    );
    /// Dónde está cada trozo, cuánto mide y cuánto dura. `about` da las duraciones, y si conviene decir cuáles son claves.
    fn table(&mut self, track: Option<&Track>, about: impl FnOnce(&Track) -> (Vec<u32>, bool));
}

impl Boxes for Vec<u8> {
    fn u16(&mut self, value: u16) {
        self.extend(value.to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.extend(value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.extend(value.to_be_bytes());
    }

    fn zeros(&mut self, count: usize) {
        self.resize(self.len() + count, 0);
    }

    fn wrap(&mut self, name: &[u8; 4], fill: impl FnOnce(&mut Self)) {
        let start = self.len();
        self.u32(0);
        self.extend(name);
        fill(self);
        let length = (self.len() - start) as u32;
        self[start..start + 4].copy_from_slice(&length.to_be_bytes());
    }

    fn full(&mut self, name: &[u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Self)) {
        self.wrap(name, |b| {
            b.u32((version as u32) << 24 | flags);
            fill(b);
        });
    }

    fn dated(
        &mut self,
        name: &[u8; 4],
        flags: u32,
        made: u64,
        length: u64,
        fill: impl FnOnce(&mut Self, bool),
    ) {
        let long = length.max(made) > u32::MAX as u64;
        self.full(name, long as u8, flags, |b| {
            b.length(made, long);
            b.length(made, long);
            fill(b, long);
        });
    }

    fn length(&mut self, length: u64, long: bool) {
        if long {
            self.u64(length);
        } else {
            self.u32(length as u32);
        }
    }

    fn matrix(&mut self) {
        for part in [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            self.u32(part);
        }
    }

    fn sources(&mut self) {
        self.wrap(b"dinf", |b| {
            b.full(b"dref", 0, 0, |b| {
                b.u32(1);
                b.full(b"url ", 0, 1, |_| {});
            });
        });
    }

    fn track(
        &mut self,
        id: u32,
        made: u64,
        rate: u32,
        length: u64,
        (width, height): (u16, u16),
        fill: impl FnOnce(&mut Self),
    ) {
        let picture = width > 0;
        self.wrap(b"trak", |b| {
            let movie = convert(length, rate, MOVIE_RATE);
            // Se ve, y es parte de la película.
            b.dated(b"tkhd", 3, made, movie, |b, long| {
                b.u32(id);
                b.u32(0);
                b.length(movie, long);
                b.zeros(12);
                b.u16(if picture { 0 } else { 0x0100 });
                b.u16(0);
                b.matrix();
                b.u32((width as u32) << 16);
                b.u32((height as u32) << 16);
            });
            b.wrap(b"mdia", |b| {
                b.dated(b"mdhd", 0, made, length, |b, long| {
                    b.u32(rate);
                    b.length(length, long);
                    // En ningún idioma.
                    b.u16(0x55C4);
                    b.u16(0);
                });
                b.full(b"hdlr", 0, 0, |b| {
                    b.u32(0);
                    b.extend(if picture { b"vide" } else { b"soun" });
                    b.zeros(12);
                    b.extend(if picture { b"VideoHandler\0" } else { b"SoundHandler\0" });
                });
                b.wrap(b"minf", fill);
            });
        });
    }

    fn table(&mut self, track: Option<&Track>, about: impl FnOnce(&Track) -> (Vec<u32>, bool)) {
        let none = Track::default();
        let (durations, with_keys) = about(track.unwrap_or(&none));
        // Vacía diría que no hay ninguna clave.
        let with_keys = with_keys && track.is_some();
        let track = track.unwrap_or(&none);
        let runs: Vec<_> = durations.chunk_by(|one, other| one == other).collect();
        self.full(b"stts", 0, 0, |b| {
            b.u32(runs.len() as u32);
            for run in runs {
                b.u32(run.len() as u32);
                b.u32(run[0]);
            }
        });
        let numbered = || (1u32..).zip(&track.samples);
        if with_keys {
            let keys: Vec<u32> = numbered().filter(|(_, sample)| sample.key).map(|(at, _)| at).collect();
            self.full(b"stss", 0, 0, |b| {
                b.u32(keys.len() as u32);
                keys.iter().for_each(|key| b.u32(*key));
            });
        }
        self.full(b"stsc", 0, 0, |b| {
            // Solo cuando cambia cuántos trozos van seguidos.
            let mut last = 0;
            let changes: Vec<_> = (1u32..)
                .zip(&track.chunks)
                .filter(|(_, chunk)| std::mem::replace(&mut last, chunk.count) != chunk.count)
                .collect();
            b.u32(changes.len() as u32);
            for (at, chunk) in changes {
                b.u32(at);
                b.u32(chunk.count as u32);
                b.u32(1);
            }
        });
        self.full(b"stsz", 0, 0, |b| {
            b.u32(0);
            b.u32(track.samples.len() as u32);
            track.samples.iter().for_each(|sample| b.u32(sample.size));
        });
        // Pasados los 4 GB los sitios no caben en 32 bits.
        let far = track.chunks.last().is_some_and(|chunk| chunk.offset > u32::MAX as u64);
        self.full(if far { b"co64" } else { b"stco" }, 0, 0, |b| {
            b.u32(track.chunks.len() as u32);
            track.chunks.iter().for_each(|chunk| b.length(chunk.offset, far));
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::h264::Picture;
    use crate::picture::tests::some_folder;
    use openh264::encoder::{Encoder, EncoderConfig, FrameRate, RateControlMode};
    use openh264::formats::YUVBuffer;
    use openh264::OpenH264API;
    use parking_lot::Mutex;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use windows::core::{GUID, HSTRING};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

    pub const TALL: (usize, usize) = (160, 320);
    pub const DARK: u8 = 40;
    pub const LIGHT: u8 = 220;

    /// H.264 de verdad: pantallas lisas, cada una con su luz, y una franja revuelta para que ocupen algo.
    pub struct Camera {
        encoder: Encoder,
        sides: (usize, usize),
        noise: u32,
    }

    impl Camera {
        pub fn new(sides: (usize, usize)) -> Self {
            // Calidad fija: con una tasa por cumplir se saltaría cuadros.
            let config = EncoderConfig::new()
                .rate_control_mode(RateControlMode::Off)
                .max_frame_rate(FrameRate::from_hz(30.0))
                .scene_change_detect(false)
                .skip_frames(false);
            let encoder = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
            Self { encoder, sides, noise: 1 }
        }

        /// En Annex B, como los manda un celular. Las claves, con sus cabeceras delante.
        pub fn shoot(&mut self, light: u8, key: bool) -> Vec<u8> {
            if key {
                self.encoder.force_intra_frame();
            }
            let (width, height) = self.sides;
            let mut picture = vec![light; width * height];
            for point in &mut picture[..width * height / 10] {
                self.noise = self.noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *point = point.saturating_add_signed((self.noise >> 27) as i8 - 16);
            }
            picture.resize(width * height * 3 / 2, 128);
            self.encoder.encode(&YUVBuffer::from_vec(picture, width, height)).unwrap().to_vec()
        }
    }

    /// Un archivo leído como lo lee cualquier programa de Windows.
    pub struct Watched {
        pub sides: (u32, u32),
        pub seconds: f64,
        /// Cuándo sale cada cuadro, en segundos, y su luz.
        pub pictures: Vec<(f64, u8)>,
        /// El canal izquierdo, desde el principio. Sin pista de sonido, `None`.
        pub sound: Option<Vec<f32>>,
    }

    impl Watched {
        /// Cuándo empieza a verse algo claro después de algo oscuro.
        pub fn flashes(&self) -> Vec<f64> {
            let light = |light: u8| light > DARK.midpoint(LIGHT);
            self.pictures.windows(2).filter(|w| !light(w[0].1) && light(w[1].1)).map(|w| w[1].0).collect()
        }
    }

    pub struct Reader(IMFSourceReader);

    impl Reader {
        const PICTURES: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

        pub fn open(path: &Path) -> windows::core::Result<Self> {
            crate::aac::start_up().unwrap();
            let reader = unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path), None) }?;
            Ok(Self(reader))
        }

        fn decode(&self, stream: u32, major: GUID, subtype: GUID) -> windows::core::Result<()> {
            unsafe {
                let media = MFCreateMediaType()?;
                media.SetGUID(&MF_MT_MAJOR_TYPE, &major)?;
                media.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
                self.0.SetCurrentMediaType(stream, None, &media)
            }
        }

        /// La hora, en segundos, y los bytes. `None` al final.
        fn next(&self, stream: u32) -> windows::core::Result<Option<(f64, Vec<u8>)>> {
            loop {
                let (mut flags, mut at, mut sample) = (0, 0, None);
                unsafe {
                    self.0.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))?;
                    if let Some(sample) = sample {
                        let buffer = sample.ConvertToContiguousBuffer()?;
                        let (mut data, mut size) = (std::ptr::null_mut(), 0);
                        buffer.Lock(&mut data, None, Some(&mut size))?;
                        let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
                        buffer.Unlock()?;
                        return Ok(Some((at as f64 / 1e7, bytes)));
                    }
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
            }
        }

        fn next_picture(&self) -> windows::core::Result<Option<(f64, u8)>> {
            // Dos de cada tres bytes son de luz.
            let light = |all: Vec<u8>| {
                let luma = &all[..all.len() * 2 / 3];
                (luma.iter().map(|one| *one as usize).sum::<usize>() / luma.len()) as u8
            };
            Ok(self.next(Self::PICTURES)?.map(|(at, picture)| (at, light(picture))))
        }

        pub fn watch(&self) -> windows::core::Result<Watched> {
            self.decode(Self::PICTURES, MFMediaType_Video, MFVideoFormat_NV12)?;
            let (sides, seconds) = unsafe {
                let media = self.0.GetNativeMediaType(Self::PICTURES, 0)?;
                let sides = media.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let source = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
                // Por fragmentos, no lo sabe nadie.
                let seconds = self.0.GetPresentationAttribute(source, &MF_PD_DURATION).ok();
                let seconds = seconds.map_or(f64::NAN, |long| u64::try_from(&long).unwrap() as f64 / 1e7);
                (((sides >> 32) as u32, sides as u32), seconds)
            };
            let mut pictures = Vec::new();
            while let Some(picture) = self.next_picture()? {
                pictures.push(picture);
            }
            let sound = match self.decode(Self::SOUND, MFMediaType_Audio, MFAudioFormat_Float) {
                Ok(()) => {
                    let mut left = Vec::new();
                    while let Some((at, bytes)) = self.next(Self::SOUND)? {
                        let expected = (at * SOUND_RATE as f64) as usize;
                        assert!(left.len().abs_diff(expected) <= 2, "hay un hueco a los {at} s");
                        let samples = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
                        left.extend(samples.step_by(2));
                    }
                    Some(left)
                }
                Err(_) => None,
            };
            Ok(Watched { sides, seconds, pictures, sound })
        }

        /// Lo primero que se ve al ir a ese segundo. Windows empieza en la clave de antes.
        pub fn jump(&self, seconds: f64) -> f64 {
            self.decode(Self::PICTURES, MFMediaType_Video, MFVideoFormat_NV12).unwrap();
            let at = PROPVARIANT::from((seconds * 1e7) as i64);
            unsafe { self.0.SetCurrentPosition(&GUID::zeroed(), &at) }.unwrap();
            self.next_picture().unwrap().expect("no hay nada ahí").0
        }
    }

    pub fn watch(path: &Path) -> Watched {
        Reader::open(path).and_then(|reader| reader.watch()).unwrap_or_else(|e| panic!("{path:?}: {e}"))
    }

    /// El nombre y el sitio de las cajas que hay en `bytes`.
    pub fn boxes(bytes: &[u8]) -> Vec<(String, &[u8])> {
        let mut found = Vec::new();
        let mut rest = bytes;
        while rest.len() >= 8 {
            let name = String::from_utf8_lossy(&rest[4..8]).into_owned();
            let (head, len) = match u32::from_be_bytes(rest[..4].try_into().unwrap()) {
                1 => (16, u64::from_be_bytes(rest[8..16].try_into().unwrap()) as usize),
                len => (8, len as usize),
            };
            assert!(len >= head && len <= rest.len(), "«{name}» dice medir {len} y quedan {}", rest.len());
            found.push((name, &rest[head..len]));
            rest = &rest[len..];
        }
        assert!(rest.is_empty(), "sobran {} bytes", rest.len());
        found
    }

    pub fn names(bytes: &[u8]) -> Vec<String> {
        boxes(bytes).into_iter().map(|(name, _)| name).collect()
    }

    /// Lo que hay dentro de `path`, una caja dentro de otra.
    pub fn within<'a>(mut bytes: &'a [u8], path: &[&str]) -> &'a [u8] {
        for name in path {
            bytes = boxes(bytes).into_iter().find(|(one, _)| one == name).expect(name).1;
        }
        bytes
    }

    /// Los números de una tabla, sin su versión ni cuántos son.
    pub fn numbers(table: &[u8]) -> Vec<u32> {
        table[8..].as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect()
    }

    pub const PICTURE_TABLE: [&str; 5] = ["moov", "trak", "mdia", "minf", "stbl"];

    /// En memoria, y con sitio para lo que se le diga. Se ve desde fuera lo que tiene dentro.
    #[derive(Clone)]
    struct Memory {
        blocks: Arc<Mutex<BTreeMap<u64, Vec<u8>>>>,
        room: u64,
    }

    impl Memory {
        fn new(room: u64) -> Self {
            Self { blocks: Arc::default(), room }
        }
    }

    impl Disk for Memory {
        fn write_at(&mut self, bytes: &[u8], at: u64) -> io::Result<()> {
            if at + bytes.len() as u64 > self.room {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.blocks.lock().insert(at, bytes.to_vec());
            Ok(())
        }

        fn cut(&mut self, len: u64) -> io::Result<()> {
            self.blocks.lock().retain(|at, _| *at < len);
            Ok(())
        }
    }

    /// Un disco de verdad que se llena, y deja a medias lo último que se escribe.
    struct Small(File, u64);

    impl Disk for Small {
        fn write_at(&mut self, bytes: &[u8], at: u64) -> io::Result<()> {
            let fits = self.1.saturating_sub(at).min(bytes.len() as u64) as usize;
            self.0.write_at(&bytes[..fits], at)?;
            if fits < bytes.len() {
                return Err(io::ErrorKind::StorageFull.into());
            }
            Ok(())
        }

        fn cut(&mut self, len: u64) -> io::Result<()> {
            self.0.set_len(len)
        }
    }

    fn some_file() -> (File, PathBuf) {
        crate::picture::create(&some_folder(), "video", "mp4").unwrap()
    }

    fn clean(path: PathBuf) {
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    const RATE: u64 = 30;
    const KEY_EVERY: u64 = 2 * RATE;

    /// Diez segundos, con una clave cada dos. Cada segundo tiene su luz.
    fn shots() -> &'static [Picture] {
        static SHOTS: OnceLock<Vec<Picture>> = OnceLock::new();
        SHOTS.get_or_init(|| {
            let mut camera = Camera::new(TALL);
            let mut shoot = |i| Picture::read(&camera.shoot(light(i as f64), i % KEY_EVERY == 0));
            (0..10 * RATE).map(&mut shoot).collect()
        })
    }

    fn light(shot: f64) -> u8 {
        40 + 20 * (shot / RATE as f64 + 1e-6) as u8
    }

    fn us(shot: u64) -> u64 {
        shot * 1_000_000 / RATE
    }

    fn create<D: Disk>(disk: D) -> Mp4<D> {
        Mp4::create(disk, shots()[0].headers.clone().unwrap(), None).unwrap()
    }

    /// Todo, con un fragmento por segundo, hasta que no quepa.
    fn film<D: Disk>(disk: D) -> (Mp4<D>, io::Result<()>) {
        let mut mp4 = create(disk);
        for (i, shot) in (0..).zip(shots()) {
            mp4.picture(us(i), shot.key, &shot.data);
            if (i + 1) % RATE == 0 {
                if let Err(e) = mp4.flush(us(i + 1)) {
                    return (mp4, Err(e));
                }
            }
        }
        (mp4, Ok(()))
    }

    /// Los que se ven tienen su hora y su luz.
    fn check(watched: &Watched) {
        assert_eq!(watched.sides, (TALL.0 as u32, TALL.1 as u32));
        for (i, (at, seen)) in watched.pictures.iter().enumerate() {
            assert!((at - i as f64 / RATE as f64).abs() < 0.001, "el cuadro {i} sale a los {at} s");
            assert!(seen.abs_diff(light(i as f64)) < 12, "el cuadro {i} tiene {seen} de luz");
        }
    }

    #[test]
    fn terminado_es_un_mp4_corriente_por_el_que_se_puede_avanzar() {
        let (file, path) = some_file();
        let (mut mp4, written) = film(file);
        written.unwrap();
        // Lo último dura hasta que se para.
        mp4.finish(12_500_000).unwrap();
        drop(mp4);

        let bytes = fs::read(&path).unwrap();
        assert_eq!(names(&bytes), ["ftyp", "mdat", "moov"], "sin nada de los fragmentos a la vista");
        assert_eq!(names(within(&bytes, &["moov"])), ["mvhd", "trak"]);
        let table = within(&bytes, &PICTURE_TABLE);
        assert_eq!(numbers(within(table, &["stss"])), [1, 61, 121, 181, 241]);
        // Donde dice que está cada trozo hay un cuadro, y no otra cosa.
        let mut shot = shots().iter();
        for offset in numbers(within(table, &["stco"])) {
            let mut at = offset as usize;
            for shot in shot.by_ref().take(RATE as usize) {
                assert_eq!(&bytes[at..at + shot.data.len()], shot.data);
                at += shot.data.len();
            }
        }
        assert!(shot.next().is_none());

        let reader = Reader::open(&path).unwrap();
        let watched = reader.watch().unwrap();
        check(&watched);
        assert_eq!(watched.pictures.len(), shots().len());
        assert!((watched.seconds - 12.5).abs() < 0.01, "dura {}", watched.seconds);
        assert!(watched.sound.is_none());
        for (to, key) in [(7.3, 6.0), (2.0, 2.0), (11.9, 8.0), (0.5, 0.0)] {
            assert!(
                (reader.jump(to) - key).abs() < 0.001,
                "al ir a los {to} s empieza en {}",
                reader.jump(to)
            );
        }
        drop(reader);
        clean(path);
    }

    #[test]
    fn sin_terminar_o_cortado_a_mitad_se_ve_hasta_donde_llegaba() {
        let (file, path) = some_file();
        let (mp4, written) = film(file);
        written.unwrap();
        // El programa murió aquí.
        drop(mp4);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(names(&bytes)[..5], ["ftyp", "free", "moov", "moof", "mdat"]);
        let whole = watch(&path);
        check(&whole);
        assert_eq!(whole.pictures.len(), shots().len());

        // Y a esta copia, además, le falta un pedazo: hasta el último fragmento entero no se pierde nada.
        let mut ends = Vec::new();
        for (name, inside) in boxes(&bytes) {
            if name == "mdat" {
                ends.push(inside.as_ptr_range().end as usize - bytes.as_ptr() as usize);
            }
        }
        let cut = path.with_file_name("cortado.mp4");
        for (fragments, end) in (1..).zip(&ends[..ends.len() - 1]) {
            for more in [0, 5, 30, 700, 5_000] {
                fs::write(&cut, &bytes[..(end + more).min(bytes.len())]).unwrap();
                let watched = watch(&cut);
                check(&watched);
                let least = fragments * RATE as usize;
                assert!(watched.pictures.len() >= least, "{} de {least} con {more}", watched.pictures.len());
            }
        }
        clean(path);
    }

    /// Según lo que quede, cabe el índice o no. De las dos maneras se ve lo que ya estaba escrito.
    #[test]
    fn si_el_disco_se_llena_queda_lo_que_cupo() {
        let second = shots().iter().map(|shot| shot.data.len() as u64 + 16).sum::<u64>() / 10;
        let mut endings = [0; 2];
        // En algún punto del quinto segundo, o del sexto.
        for room in (0..12).map(|i| 4 * second + i * second / 10) {
            let (file, path) = some_file();
            let (mut mp4, written) = film(Small(file, room));
            assert_eq!(written.unwrap_err().kind(), io::ErrorKind::StorageFull);
            assert!(mp4.finish(us(1000)).is_err(), "tiene que saberse");
            assert!(mp4.is_watchable());
            drop(mp4);
            let names = names(&fs::read(&path).unwrap());
            endings[(names == ["ftyp", "mdat", "moov"]) as usize] += 1;
            let watched = watch(&path);
            check(&watched);
            assert!(watched.pictures.len() >= RATE as usize, "{} cuadros", watched.pictures.len());
            assert!(watched.pictures.len() < shots().len());
            clean(path);
        }
        assert!(endings[0] > 0 && endings[1] > 0, "{endings:?}: la prueba ya no pasa por los dos finales");
    }

    #[test]
    fn sin_ningun_cuadro_no_hay_nada_que_ver() {
        let mut mp4 = create(Memory::new(5_000));
        assert!(!mp4.is_watchable());
        mp4.picture(0, true, &[0; 10_000]);
        assert!(mp4.finish(1).is_err() && !mp4.is_watchable());
    }

    #[test]
    fn mas_alla_de_los_4_gb_los_sitios_siguen_cabiendo() {
        let disk = Memory::new(u64::MAX);
        let mut mp4 = create(disk.clone());
        mp4.picture(0, true, b"uno");
        mp4.flush(1).unwrap();
        // Como si se llevaran horas grabando.
        mp4.end = 5 << 30;
        mp4.picture(40_000, false, b"otro");
        mp4.finish(80_000).unwrap();
        let blocks = disk.blocks.lock();
        let (&index_at, index) = blocks.last_key_value().unwrap();
        let table = within(index, &PICTURE_TABLE);
        let offsets = within(table, &["co64"]);
        let last = u64::from_be_bytes(offsets[offsets.len() - 8..].try_into().unwrap());
        assert_eq!(last, index_at - 4, "justo delante del índice");
        let gap = &blocks[&mp4.gap];
        assert_eq!(gap[..8], *b"\0\0\0\x01mdat");
        assert_eq!(gap[8..], (index_at - mp4.gap).to_be_bytes());
    }

    /// Los fragmentos no dicen siempre lo que dura el último: quien lo grababa todavía no lo sabía.
    #[test]
    fn las_duraciones_salen_de_las_horas() {
        let disk = Memory::new(u64::MAX);
        let mut mp4 = create(disk.clone());
        for at in [0, 16_000, 16_000, 500_000] {
            mp4.picture(at, at == 0, b"cuadro");
            mp4.flush(at + 1).unwrap();
        }
        mp4.finish(2_000_000).unwrap();
        let blocks = disk.blocks.lock();
        let table = within(blocks.last_key_value().unwrap().1, &PICTURE_TABLE);
        // Dos con la misma hora no pueden durar nada: uno se corre lo mínimo.
        assert_eq!(numbers(within(table, &["stts"])), [1, 1440, 1, 1, 1, 43_559, 1, 135_000]);
    }
}
