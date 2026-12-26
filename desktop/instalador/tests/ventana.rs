//! La ventana de verdad, con su página dentro de WebView2, pero invisible y con un Windows de
//! mentira detrás: comprueba que la página y Rust se entienden, y que al terminar se abre la app como toca.
//! No muestra nada en pantalla.
//!
//! Este mismo ejecutable hace de todo: se abre a sí mismo una vez por caso, porque un proceso solo puede
//! tener un bucle de ventanas, y el instalador lo abre como si fuera la app.

use mirror_instalador::channel::Message;
use mirror_instalador::window::{show, Start};
use mirror_instalador::worker::{perform, Order};
use mirror_proto::Language;
use mirror_setup::fake::Fake;
use mirror_setup::package::{write_package, Package};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::WebviewWindow;

const READ: &str = r#"[document.body.dataset.estado, ...document.querySelectorAll("h1, .cuerpo, .cambios b, .boton, .avance")]
    .map((e) => e.hidden ? "-" : e.textContent ?? e).join(" | ")"#;

/// Lo que se lee en la página, en una línea. Vacío si todavía no responde.
fn read(window: &WebviewWindow) -> String {
    let (sender, answer) = channel();
    window.eval_with_callback(READ, move |json| drop(sender.send(json))).unwrap();
    let json = answer.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    serde_json::from_str(&json).unwrap_or_default()
}

