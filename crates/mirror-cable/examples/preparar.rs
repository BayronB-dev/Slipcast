//! Prepara a mano el celular que se conecte por cable, o un televisor por la red, con el adb de verdad.
//!
//! ```text
//! cargo run -p mirror-cable --example preparar -- --adb RUTA\adb.exe [--apk RUTA\Slipcast.apk]
//!     [--televisor IP:PUERTO [--codigo NNNNNN]]
//!     [--invitacion SLIPCAST1:…] [--datos CARPETA] [--detalle]
//! ```
//!
//! `--televisor` y `--codigo` son los que enseña en Depuración inalámbrica > Vincular dispositivo con un
//! código de vinculación; la siguiente vez ya no hace falta el código.
//!
//! Sin `--apk` solo dice qué equipo hay, sin cambiarle nada. Sin `--invitacion` la pide cuando hace falta:
//! vence a los 120 s, así que conviene generarla en ese momento con `slipcast-host emparejar --cable`. Este
//! programa no habla con el servicio: si se aceptó el aviso de Windows, se lo cuenta quien lo usa.
//!
//! Con `--detalle` muestra lo que contesta el celular a cada orden; lo que diga el propio servidor de adb
//! queda en `adb.log`, en la carpeta de datos.

use mirror_cable::{
    Cable, CableError, Connected, Detection, Door, Help, Item, News, Order, Phone, Report, Role, Step,
    Television,
};
use std::io::{stdin, stdout, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn main() {
    let detailed = std::env::args().any(|arg| arg == "--detalle");
    let level = if detailed { log::LevelFilter::Debug } else { log::LevelFilter::Warn };
    let _ = log::set_logger(&Notes).map(|()| log::set_max_level(level));
    if let Err(why) = run() {
        eprintln!("\n{why}");
        std::process::exit(1);
    }
}

/// Muestra lo que anota la biblioteca.
struct Notes;

impl log::Log for Notes {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        eprintln!("    · {}", record.args());
    }

    fn flush(&self) {}
}

fn run() -> Result<(), String> {
    let adb = option("--adb").ok_or("Falta --adb con la ruta de adb.exe.")?;
    let data = option("--datos").map_or_else(|| std::env::temp_dir().join("mirror-cable"), PathBuf::from);
    let never = AtomicBool::new(false);
    let adb = PathBuf::from(adb);
    let (cable, phone, role) = match option("--televisor") {
        Some(address) => {
            let tv = Television::parse(&address, option("--codigo").as_deref()).map_err(text)?;
            let cable = Cable::open_by_network(&adb, &data, &never).map_err(text)?;
            let name = cable.accept(&tv, &never).map_err(text)?;
            if tv.code.is_some() {
                println!("El televisor aceptó a este PC. Buscando por dónde conectar…");
            }
            let phone = cable.reach(&tv, name.as_deref(), &never).map_err(text)?;
            (cable, phone, Role::Helper)
        }
        None => {
            let cable = Cable::open(&adb, &data, &never).map_err(text)?;
            let phone = wait_for_phone(&cable, &never)?;
            (cable, phone, Role::Phone)
        }
    };
    println!("Equipo: {} con Android {} (API {})", phone.model, phone.android, phone.sdk);
    let Some(apk) = option("--apk").map(PathBuf::from) else {
        println!("Sin --apk no se cambia nada.");
        return Ok(());
    };

    let mut order = Order { serial: &phone.serial, apk: &apk, replace: false, role, cancel: &never };
    let report = loop {
        match prepare(&cable, &order) {
            Err(why @ CableError::SignatureMismatch)
                if ask(&format!("\n{why}\n¿Borrarla? (s/n) ")) == "s" =>
            {
                order.replace = true;
            }
            result => break result.map_err(text)?,
        }
    };

    println!("\nSlipcast {} en {}:", report.app_version, report.phone.model);
    for check in &report.checks {
        println!("  {} {}", if check.problem.is_none() { "sí" } else { "NO" }, title(check.item));
        if let Some(problem) = &check.problem {
            println!("     {problem}");
        }
    }
    println!("{}", if report.ready() { "Todo listo." } else { "Falta algo." });
    Ok(())
}

fn wait_for_phone(cable: &Cable, cancel: &AtomicBool) -> Result<Phone, String> {
    let mut shown = None;
    loop {
        let found = cable.detect(cancel).map_err(text)?;
        if let Detection::One(Connected::Ready(phone)) = found {
            return Ok(phone);
        }
        if shown.as_ref() != Some(&found) {
            if let Some(help) = found.help() {
                println!("{}", with_steps(help));
            }
            shown = Some(found);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Lo que pasa en Windows, contado por la persona.
#[derive(Default)]
struct ByHand {
    told: bool,
}

impl Door for ByHand {
    fn invite(&mut self) -> Result<String, String> {
        match option("--invitacion").unwrap_or_else(|| ask("Pega la invitación y pulsa Intro: ")) {
            text if text.is_empty() => Err("No se dio ninguna invitación.".into()),
            text => Ok(text),
        }
    }

    fn news(&mut self, limit: Duration) -> Option<News> {
        if std::mem::replace(&mut self.told, true) {
            std::thread::sleep(limit);
            return None;
        }
        let answer = ask("Acepta el aviso de Windows y pulsa Intro. Si no sale ninguno, escribe «no»: ");
        (answer != "no").then_some(News::Joined)
    }
}

fn prepare(cable: &Cable, order: &Order) -> Result<Report, CableError> {
    cable.prepare(order, ByHand::default(), |progress| {
        let step = match progress.step {
            Step::Find => "Comprobando el equipo",
            Step::Install => "Instalando Slipcast",
            Step::Grant => "Concediendo permisos",
            Step::Pair => "Uniendo",
        };
        println!("{step}… {}", progress.hint.unwrap_or_default());
    })
}

fn title(item: Item) -> &'static str {
    match item {
        Item::Accessibility => "Manejar el celular",
        Item::Capture => "Mostrar la pantalla sin preguntar",
        Item::Windows => "Mostrarla sin tocar el celular",
        Item::Keyboard => "Escribir desde el PC",
        Item::Notifications => "Notificaciones",
        Item::Battery => "Sin ahorro de batería",
        Item::SecureSettings => "Repararse solo",
        Item::Sound => "Oírlo en el PC",
        Item::Pairing => "Unido a este PC",
        Item::Unused => "En marcha aunque nadie la abra",
        Item::Standby => "Con red al apagarse",
        Item::Helper => "Como ayudante",
    }
}

/// El valor que sigue a `name` en la línea de órdenes.
fn option(name: &str) -> Option<String> {
    std::env::args().skip_while(|arg| arg != name).nth(1)
}

fn ask(question: &str) -> String {
    print!("{question}");
    let _ = stdout().flush();
    let mut answer = String::new();
    let _ = stdin().read_line(&mut answer);
    answer.trim().to_owned()
}

fn with_steps(help: Help) -> String {
    let steps = help.steps.iter().enumerate().map(|(n, step)| format!("\n  {}. {step}", n + 1));
    help.text.to_owned() + &steps.collect::<String>()
}

fn text(error: CableError) -> String {
    error.help().map_or_else(|| error.to_string(), with_steps)
}
