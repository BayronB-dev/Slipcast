//! Ventana y bandeja en el PC, y el celular visto desde él.
//!
//! Corre sin privilegios: la conexión, la captura y las claves son del servicio, y aquí
//! solo se le pregunta y se le pide por su tubería.
//!
//! - [`link`] y [`pipe`]: conversación con el servicio.
//! - [`app`]: decide qué hacer con lo que llega de todas partes; [`state`], lo que se deduce.
//! - [`screen`] y [`tray`]: bandeja y ventana; [`window`], su forma y su sitio; [`geometry`], sus medidas.
//! - [`toast`]: los avisos de Windows, y los clics en ellos.
//! - [`channel`] y [`flow`]: camino del video y de la entrada del celular; [`speaker`], el del sonido.
//! - [`recorder`]: graba ese celular en video; [`h264`] entiende su imagen, [`aac`] comprime su sonido y [`mp4`] los
//!   junta en un archivo.
//! - [`contract`]: mensajes con la página.
//! - [`cable`]: prepara el celular por USB.
//! - [`report`]: el informe para contar un problema; [`picture`], las capturas; [`shell`], lo que se le pide a Windows.
//! - [`language`]: en qué idioma se dice todo.
#![cfg(windows)]

mod aac;
pub mod app;
pub mod cable;
pub mod channel;
pub mod contract;
pub mod flow;
pub mod geometry;
mod h264;
mod journal;
pub mod language;
pub mod link;
mod mp4;
mod picture;
pub mod pipe;
mod recorder;
mod report;
pub mod screen;
mod shell;
mod speaker;
pub mod state;
pub mod toast;
pub mod tray;
mod window;

use app::{App, Job};
use mirror_proto::ipc::UI_PIPE;
use tauri::{Manager, RunEvent};

/// Arranca solo con la bandeja; así se inicia con Windows, y también cuando se pulsa un aviso con la app cerrada: qué abrir
/// lo dice después el clic.
pub const ONLY_TRAY: &str = "--bandeja";
/// Abre la ventana donde se une el primer celular; así la abre el instalador la primera vez.
pub const PAIR: &str = "--unir";

/// Lo que pide quien abre la app con estos argumentos, también si ya estaba abierta.
fn wanted(args: &[String]) -> Option<Job> {
    let has = |name| args.iter().any(|arg| arg == name);
    match (has(PAIR), has(ONLY_TRAY)) {
        (true, _) => Some(Job::OpenPairing),
        (false, true) => None,
        (false, false) => Some(Job::OpenMain),
    }
}

/// En desarrollo, `MIRROR_PRUEBA=<nombre>` aparta esta copia de la app instalada: otra tubería,
/// otra carpeta de datos y otra instancia única.
fn apart() -> Option<String> {
    std::env::var("MIRROR_PRUEBA").ok().filter(|_| cfg!(debug_assertions))
}

/// WebView2 obedece a estas variables: quien abriera la app con ellas podría manejar sus páginas.
fn forget_webview_orders() {
    for (name, _) in std::env::vars_os() {
        // Para Windows, en estos nombres las mayúsculas y las minúsculas son lo mismo.
        if name.to_string_lossy().to_uppercase().starts_with("WEBVIEW2_") {
            std::env::remove_var(name);
        }
    }
}

pub fn run() -> tauri::Result<()> {
    // En desarrollo las necesita `herramientas/probar-app.py`.
    if !cfg!(debug_assertions) {
        forget_webview_orders();
    }
    let mut context = tauri::generate_context!();
    let mut pipe_name = UI_PIPE.to_owned();
    if let Some(name) = apart() {
        context.config_mut().identifier += &format!(".{name}");
        pipe_name = format!(r"\\.\pipe\slipcast-{name}");
    }
    journal::start(&context.config().identifier);
    let first = wanted(&std::env::args().collect::<Vec<_>>());
    app::with_commands(tauri::Builder::default())
        // Debe ir primero: una segunda copia termina aquí y abre la ventana de la primera.
        .plugin(tauri_plugin_single_instance::init(|handle, args, _| {
            if let (Some(app), Some(job)) = (handle.try_state::<App>(), wanted(&args)) {
                app.push(job);
            }
        }))
        .setup(move |setup| {
            let app = app::start(setup.handle(), &pipe_name)?;
            let clicked = app.clone();
            toast::answer_clicks(move |action| clicked.push(Job::Clicked(action)));
            first.into_iter().for_each(|job| app.push(job));
            setup.manage(app);
            Ok(())
        })
        .build(context)
        .inspect_err(|e| log::error!("la app no arrancó: {e}"))?
        .run(|handle, event| match event {
            // Sin ventanas queda la bandeja; solo «Salir» termina la app.
            RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
            // También al cerrar la sesión de Windows.
            RunEvent::Exit => handle.try_state::<App>().iter().for_each(|app| app.leave()),
            _ => {}
        });
    Ok(())
}

/// Reloj monótono en microsegundos, el mismo que usan el servicio y el agente
/// (QueryPerformanceCounter).
pub fn mono_us() -> u64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    static FREQUENCY: OnceLock<u128> = OnceLock::new();
    let (mut ticks, mut frequency) = (0, 0);
    // Documentados como infalibles desde Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
        let per_second = *FREQUENCY.get_or_init(|| {
            let _ = QueryPerformanceFrequency(&mut frequency);
            frequency.max(1) as u128
        });
        (ticks as u128 * 1_000_000 / per_second) as u64
    }
}

/// Para los hilos por los que pasa el video y la entrada: que un equipo cargado no los retrase.
fn raise_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    // Si no se puede, solo irá un poco más lento.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_argumento_abre_lo_suyo() {
        let wanted = |args: &[&str]| {
            let args: Vec<String> = ["Slipcast.exe"].iter().chain(args).map(ToString::to_string).collect();
            wanted(&args)
        };
        assert!(matches!(wanted(&[]), Some(Job::OpenMain)));
        assert!(matches!(wanted(&["--otra-cosa"]), Some(Job::OpenMain)));
        assert!(wanted(&[ONLY_TRAY]).is_none());
        // Lo que añade Windows cuando la abre por un aviso.
        assert!(wanted(&[ONLY_TRAY, "-Embedding"]).is_none());
        assert!(matches!(wanted(&[PAIR]), Some(Job::OpenPairing)));
        // Quien pide ver algo, lo ve.
        assert!(matches!(wanted(&[ONLY_TRAY, PAIR]), Some(Job::OpenPairing)));
    }

    #[test]
    fn no_atiende_ordenes_ajenas_para_webview2() {
        let names = ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "webview2_prueba", "MIRROR_WEBVIEW2_"];
        names.iter().for_each(|name| std::env::set_var(name, "x"));
        forget_webview_orders();
        assert_eq!(names.map(|name| std::env::var_os(name).is_some()), [false, false, true]);
    }
}
