//! Mide la captura y la codificación en este equipo, sin red.
//!
//! No guarda ni muestra nada de lo que hay en pantalla: solo tiempos y tamaños.

use anyhow::{bail, Context, Result};
use crossbeam_channel::unbounded;
use mirror_host::agent::video::capture::Desktop;
use mirror_host::agent::video::source::Source;
use mirror_host::agent::video::synthetic::{Scene, SyntheticSource};
use mirror_host::agent::video::{FrameTrace, VideoCommand, VideoOptions, VideoOutput, VideoPipeline};
use mirror_proto::ipc::EncodeParams;
use mirror_proto::session::{Codec, Quality};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GdiFlush, GetDC, ReleaseDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

const USAGE: &str = "\
Mide desde que Windows presenta un cuadro hasta que sale codificado.

  banco [--segundos 10] [--fps 60] [--codec h264|hevc] [--tasa 20]
        [--ancho 1920] [--alto 1920] [--calidad auto|rapida|nitida] [--monitor 0]
        [--movimiento 165]   cambia un punto casi invisible para que haya cuadros
        [--solo-movimiento]  no mide: solo eso, mientras mide otro programa
        [--sintetico]        usa texto que se desplaza en lugar del escritorio
        [--codificador nvenc|tarjeta|windows] [--grafica warp]";

const GOAL_P50_MS: f64 = 5.0;
const GOAL_P95_MS: f64 = 9.0;

struct Options {
    seconds: f64,
    params: EncodeParams,
    motion_hz: Option<f64>,
    motion_only: bool,
    synthetic: bool,
    video: VideoOptions,
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--ayuda" || arg == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let options = parse(&args).with_context(|| format!("argumentos no válidos\n\n{USAGE}"))?;
    if options.motion_only {
        let _motion = Motion::start(options.motion_hz.unwrap_or(165.0));
        std::thread::sleep(Duration::from_secs_f64(options.seconds));
        return Ok(());
    }

    let (outputs, received) = unbounded();
    let (traces, measured) = unbounded();
    let synthetic = options.synthetic;
    let source = move || -> Box<dyn Source> {
        if synthetic {
            let scene = Scene { scroll: 4, ..Scene::default() };
            Box::new(SyntheticSource::new(Arc::new(Mutex::new(scene))))
        } else {
            Box::new(Desktop::default())
        }
    };
    let launched = Instant::now();
    let pipeline = VideoPipeline::traced(
        options.video,
        source,
        move |output| _ = outputs.send((Instant::now(), output)),
        move |trace| _ = traces.send(trace),
    );
    // Dar tiempo a que caliente, como ocurre en el agente antes de que alguien
    // se conecte.
    std::thread::sleep(Duration::from_secs(2).saturating_sub(launched.elapsed()));
    let _motion = options.motion_hz.map(Motion::start);

    let started = Instant::now();
    pipeline.send(VideoCommand::Start(options.params));
    let deadline = started + Duration::from_secs_f64(options.seconds);
    let mut first_packet = None;
    let mut cursors = 0;
    while let Ok((at, output)) = received.recv_deadline(deadline) {
        match output {
            VideoOutput::Info(info, rect) => println!(
                "Pantalla de {}x{} en ({}, {}) -> {:?} de {}x{} a {} cuadros/s, {:.0} Mbps",
                info.source_width,
                info.source_height,
                rect.left,
                rect.top,
                info.codec,
                info.width,
                info.height,
                info.fps,
                options.params.bitrate_bps as f64 / 1e6
            ),
            VideoOutput::Monitors(list) => {
                for monitor in list {
                    println!(
                        "{}: {}x{} a {} Hz",
                        monitor.name, monitor.width, monitor.height, monitor.refresh_hz
                    );
                }
            }
            VideoOutput::Desktop(state) if state.secure => println!("Aviso: escritorio seguro a la vista"),
            VideoOutput::NoPicture { text, .. } => println!("Aviso: {text}"),
            VideoOutput::Ability(ability) => {
                let using = ability.using.map_or("ninguno".into(), |step| step.name());
                println!("{} ({}): {using}", ability.gpu, ability.driver);
            }
            VideoOutput::Packet(_) => _ = first_packet.get_or_insert(at - started),
            VideoOutput::Cursor { .. } => cursors += 1,
            _ => {}
        }
    }
    drop(pipeline);

    let first = first_packet.context("no salió ningún cuadro")?;
    println!(
        "Primer cuadro a los {:.0} ms de pedirlo; {cursors} avisos de cursor",
        first.as_secs_f64() * 1e3
    );
    report(&measured.try_iter().collect::<Vec<_>>(), options.seconds);
    Ok(())
}

