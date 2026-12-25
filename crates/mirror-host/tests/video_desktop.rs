//! El escritorio real y la limpieza al parar. En su propio proceso, porque mide
//! la memoria y los identificadores que quedan abiertos.
#![cfg(windows)]

mod video_util;

use crossbeam_channel::{unbounded, Receiver};
use mirror_host::agent::desktop::is_secure;
use mirror_host::agent::video::capture::Desktop;
use mirror_host::agent::video::cursor::to_point;
use mirror_host::agent::video::gpu::Gpu;
use mirror_host::agent::video::screens::monitors;
use mirror_host::agent::video::source::Source;
use mirror_host::agent::video::synthetic::{Scene, SyntheticSource};
use mirror_host::agent::video::{VideoCommand, VideoOutput, VideoPipeline};
use mirror_proto::ipc::EncodeParams;
use mirror_proto::session::{Codec, Point, Quality};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use video_util::*;
use windows::Win32::Foundation::{HANDLE, POINT};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

const PARAMS: EncodeParams = EncodeParams {
    codec: Codec::H264,
    max_width: 1920,
    max_height: 1920,
    fps: 60,
    bitrate_bps: 20_000_000,
    monitor: 0,
    audio: false,
    quality: Quality::Auto,
};

fn next_packet(outputs: &Receiver<VideoOutput>) -> mirror_proto::ipc::VideoPacket {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let VideoOutput::Packet(packet) = outputs.recv_deadline(deadline).expect("no salió ningún cuadro")
        {
            return packet;
        }
    }
}

#[test]
fn lista_las_pantallas_sin_capturar() {
    let monitors = monitors().unwrap();
    assert!(monitors[0].primary, "la principal va primero: {monitors:?}");
    for (index, monitor) in monitors.iter().enumerate() {
        assert_eq!(monitor.index as usize, index);
        assert!(monitor.width >= 640 && monitor.height >= 480 && monitor.refresh_hz >= 24, "{monitor:?}");
        assert!(!monitor.name.is_empty());
    }
}

/// Dónde apunta el ratón, según Windows y en píxeles físicos.
fn cursor_now() -> (i32, i32) {
    let mut at = POINT::default();
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetCursorPos(&mut at).unwrap();
    }
    (at.x, at.y)
}

/// La imagen se analiza en memoria: solo se comprueban su tamaño y que no sea el
/// negro que Windows entrega un instante al empezar a capturar.
#[test]
fn captura_el_escritorio_real() {
    let _turn = turn();
    if is_secure() {
        return eprintln!("omitida: el equipo está bloqueado");
    }
    let at = cursor_now();
    let (sink, outputs) = unbounded();
    let pipeline = VideoPipeline::spawn(
        Default::default(),
        || Box::new(Desktop::default()),
        move |output| _ = sink.send(output),
    );
    pipeline.send(VideoCommand::Start(PARAMS));
    let mut size = None;
    let mut cursor = None;
    // Un plazo para todo: las estadísticas llegan cada segundo aunque no haya video.
    let deadline = Instant::now() + Duration::from_secs(5);
    let packet = loop {
        match outputs.recv_deadline(deadline).expect("no salió ningún cuadro") {
            VideoOutput::Info(info, rect) => {
                assert_eq!((info.source_width as u32, info.source_height as u32), (rect.width, rect.height));
                size = Some((info.width as u32, info.height as u32));
            }
            VideoOutput::Cursor { pos, visible, .. } => cursor = Some((pos, visible)),
            VideoOutput::NoPicture { text, .. } => panic!("{text}"),
            VideoOutput::Packet(packet) => break packet,
            _ => {}
        }
    };
    assert!(packet.keyframe);
    let mut decoder = Decoder::new();
    let picture = decoder.decode(&packet.data).expect("el primer cuadro no se decodifica");
    assert_eq!(Some((picture.width, picture.height)), size);
    let is_black = |picture: &Nv12| picture.luma.iter().all(|luma| *luma <= 17);
    if is_black(&picture) {
        let next = decoder.decode(&next_packet(&outputs).data).expect("el segundo cuadro no se decodifica");
        assert!(is_black(&next), "lo primero que se envió no era lo que había en pantalla");
    }

    // Solo se compara si nadie movió el ratón mientras tanto.
    let (pos, visible) = cursor.expect("no avisó de dónde está el cursor");
    if visible && cursor_now() == at {
        let screen = monitors().unwrap()[0].clone();
        let expected: Point = to_point(at.0, at.1, screen.width.into(), screen.height.into());
        assert_eq!(pos, expected, "el cursor está en {at:?}");
    }

    // Parar y volver a empezar tiene que ser inmediato: suele tardar unos 50 ms, y con el equipo
    // compilando a tope, más de medio segundo.
    pipeline.send(VideoCommand::Stop);
    std::thread::sleep(Duration::from_millis(200));
    while outputs.try_recv().is_ok() {}
    let asked = Instant::now();
    pipeline.send(VideoCommand::Start(PARAMS));
    assert!(next_packet(&outputs).keyframe);
    assert!(asked.elapsed() < Duration::from_secs(1), "tardó {:?}", asked.elapsed());
}

