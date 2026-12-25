//! Mediciones del PC entero en este equipo, por 127.0.0.1. No comprueban nada: imprimen
//! cifras. Hay que lanzarlas de una en una y sin depurar:
//!
//! ```text
//! cargo test --release -p mirror-host --test measure -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Transmiten un texto sintético que se desplaza. Con `MIRROR_FUENTE=escritorio`, el
//! escritorio de verdad, con la ventana casi invisible de `banco` para que haya movimiento.
#![cfg(windows)]

mod service_util;

use mirror_core::clock::mono_us;
use mirror_proto::ipc::{UiEvent, UiRequest};
use mirror_proto::session::*;
use mirror_proto::DeviceId;
use mirror_sim::middle::Conditions;
use mirror_sim::{script, Phone, Plan, Spread};
use service_util::*;
use std::process::{Child, Command as Program};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;

const LASTING: u64 = 20;

/// El servicio en marcha, con su agente listo, y un celular emparejado.
struct Rig {
    phone: Phone,
    pc: DeviceId,
    console: Console,
    place: Place,
    motion: Option<Motion>,
}

impl Rig {
    fn new() -> Self {
        let desktop = std::env::var("MIRROR_FUENTE").is_ok_and(|source| source == "escritorio");
        let place = Place::new();
        let console = Console::start(&place, 0, if desktop { &[] } else { &["--sintetico"] });
        let mut phone = Phone::open(None, true).unwrap();
        let pc = phone.pair(&place.ui().invite()).unwrap();
        // La tarjeta gráfica termina de prepararse poco después de arrancar.
        console.agent();
        std::thread::sleep(Duration::from_secs(3));
        println!("fuente: {}", if desktop { "escritorio con movimiento" } else { "texto sintético" });
        Self { phone, pc, console, place, motion: desktop.then(Motion::start) }
    }
}

struct Motion(Child);

impl Motion {
    fn start() -> Self {
        let mut program = Program::new(env!("CARGO_BIN_EXE_banco"));
        Self(program.args(["--solo-movimiento", "--movimiento", "165", "--segundos", "60"]).spawn().unwrap())
    }
}

impl Drop for Motion {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn view(fps: u8) -> ViewRequest {
    ViewRequest { max_fps: fps, ..ViewRequest::new(StreamKind::PcScreen) }
}

fn show(what: &str, times: Option<Spread>) {
    let Some(Spread { p50, p95, p99, max }) = times else { return println!("{what}: sin datos") };
    let ms = |us: u64| us as f64 / 1_000.0;
    println!("{what}: p50 {:.2}, p95 {:.2}, p99 {:.2}, máx {:.2} ms", ms(p50), ms(p95), ms(p99), ms(max));
}

/// Lo que lleva gastado un proceso.
#[derive(Clone, Copy)]
struct Usage {
    at: Instant,
    cpu: Duration,
    cycles: u64,
}

impl Usage {
    fn of(pid: u32) -> Self {
        let time = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) * 100;
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        let mut cycles = 0;
        unsafe {
            let process: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
            GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).unwrap();
            QueryProcessCycleTime(process, &mut cycles).unwrap();
            CloseHandle(process).unwrap();
        }
        Self { at: Instant::now(), cpu: Duration::from_nanos(time(kernel) + time(user)), cycles }
    }
}

/// Procesador y memoria del servicio y del agente mientras pasa algo.
fn spent<T>(what: &str, console: &Console, act: impl FnOnce() -> T) -> T {
    let pids = [console.pid(), console.agent()];
    let before = pids.map(Usage::of);
    let result = act();
    for ((name, pid), before) in ["servicio", "agente"].into_iter().zip(pids).zip(before) {
        let after = Usage::of(pid);
        let time = (after.at - before.at).as_secs_f64();
        println!(
            "{what}, {name}: {:.2} % de un núcleo, {:.1} millones de ciclos por segundo, {} MB",
            (after.cpu - before.cpu).as_secs_f64() * 100.0 / time,
            (after.cycles - before.cycles) as f64 / time / 1e6,
            private_bytes(pid) / 1024 / 1024
        );
    }
    result
}

