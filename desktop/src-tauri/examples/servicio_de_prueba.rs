//! Un servicio de mentira para abrir la app de verdad y llevarla a cualquier situación. Lo maneja
//! `herramientas/probar-app.py`.
//!
//! Uso: servicio_de_prueba <tubería>
//! Por su cuenta solo da invitaciones a quien se las pide. Cada línea de la entrada es una orden en
//! JSON y cada línea de la salida, algo que pasó:
//! - Un [`UiEvent`] tal cual (`{"Error":{"text":"hola"}}`): se le envía a la app.
//! - `{"video":{"id":"…","file":"…","fps":60}}`: reproduce sin fin una lista de cuadros,
//!   `largo u32 LE | 1 si es clave | Annex B`. `{"video":null}` la detiene.
//! - `"hang_up"`: se cae y vuelve. `"away"`: se cae y no vuelve hasta `"back"`.
//! - `"standard"`: desde ahora la cuenta no es de administrador, y no da ninguna invitación. Antes de pedir una, la
//!   app lo sabe al suscribirse otra vez.
//! - `"deaf"`: deja de leer sin cortar, como un servicio colgado. `"hear"`: vuelve a leer.

use crossbeam_channel::{unbounded, Receiver, Sender, TryRecvError};
use mirror_desktop::{mono_us, pipe::Pipe};
use mirror_proto::ipc::{PairingProblem, UiEvent, UiRequest, VideoPacket};
use mirror_proto::pairing::PairInvite;
use mirror_proto::session::Codec;
use mirror_proto::{DeviceId, PC_PORT};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

type Client = Arc<Mutex<Option<Arc<Pipe>>>>;

static AWAY: AtomicBool = AtomicBool::new(false);
static DEAF: AtomicBool = AtomicBool::new(false);
static STANDARD: AtomicBool = AtomicBool::new(false);
/// Una clave pedida se atiende volviendo al principio del video.
static REWIND: AtomicBool = AtomicBool::new(false);

fn main() -> anyhow::Result<()> {
    let name = std::env::args().nth(1).expect("falta la tubería");
    let client = Client::default();
    let (videos, wanted) = unbounded();
    thread::spawn({
        let client = client.clone();
        move || serve(&name, &client)
    });
    thread::spawn({
        let client = client.clone();
        move || play(&wanted, &client)
    });
    for line in std::io::stdin().lock().lines() {
        obey(&line?, &client, &videos);
    }
    Ok(())
}

fn tell(what: Value) {
    println!("{what}");
}