/// Windows corta la captura si no se le devuelve cada imagen antes de pedir otra;
/// como se reabre sola, solo se notaría en que va a tirones.
#[test]
fn la_captura_real_sigue_abierta_entre_imagenes() {
    let _turn = turn();
    if is_secure() {
        return eprintln!("omitida: el equipo está bloqueado");
    }
    cursor_now(); // Deja el hilo en píxeles físicos, que es lo que exige la captura.
    let mut desktop = Desktop::default();
    let gpu = Gpu::open_on(desktop.place(0).unwrap()).unwrap();
    desktop.open(&gpu, 0).unwrap();
    let images = (0..30)
        .filter(|i| match desktop.next(Duration::from_millis(10)) {
            Ok(update) => update.image.is_some(),
            Err(trouble) => panic!("se cortó en la petición {i}: {trouble:?}"),
        })
        .count();
    assert!(images > 0);
}

/// Las GeForce admiten 12 sesiones de NVENC en todo el equipo: si alguna quedara
/// abierta, ni siquiera se llegaría a las veinte vueltas.
#[test]
fn parar_y_arrancar_20_veces() {
    let _turn = turn();
    let scene = Arc::new(Mutex::new(Scene { scroll: 5, ..Scene::default() }));
    let (sink, outputs) = unbounded();
    let pipeline = VideoPipeline::spawn(
        Default::default(),
        move || Box::new(SyntheticSource::new(scene)),
        move |output| _ = sink.send(output),
    );
    let cycle = |round: usize| {
        let codec = if round.is_multiple_of(2) { Codec::H264 } else { Codec::Hevc };
        pipeline.send(VideoCommand::Start(EncodeParams { codec, ..PARAMS }));
        let first = next_packet(&outputs);
        assert!(first.keyframe && first.codec == codec, "vuelta {round}");
        for _ in 0..5 {
            next_packet(&outputs);
        }
        pipeline.send(VideoCommand::Stop);
        std::thread::sleep(Duration::from_millis(100));
        while outputs.try_recv().is_ok() {}
    };
    // Las primeras vueltas llenan las reservas del controlador, que a veces hace
    // alguna más tarde y de una sola vez. Una fuga crecería en las dos mitades.
    (0..6).for_each(cycle);
    let start = usage();
    (6..16).for_each(cycle);
    let middle = usage();
    (16..26).for_each(cycle);
    let end = usage();
    println!("{start:?}, {middle:?}, {end:?}");
    let steady = |measure: fn(&Usage) -> usize| {
        let grown = |from: &Usage, to: &Usage| measure(to).saturating_sub(measure(from));
        grown(&start, &middle).min(grown(&middle, &end))
    };
    assert!(steady(|usage| usage.handles as usize) < 5, "deja identificadores abiertos");
    assert!(steady(|usage| usage.memory_mb) < 5, "deja memoria sin liberar");
}

#[derive(Debug)]
struct Usage {
    handles: u32,
    memory_mb: usize,
}

fn usage() -> Usage {
    let mut handles = 0;
    let mut memory = MemoryCounters::default();
    unsafe {
        GetProcessHandleCount(GetCurrentProcess(), &mut handles).unwrap();
        let read =
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size_of::<MemoryCounters>() as u32);
        assert_ne!(read, 0);
    }
    Usage { handles, memory_mb: memory.private_usage >> 20 }
}

/// `PROCESS_MEMORY_COUNTERS_EX`.
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    size: u32,
    page_faults: u32,
    others: [usize; 8],
    private_usage: usize,
}

windows::core::link!("kernel32.dll" "system" fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut MemoryCounters, size: u32) -> i32);