fn report(traces: &[FrameTrace], seconds: f64) {
    let fresh: Vec<&FrameTrace> = traces.iter().filter(|trace| !trace.repeated).collect();
    let bytes: usize = traces.iter().map(|trace| trace.bytes).sum();
    println!(
        "{} cuadros nuevos ({:.1} por segundo), {} repetidos, {} clave; {:.1} Mbps",
        fresh.len(),
        fresh.len() as f64 / seconds,
        traces.len() - fresh.len(),
        traces.iter().filter(|trace| trace.keyframe).count(),
        bytes as f64 * 8.0 / seconds / 1e6
    );
    if fresh.is_empty() {
        println!("La pantalla no cambió: prueba con --movimiento o --sintetico");
        return;
    }
    let line = |name: &str, step: fn(&FrameTrace) -> (u64, u64)| {
        let mut times: Vec<u64> = fresh
            .iter()
            .map(|trace| {
                let (from, to) = step(trace);
                to.saturating_sub(from)
            })
            .collect();
        times.sort_unstable();
        let at = |percent: usize| times[(times.len() - 1) * percent / 100] as f64 / 1e3;
        println!(
            "{name:32} p50 {:6.2}   p95 {:6.2}   p99 {:6.2}   máx {:6.2} ms",
            at(50),
            at(95),
            at(99),
            at(100)
        );
        (at(50), at(95))
    };
    let (p50, p95) = line("De presentado a codificado", |t| (t.presented_us, t.encoded_us));
    line("  Windows lo entrega", |t| (t.presented_us, t.delivered_us));
    line("  encargar la conversión", |t| (t.delivered_us, t.converted_us));
    line("  esperar su turno", |t| (t.converted_us, t.started_us));
    line("  convertir y codificar", |t| (t.started_us, t.encoded_us));
    let met = p50 <= GOAL_P50_MS && p95 <= GOAL_P95_MS;
    println!(
        "Meta de p50 ≤ {GOAL_P50_MS} ms y p95 ≤ {GOAL_P95_MS} ms: {}",
        if met { "se cumple" } else { "NO se cumple" }
    );
}

fn parse(args: &[String]) -> Result<Options> {
    let mut options = Options {
        seconds: 10.0,
        params: EncodeParams {
            codec: Codec::H264,
            max_width: 1920,
            max_height: 1920,
            fps: 60,
            bitrate_bps: 20_000_000,
            monitor: 0,
            audio: false,
            quality: Quality::Auto,
        },
        motion_hz: None,
        motion_only: false,
        synthetic: false,
        video: VideoOptions::default(),
    };
    let mut args = args.iter();
    while let Some(name) = args.next() {
        let flag = match name.as_str() {
            "--sintetico" => Some(&mut options.synthetic),
            "--solo-movimiento" => Some(&mut options.motion_only),
            _ => None,
        };
        if let Some(flag) = flag {
            *flag = true;
            continue;
        }
        let value = args.next().with_context(|| format!("falta el valor de {name}"))?;
        let params = &mut options.params;
        match name.as_str() {
            "--segundos" => options.seconds = value.parse::<f64>()?.clamp(0.5, 60.0),
            "--fps" => params.fps = value.parse()?,
            "--tasa" => params.bitrate_bps = (value.parse::<f64>()? * 1e6) as u32,
            "--ancho" => params.max_width = value.parse()?,
            "--alto" => params.max_height = value.parse()?,
            "--monitor" => params.monitor = value.parse()?,
            "--movimiento" => options.motion_hz = Some(value.parse::<f64>()?.clamp(1.0, 500.0)),
            "--codec" => params.codec = value.parse()?,
            "--codificador" => options.video.only = Some(value.parse()?),
            "--grafica" if value == "warp" => options.video.warp = true,
            "--calidad" => {
                params.quality = match value.as_str() {
                    "auto" => Quality::Auto,
                    "rapida" => Quality::Speed,
                    "nitida" => Quality::Sharp,
                    _ => bail!("calidad desconocida: {value}"),
                }
            }
            _ => bail!("opción desconocida: {name}"),
        }
    }
    Ok(options)
}

/// Obliga a Windows a componer cuadros: una ventana de 16x16 en la esquina, casi
/// transparente, sin foco, que no recibe clics ni sale en la barra de tareas.
struct Motion {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Motion {
    fn start(hz: f64) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            if let Err(error) = animate(hz, &stopped) {
                eprintln!("no se pudo generar movimiento: {error}");
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Motion {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn animate(hz: f64, stop: &AtomicBool) -> windows::core::Result<()> {
    const SIDE: i32 = 16;
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = w!("MirrorBanco");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!(""),
            WS_POPUP,
            GetSystemMetrics(SM_CXSCREEN) - SIDE,
            GetSystemMetrics(SM_CYSCREEN) - SIDE,
            SIDE,
            SIDE,
            None,
            None,
            Some(instance),
            None,
        )?;
        SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA)?;
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let dc = GetDC(Some(window));
        let brushes = [COLORREF(0), COLORREF(0xFFFFFF)].map(|color| CreateSolidBrush(color));
        let area = RECT { left: 0, top: 0, right: SIDE, bottom: SIDE };
        let period = Duration::from_secs_f64(1.0 / hz);
        let mut next = Instant::now();
        for (turn, brush) in brushes.iter().cycle().enumerate() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // Si otra ventana la tapa, Windows deja de componer y parece que se pierden cuadros.
            if turn % 32 == 0 {
                let _ = SetWindowPos(
                    window,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            FillRect(dc, &area, *brush);
            let _ = GdiFlush();
            next = (next + period).max(Instant::now());
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        ReleaseDC(Some(window), dc);
        for brush in brushes {
            let _ = DeleteObject(brush.into());
        }
        DestroyWindow(window)
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, w, l) }
}