/// Atiende a un cliente tras otro.
fn serve(name: &str, client: &Client) {
    loop {
        while AWAY.load(Relaxed) {
            thread::sleep(Duration::from_millis(20));
        }
        let pipe = match Pipe::serve(name) {
            Ok(pipe) => Arc::new(pipe),
            Err(e) => {
                tell(json!({ "at": mono_us(), "problem": e.to_string() }));
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        tell(json!({ "at": mono_us(), "event": "connected" }));
        *client.lock() = Some(pipe.clone());
        while let Ok(bytes) = pipe.receive() {
            match mirror_proto::decode::<UiRequest>(&bytes) {
                Ok(request) => {
                    match request {
                        UiRequest::PhoneNeedsKeyframe { .. } => REWIND.store(true, Relaxed),
                        UiRequest::Subscribe => {
                            let account = UiEvent::Account { admin: !STANDARD.load(Relaxed) };
                            let _ = pipe.send(&mirror_proto::encode(&account));
                        }
                        UiRequest::BeginPairing { cable } => {
                            let answer = if STANDARD.load(Relaxed) {
                                UiEvent::PairingEnded { paired: None, reason: Some(PairingProblem::NotAdmin) }
                            } else {
                                UiEvent::Invite { text: invitation(cable), ttl_secs: 120, ended: None }
                            };
                            let _ = pipe.send(&mirror_proto::encode(&answer));
                        }
                        _ => {}
                    }
                    tell(json!({ "at": mono_us(), "asked": request }));
                }
                Err(e) => tell(json!({ "at": mono_us(), "problem": e.to_string() })),
            }
            while DEAF.load(Relaxed) {
                thread::sleep(Duration::from_millis(20));
            }
        }
        *client.lock() = None;
        tell(json!({ "at": mono_us(), "event": "gone" }));
    }
}

/// Válida y distinta cada vez, como las de verdad.
fn invitation(cable: bool) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut secret = [4; 16];
    secret[..8].copy_from_slice(&NEXT.fetch_add(1, Relaxed).to_le_bytes());
    // El mismo PC que conoce el celular del adb de mentira.
    let DeviceId(id) = DeviceId::from_public_key(&[2; 32]);
    let pc = std::array::from_fn(|i| id[i]);
    PairInvite { cable, secret, pc, ips: vec![[192, 168, 1, 10].into()], port: PC_PORT }.to_text()
}

fn obey(line: &str, client: &Client, videos: &Sender<Option<Video>>) {
    let order: Value = serde_json::from_str(line).expect("la orden debe ser JSON");
    let pipe = client.lock().clone();
    let hang_up = || pipe.iter().for_each(|pipe| pipe.hang_up());
    match order.as_str() {
        Some("hang_up") => hang_up(),
        Some("away") => {
            AWAY.store(true, Relaxed);
            hang_up();
        }
        Some("back") => AWAY.store(false, Relaxed),
        Some("standard") => STANDARD.store(true, Relaxed),
        Some("deaf") => DEAF.store(true, Relaxed),
        Some("hear") => DEAF.store(false, Relaxed),
        _ => {
            if let Some(video) = order.get("video") {
                let _ = videos.send((!video.is_null()).then(|| Video::load(video)));
                return;
            }
            let Some(pipe) = pipe else { return tell(json!({ "problem": "no hay nadie" })) };
            let event: UiEvent = serde_json::from_value(order).expect("se esperaba un UiEvent");
            if let Err(e) = pipe.send(&mirror_proto::encode(&event)) {
                tell(json!({ "problem": e.to_string() }));
            }
        }
    }
}

struct Video {
    id: DeviceId,
    fps: f64,
    frames: Vec<(bool, Vec<u8>)>,
}

impl Video {
    fn load(order: &Value) -> Self {
        let file = std::fs::read(order["file"].as_str().expect("falta el archivo")).expect("no se pudo leer");
        let id = serde_json::from_value(order["id"].clone()).expect("falta el celular");
        Self { id, fps: order["fps"].as_f64().unwrap_or(60.0), frames: frames(&file) }
    }
}

fn play(wanted: &Receiver<Option<Video>>, client: &Client) {
    let mut frame_id = 0u32;
    let mut video = None;
    loop {
        let Some(playing) = &video else {
            let Ok(next) = wanted.recv() else { return };
            video = next;
            continue;
        };
        let Video { id, fps, frames } = playing;
        let (start, mut sent, mut at) = (Instant::now(), 0u32, 0);
        video = loop {
            match wanted.try_recv() {
                Ok(next) => break next,
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            if REWIND.swap(false, Relaxed) {
                at = 0;
            }
            let (keyframe, data) = &frames[at % frames.len()];
            (at, sent, frame_id) = (at + 1, sent + 1, frame_id.wrapping_add(1));
            let capture_us = mono_us();
            let frame = VideoPacket {
                frame_id,
                codec: Codec::H264,
                keyframe: *keyframe,
                recovery: false,
                capture_us,
                encoded_us: capture_us,
                data: data.clone(),
            };
            let pipe = client.lock().clone();
            if let Some(pipe) = pipe {
                let _ = pipe.send(&mirror_proto::encode(&UiEvent::PhoneFrame { id: *id, frame }));
            }
            let next = start + Duration::from_secs_f64(sent as f64 / fps);
            thread::sleep(next.saturating_duration_since(Instant::now()));
        };
    }
}

fn frames(mut file: &[u8]) -> Vec<(bool, Vec<u8>)> {
    let mut out = Vec::new();
    while let Some((head, rest)) = file.split_at_checked(5) {
        let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let (data, tail) = rest.split_at(len);
        out.push((head[4] == 1, data.to_vec()));
        file = tail;
    }
    assert!(!out.is_empty(), "el video está vacío");
    out
}
