//! Para comprobar a mano, con alguien delante, que la ventana no se queda detrás tras el permiso de Windows y que al
//! terminar es Slipcast quien queda delante. Pide el permiso de verdad y no instala nada.
//!
//! ```bash
//! bash scripts/turno.sh cargo cargo build -p mirror-instalador --example foco
//! ```
//!
//! Se abre con doble clic. Lo que mide queda en `foco.txt`, a su lado.
#![windows_subsystem = "windows"]

use mirror_instalador::channel::Message;
use mirror_instalador::window::{ask_permission, show, Start};
use mirror_instalador::worker::Order;
use mirror_setup::fake::Fake;
use mirror_setup::package::{write_package, Package};
use std::io::Write;
use std::time::{Duration, Instant};
use tauri::WebviewWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

fn main() {
    let exe = std::env::current_exe().unwrap();
    // Slipcast es otro programa, y así lo distingue el instalador.
    let app = exe.with_file_name("foco-app.exe");
    match std::env::args().nth(1).as_deref() {
        // El que tiene permisos: no hace nada.
        Some("--nada") => return std::thread::sleep(Duration::from_secs(3)),
        // Slipcast, que tarda un poco en verse.
        Some(_) => {
            std::thread::sleep(Duration::from_secs(1));
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(4));
                note("Slipcast ya abierto", in_front());
                std::process::exit(0);
            });
        }
        None => {
            let _ = std::fs::remove_file(exe.with_file_name("foco.txt"));
            std::fs::copy(&exe, &app).unwrap();
        }
    }
    let mut package = Vec::new();
    write_package("0.0.0", &[("slipcast-host.exe", b"x"), ("Slipcast.exe", b"app")], &mut package).unwrap();
    let start = Start::new(&Fake::default(), Package::open(&package).ok().as_ref()).unwrap();
    show(start, app, Box::new(work), None).unwrap();
}

fn work(window: &WebviewWindow, _: Order, progress: &dyn Fn(Message)) -> Message {
    let begun = Instant::now();
    let accepted = ask_permission(window, "--nada").is_ok();
    note(&format!("contestado a los {} ms", begun.elapsed().as_millis()), in_front());
    if !accepted {
        return Message::Refused;
    }
    for percent in 1..=20 {
        progress(Message::Progress { text: "Midiendo el foco".into(), percent: percent * 5 });
        std::thread::sleep(Duration::from_millis(100));
    }
    note("dos segundos después", in_front());
    Message::done()
}

/// Si la ventana con la que está la persona es de este proceso.
fn in_front() -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

fn note(when: &str, good: bool) {
    let path = std::env::current_exe().unwrap().with_file_name("foco.txt");
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    writeln!(file, "{} {when}", if good { "bien " } else { "DETRÁS" }).unwrap();
}
