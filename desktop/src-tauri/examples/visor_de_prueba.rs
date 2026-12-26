//! El visor sin celular ni servicio: un servicio de mentira reproduce un video grabado por la
//! misma tubería y el mismo canal que usa la app, y cuenta en JSON lo que recibe.
//! Lo maneja `herramientas/probar-visor.mjs` con un navegador sin ventana.
//!
//! Uso: visor_de_prueba <video> [cuadros por segundo]
//! El video es una lista de cuadros: `largo u32 LE | 1 si es clave | Annex B`.

use mirror_desktop::channel::{ChannelEvent, ViewerChannel};
use mirror_desktop::contract::{FromViewer, ToViewer};
use mirror_desktop::link::{LinkEvent, ServiceLink};
use mirror_desktop::mono_us;
use mirror_desktop::pipe::Pipe;
use mirror_proto::ipc::{UiEvent, UiRequest, VideoPacket};
use mirror_proto::session::{Codec, InputEvent};
use mirror_proto::DeviceId;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const PHONE: DeviceId = DeviceId([7; 16]);
/// De donde sale la página con `npm run dev`.
const DEV: &str = "http://127.0.0.1:4174";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let video = frames(&std::fs::read(args.get(1).expect("falta el video"))?);
    let fps: f64 = args.get(2).map_or(Ok(60.0), |fps| fps.parse())?;
    let pipe = format!(r"\\.\pipe\slipcast-prueba-{}", std::process::id());

    let server = thread::spawn({
        let pipe = pipe.clone();
        move || Pipe::serve(&pipe)
    });
    let channel: Arc<OnceLock<ViewerChannel>> = Arc::default();
    let link = ServiceLink::spawn(pipe, {
        let channel = channel.clone();
        move |event| {
            let LinkEvent::Message(message) = event else { return };
            if let (UiEvent::PhoneFrame { frame, .. }, Some(channel)) = (*message, channel.get()) {
                channel.frame(frame);
            }
        }
    })?;
    let server = Arc::new(server.join().expect("servicio de prueba")?);

    let id = PHONE;
    // El mismo puerto que `herramientas/paginas.mjs`: se pueden probar a la vez dos copias del proyecto.
    let port = std::env::var("PUERTO").unwrap_or_else(|_| "4175".into());
    let origins = vec![DEV, format!("http://127.0.0.1:{port}").leak()].leak();
    let opened = ViewerChannel::open(origins, move |event| {
        link.send(match event {
            ChannelEvent::Said(FromViewer::Input { events }) => UiRequest::PhoneInput { id, events },
            ChannelEvent::Said(FromViewer::Move { touches }) => UiRequest::PhoneTouchMove { id, touches },
            ChannelEvent::NeedsKeyframe => UiRequest::PhoneNeedsKeyframe { id },
            ChannelEvent::Report(report) => UiRequest::PhoneReport { id, report },
            ChannelEvent::Said(FromViewer::Sound { .. }) => UiRequest::PhoneSound { id, enabled: true },
            ChannelEvent::Picture(png) => {
                // Dónde empieza el ancho y dónde el alto en un PNG.
                let side = |at: usize| u32::from_be_bytes(std::array::from_fn(|i| png[at + i]));
                return println!("{}", serde_json::json!({ "picture": [side(16), side(20)] }));
            }
            ChannelEvent::Gone => UiRequest::PhoneInput { id, events: vec![InputEvent::ReleaseAll] },
            ChannelEvent::Said(_) => return,
        });
    })?;
    println!("{}", serde_json::json!({ "url": opened.url() }));
    opened.send(ToViewer::Stream { width: 720, height: 1640 });
    let _ = channel.set(opened);

    // Una clave pedida se atiende volviendo al principio del video.
    let rewind = Arc::new(AtomicBool::new(false));
    thread::spawn({
        let (server, rewind) = (server.clone(), rewind.clone());
        move || {
            while let Ok(bytes) = server.receive() {
                let request: UiRequest = mirror_proto::decode(&bytes).expect("petición no válida");
                if matches!(request, UiRequest::PhoneNeedsKeyframe { .. }) {
                    rewind.store(true, Ordering::Relaxed);
                }
                println!("{}", serde_json::to_string(&request).unwrap());
            }
            // El navegador terminó y con él la prueba.
            std::process::exit(0);
        }
    });

    let start = Instant::now();
    let mut at = 0;
    for frame_id in 0u32.. {
        if rewind.swap(false, Ordering::Relaxed) {
            at = 0;
        }
        let (keyframe, data) = &video[at % video.len()];
        at += 1;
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
        server.send(&mirror_proto::encode(&UiEvent::PhoneFrame { id, frame }))?;
        thread::sleep(
            (start + Duration::from_secs_f64((frame_id + 1) as f64 / fps))
                .saturating_duration_since(Instant::now()),
        );
    }
    Ok(())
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