#[test]
#[ignore = "solo mide"]
fn primer_cuadro() {
    let mut rig = Rig::new();
    let mut plan = Plan::seconds(1);
    plan.view = view(60);
    plan.time = Duration::from_millis(400);
    let (mut connect, mut frame, mut picture) = (Vec::new(), Vec::new(), Vec::new());
    let us = |ms: f64| (ms * 1_000.0) as u64;
    let mut memory = vec![private_bytes(rig.console.agent()) / 1024 / 1024];
    for _ in 0..20 {
        let report = rig.phone.watch(rig.pc, &plan).unwrap();
        connect.push(us(report.connect_ms));
        frame.extend(report.first_frame_ms.map(us));
        picture.extend(report.first_picture_ms.map(us));
        std::thread::sleep(Duration::from_millis(500));
        memory.push(private_bytes(rig.console.agent()) / 1024 / 1024);
    }
    println!("la primera de todas: {:.1} ms", frame[0] as f64 / 1e3);
    show("hasta conectar", Spread::of(connect));
    show("hasta el primer cuadro", Spread::of(frame));
    show("hasta la primera imagen decodificada", Spread::of(picture));
    println!("memoria del agente antes y después de cada sesión: {memory:?} MB");
}

/// La pantalla del celular en la ventana del PC, hasta que el cuadro llega a la interfaz.
/// Incluye lo que tarda en codificar el celular simulado, que lo hace sin ayuda de la GPU.
#[test]
#[ignore = "solo mide"]
fn celular_en_el_pc() {
    let mut rig = Rig::new();
    let ui = rig.place.ui();
    let id = ui.first_device();
    let phone = &mut rig.phone;
    std::thread::scope(|scope| {
        let showing = scope.spawn(|| phone.show(Duration::from_secs(60)).unwrap());
        let asked = Instant::now();
        ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
        let (mut first, mut totals, mut encoding, mut bytes) = (None, Vec::new(), Vec::new(), 0);
        while asked.elapsed() < Duration::from_secs(LASTING) {
            let frame = ui.find(|event| match event {
                UiEvent::PhoneFrame { frame, .. } => Some(frame),
                _ => None,
            });
            first.get_or_insert(asked.elapsed());
            totals.push(mono_us() - frame.capture_us);
            encoding.push(mono_us() - frame.encoded_us);
            bytes += frame.data.len();
        }
        ui.ask(UiRequest::ClosePhone { id });
        let shown = showing.join().unwrap();
        println!(
            "primer cuadro a los {first:?}; {} cuadros de {}, {} KB",
            totals.len(),
            shown.frames,
            bytes / 1024
        );
        show("de capturar a la interfaz", Spread::of(totals));
        show("de llegar al PC a la interfaz", Spread::of(encoding));
    });
}

#[test]
#[ignore = "solo mide"]
fn latencia_y_gasto() {
    let mut rig = Rig::new();
    let quiet = || std::thread::sleep(Duration::from_secs(LASTING));
    spent("en reposo antes de conectar", &rig.console, quiet);
    for fps in [60, 120] {
        // Un clic cada 50 ms, en otro sitio cada vez.
        let mut clicks = String::from("esperar 1000\n");
        for i in 0..(LASTING - 2) * 20 {
            clicks += &format!("puntero 0.{:03} 0.5\nclic izquierdo\nesperar 50\n", i + 100);
        }
        let mut plan = Plan::seconds(LASTING);
        (plan.view, plan.script) = (view(fps), script::parse(&clicks).unwrap());
        let skip = rig.place.log("agente").lines().count();
        // Solo dura un minuto: una para cada medida.
        rig.motion = rig.motion.take().map(|_| Motion::start());
        let (phone, pc) = (&mut rig.phone, rig.pc);
        let report = spent(&format!("a {fps}"), &rig.console, || phone.watch(pc, &plan).unwrap());
        show(&format!("captura a llegada a {fps}"), report.latency_us);
        println!(
            "{} cuadros a {:.1}, {:.1} Mbps, {} claves, {} perdidos, {} errores, hueco máximo {:.1} ms",
            report.frames,
            report.fps,
            report.bitrate_bps as f64 / 1e6,
            report.keyframes,
            report.frames_lost,
            report.decode_errors,
            report.longest_gap_ms
        );
        if report.fps < f64::from(fps) * 0.97 {
            // Puede ser que la pantalla no cambiara: no se envía lo que ya se vio.
            let frames: Vec<_> = report.by_second.iter().map(|second| second.frames).collect();
            println!("  por segundo: {frames:?}");
        }
        let log = rig.place.log("agente");
        let applied = log.lines().skip(skip).filter(|line| line.contains("pulsar Left"));
        let applied = applied.filter_map(|line| line.split("a los ").nth(1)?.split(' ').next()?.parse().ok());
        let applied: Vec<u64> = applied.collect();
        assert_eq!(applied.len(), report.input_sent_us.len(), "faltan clics");
        let times = applied.iter().zip(&report.input_sent_us).map(|(done, sent)| done - sent);
        show(&format!("de pulsar a que el agente lo aplique, a {fps}"), Spread::of(times.collect()));
    }
    std::thread::sleep(Duration::from_secs(2));
    spent("en reposo tras desconectar", &rig.console, quiet);
}

