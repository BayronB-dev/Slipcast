//! Envía al PC la pantalla del celular: numera los cuadros, les pone sus cabeceras y
//! decide cuándo hace falta una clave.
//!
//! Los codificadores de Android no saben evitar una referencia perdida: cada pérdida que
//! el núcleo no repare exige una clave. Y con la pantalla quieta no producen nada, ni
//! siquiera la clave que se les pida, mientras Android no dibuje otra imagen.

use crate::format::has_headers;
use crossbeam_channel::{select, Receiver};
use mirror_core::clock::mono_us;
use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::Codec;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Entre dos claves pasa al menos esto: con la red mal, encadenarlas la hunde.
const KEY_GAP_US: u64 = 500_000;
/// Mientras hubo movimiento hace poco, el codificador repite la última imagen cada 100 ms.
const QUIET_US: u64 = 130_000;
/// Al empezar, la app todavía tiene que conectar la superficie.
const START_US: u64 = 600_000;
const RETRY_US: u64 = 500_000;
/// Un cuadro no puede haberse capturado antes de esto: su marca es de otro reloj.
const OLDEST_US: u64 = 1_000_000;

/// Un MediaCodec en marcha con superficie de entrada. Se cierra al soltarlo.
pub trait Encoder {
    /// Añade a `out` lo que hay en el búfer y lo devuelve al codificador.
    fn take(&mut self, output: &Output, out: &mut Vec<u8>) -> anyhow::Result<()>;
    fn request_key(&mut self) -> anyhow::Result<()>;
    fn set_bitrate(&mut self, bps: u32) -> anyhow::Result<()>;
}

#[derive(Clone, Copy, Debug)]
pub struct Output {
    pub index: usize,
    pub offset: usize,
    pub size: usize,
    pub pts_us: i64,
    pub keyframe: bool,
    /// Son las cabeceras, no un cuadro.
    pub headers: bool,
}