fn wait_for(window: &WebviewWindow, text: &str) -> String {
    let begun = Instant::now();
    loop {
        let now = read(window);
        if now.contains(text) {
            return now;
        }
        if begun.elapsed() > Duration::from_secs(20) {
            eprintln!("esperaba «{text}» y hay «{now}»");
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn click(window: &WebviewWindow, selector: &str) {
    window.eval(format!("document.querySelector('{selector}').click()")).unwrap();
}

/// Lo que se cuenta de Slipcast antes de instalarlo la primera vez.
const CHANGES: [&str; 4] = ["Arranca con Windows", "manejar todo el PC", "en tu router", "Una vez al día"];

/// En un PC donde no estaba. Después de instalar no hay que pulsar nada más: se cierra sola.
fn install(window: WebviewWindow) {
    let first = wait_for(&window, "Instala Slipcast en este PC");
    assert!(first.starts_with("inicio") && first.contains("| Instalar |"), "{first}");
    // Antes de pulsar nada, dice todo lo que va a hacer por su cuenta.
    for change in CHANGES {
        assert!(first.contains(change), "{change}: {first}");
    }
    assert!(!window.is_visible().unwrap());
    click(&window, ".boton");
    wait_for(&window, "Falta tu permiso");
    click(&window, ".boton");
    let working = wait_for(&window, " %");
    assert!(working.starts_with("trabajando | Instalando Slipcast"), "{working}");
    // Con el trabajo a medias no se deja cerrar.
    window.close().unwrap();
    wait_for(&window, " %");
}

/// Lo mismo, para quien lee inglés. Lo que escribe la página y lo que cuenta quien instala, sin mezclar.
fn install_in_english(window: WebviewWindow) {
    let first = wait_for(&window, "Install Slipcast on this PC");
    assert!(first.contains("| Install |") && first.contains("Starts with Windows"), "{first}");
    click(&window, ".boton");
    wait_for(&window, "Your permission is needed");
    click(&window, ".boton");
    let working = wait_for(&window, "Copying files");
    assert!(working.starts_with("trabajando | Installing Slipcast"), "{working}");
}

/// En uno que ya lo tenía. Se queda a la vista hasta que la persona la cierre.
fn update(window: WebviewWindow) {
    let first = wait_for(&window, "Actualiza Slipcast");
    // Lo que hace por su cuenta ya se contó al instalarlo.
    assert!(CHANGES.iter().all(|change| !first.contains(change)), "{first}");
    click(&window, ".boton");
    wait_for(&window, "Falta tu permiso");
    click(&window, ".boton");
    wait_for(&window, "Slipcast está al día");
    std::thread::sleep(Duration::from_millis(500));
    assert!(read(&window).contains("Slipcast está al día"), "se cerró sola");
    click(&window, ".accion");
}

/// Dónde anota con qué argumentos lo abrieron, cuando hace de la app.
const OPENED: &str = "MIRROR_ABIERTA";

fn main() {
    let asked = std::env::args().nth(1).unwrap_or_default();
    match asked.as_str() {
        "--unir" | "--bandeja" => {
            let file = std::env::var_os(OPENED).expect("solo lo abre el instalador");
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
            writeln!(file, "{asked}").unwrap();
        }
        "instalar" => run(true, install),
        "actualizar" => run(false, update),
        "en-ingles" => {
            Language::En.speak();
            run(true, install_in_english);
        }
        _ => {
            for (case, opens) in
                [("instalar", "--unir"), ("actualizar", "--bandeja"), ("en-ingles", "--unir")]
            {
                let name = format!("mirror-abierta-{}-{case}.txt", std::process::id());
                let file: PathBuf = std::env::temp_dir().join(name);
                let mut child = Command::new(std::env::current_exe().unwrap());
                let status = child.arg(case).env(OPENED, &file).status().unwrap();
                let opened = std::fs::read_to_string(&file).unwrap_or_default();
                let _ = std::fs::remove_file(&file);
                assert!(status.success(), "{case}");
                assert_eq!(opened.lines().collect::<Vec<_>>(), [opens], "{case}");
            }
            println!("la ventana y la página se entienden");
        }
    }
}

fn run(fresh: bool, driver: fn(WebviewWindow)) {
    // Si algo se atasca, el bucle de eventos no termina solo.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        eprintln!("la ventana no terminó a tiempo");
        std::process::exit(1);
    });
    let host = vec![7u8; 400_000];
    let pack = |version: &str| {
        let mut package = Vec::new();
        write_package(version, &[("slipcast-host.exe", &host), ("Slipcast.exe", b"app")], &mut package)
            .unwrap();
        package
    };
    let (old, package) = (pack("0.1.0"), pack("0.2.0"));

    // El Windows de mentira no se puede compartir entre hilos: vive en el suyo y recibe órdenes.
    let (orders, inbox) = channel::<(Order, std::sync::mpsc::Sender<Message>)>();
    let (ready, start) = channel();
    let (result, running) = channel();
    std::thread::spawn(move || {
        let fake = Fake::default();
        if !fresh {
            assert_eq!(perform(&fake, Order::Install, &old, &mut |_| {}), Message::done());
        }
        ready.send(Start::new(&fake, Package::open(&package).ok().as_ref()).unwrap()).unwrap();
        for (order, reply) in inbox {
            let last = perform(&fake, order, &package, &mut |progress| {
                reply.send(progress.into()).unwrap();
                // Despacio, para poder ver el progreso en la página.
                std::thread::sleep(Duration::from_millis(40));
            });
            result.send(fake.running_version()).unwrap();
            reply.send(last).unwrap();
        }
    });

    let orders = Mutex::new(orders);
    let asked = AtomicBool::new(false);
    let work = move |_: &WebviewWindow, order, progress: &dyn Fn(Message)| {
        if !asked.swap(true, Ordering::Relaxed) {
            return Message::Refused;
        }
        let (reply, messages) = channel();
        orders.lock().unwrap().send((order, reply)).unwrap();
        loop {
            match messages.recv().unwrap() {
                message @ Message::Progress { .. } => progress(message),
                last => return last,
            }
        }
    };
    let app = std::env::current_exe().unwrap();
    let code = show(start.recv().unwrap(), app, Box::new(work), Some(Box::new(driver))).unwrap();
    assert_eq!(code, 0);
    assert!(running.try_iter().last() == Some(Some(host)), "el servicio de mentira quedó en marcha");
    let profile = std::env::temp_dir().join(format!("Slipcast-Instalador-{}", std::process::id()));
    assert!(!profile.exists(), "deja su carpeta temporal");
}