/// Lo que el PC cree de la red en cada segundo, según su propio diagnóstico.
fn diagnoses(place: &Place, watched: &AtomicBool) -> Vec<String> {
    let ui = place.ui();
    let mut told = Vec::new();
    while watched.load(Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        ui.ask(UiRequest::Diagnostics);
        let lines = ui.find(|event| match event {
            UiEvent::Diagnostics(diagnostics) => Some(diagnostics.lines),
            _ => None,
        });
        let interesting = |name: &str| name.ends_with(": red") || name == "Tasa pedida" || name == "Video";
        let lines = lines.into_iter().filter(|(name, _)| interesting(name)).map(|(_, value)| value);
        told.push(lines.collect::<Vec<_>>().join("; "));
    }
    told
}

/// 50 ms de ida y vuelta, 2 % de pérdida y 6 Mbps: unos datos móviles mediocres. Como todo
/// pasa por 127.0.0.1, el PC cree que es la red local y empieza a 20 Mbps, que es peor.
#[test]
#[ignore = "solo mide"]
fn red_mala() {
    let mut rig = Rig::new();
    let conditions =
        Conditions { rtt: Duration::from_millis(50), loss: 0.02, bps: Some(6_000_000), ..Default::default() };
    rig.phone.through(rig.pc, conditions).unwrap();
    for quality in [Quality::Auto, Quality::Speed, Quality::Sharp] {
        let mut plan = Plan::seconds(LASTING);
        plan.view = ViewRequest { quality, ..view(60) };
        let watched = AtomicBool::new(true);
        let (report, told) = std::thread::scope(|scope| {
            let told = scope.spawn(|| diagnoses(&rig.place, &watched));
            let report = rig.phone.watch(rig.pc, &plan).unwrap();
            watched.store(false, Relaxed);
            (report, told.join().unwrap())
        });
        println!(
            "--- {quality:?}: conectar {:.0} ms, primer cuadro {:?} ms",
            report.connect_ms, report.first_frame_ms
        );
        show("captura a llegada", report.latency_us);
        println!(
            "{} cuadros a {:.1}, {:.2} Mbps, {} claves, {} recuperaciones, {} perdidos, {} errores, {} cortes, hueco máximo {:.0} ms",
            report.frames,
            report.fps,
            report.bitrate_bps as f64 / 1e6,
            report.keyframes,
            report.recoveries,
            report.frames_lost,
            report.decode_errors,
            report.interruptions,
            report.longest_gap_ms
        );
        for (at, info) in &report.formats {
            println!("  a los {at:.0} ms: {}x{} a {}", info.width, info.height, info.fps);
        }
        for (i, second) in report.by_second.iter().enumerate() {
            let latency = second.latency_us.unwrap_or_default();
            println!(
                "  s{i:02}: {:3} cuadros, {:5} kbps, p50 {:.0} ms, p95 {:.0} ms | {}",
                second.frames,
                second.kbps,
                latency.p50 as f64 / 1e3,
                latency.p95 as f64 / 1e3,
                told.get(i).map_or("", String::as_str)
            );
        }
        let [up, down] = rig.phone.through(rig.pc, conditions).unwrap().traffic();
        println!("  hacia el PC {up:?}\n  hacia el celular {down:?}");
    }
}