#[derive(Clone, Debug)]
pub enum EncoderEvent {
    Output(Output),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderOrder {
    Bitrate(u32),
    Key,
    /// El PC no tiene estos cuadros.
    Lost {
        last: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Emitted {
    Frame(VideoPacket),
    /// Hay que conseguir que Android dibuje otra vez la pantalla.
    Refresh,
    Failed(String),
}

/// Atiende al codificador hasta que se cierre `orders` o falle.
pub fn run(
    mut encoder: impl Encoder,
    codec: Codec,
    events: Receiver<EncoderEvent>,
    orders: Receiver<EncoderOrder>,
    mut emit: impl FnMut(Emitted),
) {
    let mut outlet = Outlet::new(codec, mono_us());
    loop {
        let wait =
            outlet.deadline().map_or(Duration::MAX, |at| Duration::from_micros(at.saturating_sub(mono_us())));
        // Con un plazo desmesurado, `default` no llega a vencer nunca.
        let wait = wait.min(Duration::from_secs(3600));
        let done = select! {
            recv(events) -> event => match event {
                Ok(EncoderEvent::Output(output)) => {
                    let mut data = outlet.start(&output);
                    encoder.take(&output, &mut data).map(|()| {
                        if let Some(packet) = outlet.finish(&output, data, mono_us()) {
                            emit(Emitted::Frame(packet));
                        }
                    })
                }
                Ok(EncoderEvent::Failed(text)) => Err(anyhow::Error::msg(text)),
                Err(_) => Err(anyhow::Error::msg("el codificador se cerró")),
            },
            recv(orders) -> order => match order {
                Ok(EncoderOrder::Bitrate(bps)) => encoder.set_bitrate(bps),
                Ok(EncoderOrder::Key) => { outlet.want_key(mono_us()); Ok(()) }
                Ok(EncoderOrder::Lost { last }) => { outlet.lost(last, mono_us()); Ok(()) }
                Err(_) => return,
            },
            default(wait) => Ok(()),
        };
        let done = done.and_then(|()| match outlet.poll(mono_us()) {
            Some(Need::Key) => encoder.request_key(),
            Some(Need::Refresh) => {
                emit(Emitted::Refresh);
                encoder.request_key()
            }
            None => Ok(()),
        });
        if let Err(error) = done {
            emit(Emitted::Failed(format!("{error:#}")));
            return;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Key,
    Refresh,
}

/// Una clave que alguien espera.
#[derive(Clone, Copy, Debug)]
struct Wish {
    /// Cuándo pedírsela al codificador.
    ask_us: u64,
    asked: bool,
    /// Cuándo dar por hecho que no va a llegar sola.
    give_up_us: u64,
}

struct Outlet {
    codec: Codec,
    headers: Vec<u8>,
    wish: Option<Wish>,
    /// Número y momento de la última clave.
    last_key: Option<(u32, u64)>,
}

/// Es de todo el proceso: si se abre otro codificador, el núcleo no debe ver que la
/// numeración vuelve atrás.
static NEXT_FRAME: AtomicU32 = AtomicU32::new(1);

impl Outlet {
    /// Lo primero que da un codificador es siempre una clave.
    fn new(codec: Codec, now_us: u64) -> Self {
        let wish = Wish { ask_us: now_us, asked: true, give_up_us: now_us + START_US };
        Self { codec, headers: Vec::new(), wish: Some(wish), last_key: None }
    }

    /// Donde copiar lo que contiene `output`, con lo que deba ir delante.
    fn start(&self, output: &Output) -> Vec<u8> {
        let mut data = Vec::with_capacity(self.headers.len() + output.size);
        if output.keyframe && !output.headers {
            data.extend_from_slice(&self.headers);
        }
        data
    }

    fn finish(&mut self, output: &Output, mut data: Vec<u8>, now_us: u64) -> Option<VideoPacket> {
        if output.headers {
            self.headers = data;
            return None;
        }
        let own = if output.keyframe { self.headers.len() } else { 0 };
        if data.len() == own {
            return None;
        }
        if own > 0 && has_headers(self.codec, &data[own..]) {
            // El codificador ya las puso por su cuenta.
            data.drain(..own);
        }
        let frame_id = NEXT_FRAME.fetch_add(1, Ordering::Relaxed);
        if output.keyframe {
            self.last_key = Some((frame_id, now_us));
            self.wish = None;
        } else if let Some(wish) = &mut self.wish {
            // Está vivo: la clave vendrá en uno de los próximos.
            wish.give_up_us = wish.give_up_us.max(now_us + QUIET_US);
        }
        let pts_us = u64::try_from(output.pts_us).unwrap_or(0);
        let believable = pts_us <= now_us && now_us - pts_us < OLDEST_US;
        Some(VideoPacket {
            frame_id,
            codec: self.codec,
            keyframe: output.keyframe,
            recovery: false,
            capture_us: if believable { pts_us } else { now_us },
            encoded_us: now_us,
            data,
        })
    }

    fn want_key(&mut self, now_us: u64) {
        if self.wish.is_none() {
            let ask_us = self.last_key.map_or(now_us, |(_, at)| now_us.max(at + KEY_GAP_US));
            self.wish = Some(Wish { ask_us, asked: false, give_up_us: ask_us + QUIET_US });
        }
    }

    fn lost(&mut self, last: u32, now_us: u64) {
        // Si ya salió una clave después de lo perdido, el aviso es viejo.
        let answered = self.last_key.is_some_and(|(id, _)| id.wrapping_sub(last) as i32 > 0);
        if !answered {
            self.want_key(now_us);
        }
    }

    fn poll(&mut self, now_us: u64) -> Option<Need> {
        let wish = self.wish.as_mut()?;
        if !wish.asked && now_us >= wish.ask_us {
            wish.asked = true;
            return Some(Need::Key);
        }
        if wish.asked && now_us >= wish.give_up_us {
            wish.give_up_us = now_us + RETRY_US;
            return Some(Need::Refresh);
        }
        None
    }

    fn deadline(&self) -> Option<u64> {
        self.wish.map(|wish| if wish.asked { wish.give_up_us } else { wish.ask_us })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::tests::{hex, NVENC};
    use crossbeam_channel::{unbounded, Sender};
    use std::time::Instant;

    const MS: u64 = 1_000;

    fn output(keyframe: bool, pts_us: u64) -> Output {
        Output { index: 0, offset: 0, size: 64, pts_us: pts_us as i64, keyframe, headers: false }
    }

    fn headers() -> Vec<u8> {
        NVENC[0].3.iter().flat_map(|unit| [vec![0, 0, 0, 1], hex(unit)].concat()).collect()
    }

    fn slice(keyframe: bool) -> Vec<u8> {
        vec![0, 0, 0, 1, if keyframe { 0x65 } else { 0x41 }, 0x88, 0x99]
    }

    /// Pasa por `outlet` un cuadro codificado.
    fn frame(outlet: &mut Outlet, keyframe: bool, now_us: u64) -> VideoPacket {
        let output = output(keyframe, now_us - 5 * MS);
        let mut data = outlet.start(&output);
        data.extend(slice(keyframe));
        outlet.finish(&output, data, now_us).unwrap()
    }

    fn with_headers(now_us: u64) -> Outlet {
        let mut outlet = Outlet::new(Codec::H264, now_us);
        let output = Output { headers: true, ..output(false, 0) };
        assert!(outlet.finish(&output, headers(), now_us).is_none(), "las cabeceras no son un cuadro");
        outlet
    }

    #[test]
    fn cada_clave_lleva_sus_cabeceras_una_sola_vez() {
        let mut outlet = with_headers(0);
        let first = frame(&mut outlet, true, 10 * MS);
        assert!(first.keyframe);
        assert_eq!(first.data, [headers(), slice(true)].concat());
        assert_eq!(frame(&mut outlet, false, 20 * MS).data, slice(false));
        // Este codificador ya las incluye.
        let own = [headers(), slice(true)].concat();
        let output = output(true, 30 * MS);
        let mut data = outlet.start(&output);
        data.extend(&own);
        assert_eq!(outlet.finish(&output, data, 30 * MS).unwrap().data, own);
    }

    #[test]
    fn numera_seguido_aunque_cambie_el_codificador() {
        let mut outlet = with_headers(0);
        let first = frame(&mut outlet, true, 10 * MS).frame_id;
        // Otras pruebas comparten el contador: solo se exige que nunca retroceda.
        let mut last = first;
        for _ in 0..3 {
            let mut other = with_headers(0);
            for i in 0..5 {
                let id = frame(&mut other, i == 0, 20 * MS).frame_id;
                assert!(id > last);
                last = id;
            }
        }
    }

    #[test]
    fn la_hora_de_captura_solo_vale_si_es_de_este_reloj() {
        let mut outlet = with_headers(0);
        let now = 50_000 * MS;
        assert_eq!(frame(&mut outlet, true, now).capture_us, now - 5 * MS);
        for strange in [0, -7, (now + 1) as i64, i64::MAX, (now - 2_000 * MS) as i64] {
            let output = Output { pts_us: strange, ..output(false, 0) };
            let packet = outlet.finish(&output, slice(false), now).unwrap();
            assert_eq!(packet.capture_us, now, "marca {strange}");
        }
    }

    #[test]
    fn la_clave_se_pide_una_vez_y_sin_encadenarlas() {
        let mut outlet = with_headers(0);
        frame(&mut outlet, true, 10 * MS);
        assert_eq!(outlet.deadline(), None);
        // Poco después de una clave, la siguiente espera.
        for at in [100, 110, 120] {
            outlet.want_key(at * MS);
            assert_eq!(outlet.poll(at * MS), None);
        }
        assert_eq!(outlet.deadline(), Some(510 * MS));
        assert_eq!(outlet.poll(510 * MS), Some(Need::Key));
        assert_eq!(outlet.poll(511 * MS), None, "ya está pedida");
        frame(&mut outlet, true, 530 * MS);
        assert_eq!(outlet.deadline(), None);
        // Si hace tiempo de la última, sale en el acto.
        outlet.want_key(5_000 * MS);
        assert_eq!(outlet.poll(5_000 * MS), Some(Need::Key));
    }

    #[test]
    fn una_perdida_anterior_a_la_ultima_clave_ya_esta_resuelta() {
        let mut outlet = with_headers(0);
        frame(&mut outlet, true, 10 * MS);
        let lost = frame(&mut outlet, false, 1_000 * MS).frame_id;
        let key = frame(&mut outlet, true, 1_020 * MS).frame_id;
        outlet.lost(lost, 1_030 * MS);
        assert_eq!(outlet.deadline(), None);
        outlet.lost(key, 1_030 * MS);
        assert_eq!(outlet.deadline(), Some(1_520 * MS), "se perdió la propia clave");
    }

    #[test]
    fn con_la_pantalla_quieta_pide_que_se_dibuje_otra_vez() {
        let mut outlet = with_headers(0);
        // Nadie conectó aún la superficie: hay que dar tiempo.
        assert_eq!(outlet.poll(599 * MS), None);
        assert_eq!(outlet.poll(600 * MS), Some(Need::Refresh));
        assert_eq!(outlet.poll(601 * MS), None);
        assert_eq!(outlet.poll(1_100 * MS), Some(Need::Refresh), "insiste");
        frame(&mut outlet, true, 1_200 * MS);

        outlet.want_key(9_000 * MS);
        assert_eq!(outlet.poll(9_000 * MS), Some(Need::Key));
        // Si algo sale, no hace falta provocar nada: la clave viene detrás.
        for at in (9_000..9_400).step_by(100) {
            frame(&mut outlet, false, at * MS);
            assert_eq!(outlet.poll(at * MS), None);
        }
        assert_eq!(outlet.poll(9_429 * MS), None);
        assert_eq!(outlet.poll(9_430 * MS), Some(Need::Refresh));
    }

    /// Codifica solo cuando se le pide una clave.
    struct Lazy {
        events: Sender<EncoderEvent>,
        log: Sender<String>,
    }

    impl Encoder for Lazy {
        fn take(&mut self, output: &Output, out: &mut Vec<u8>) -> anyhow::Result<()> {
            anyhow::ensure!(output.index == 0, "búfer desconocido");
            out.extend(if output.headers { headers() } else { slice(output.keyframe) });
            Ok(())
        }

        fn request_key(&mut self) -> anyhow::Result<()> {
            let _ = self.log.send("clave".into());
            let _ = self.events.send(EncoderEvent::Output(output(true, 0)));
            Ok(())
        }

        fn set_bitrate(&mut self, bps: u32) -> anyhow::Result<()> {
            let _ = self.log.send(format!("tasa {bps}"));
            Ok(())
        }
    }

    #[test]
    fn el_bucle_atiende_ordenes_cuadros_y_fallos() {
        let (events, inbox) = unbounded();
        let (orders, orders_rx) = unbounded();
        let (log, logged) = unbounded();
        let (emitted, seen) = unbounded();
        let encoder = Lazy { events: events.clone(), log };
        let thread = std::thread::spawn(move || {
            run(encoder, Codec::H264, inbox, orders_rx, |e| emitted.send(e).unwrap());
        });
        let next = || seen.recv_timeout(Duration::from_secs(2)).expect("no salió nada");
        events.send(EncoderEvent::Output(Output { headers: true, ..output(false, 0) })).unwrap();
        events.send(EncoderEvent::Output(output(true, 0))).unwrap();
        assert!(matches!(next(), Emitted::Frame(p) if p.keyframe && has_headers(p.codec, &p.data)));
        orders.send(EncoderOrder::Bitrate(3_000_000)).unwrap();
        let start = Instant::now();
        orders.send(EncoderOrder::Lost { last: u32::MAX / 2 }).unwrap();
        assert!(matches!(next(), Emitted::Frame(p) if p.keyframe));
        let waited = start.elapsed();
        assert!((400..700).contains(&waited.as_millis()), "la segunda clave tardó {waited:?}");
        assert_eq!(logged.try_iter().collect::<Vec<_>>(), ["tasa 3000000", "clave"]);
        events.send(EncoderEvent::Failed("se rompió".into())).unwrap();
        assert_eq!(next(), Emitted::Failed("se rompió".into()));
        thread.join().unwrap();
    }

    #[test]
    fn al_cerrar_las_ordenes_termina_sin_decir_nada() {
        let (events, inbox) = unbounded();
        let (orders, orders_rx) = unbounded::<EncoderOrder>();
        let encoder = Lazy { events, log: unbounded().0 };
        drop(orders);
        run(encoder, Codec::H264, inbox, orders_rx, |e| panic!("{e:?}"));
    }
}
