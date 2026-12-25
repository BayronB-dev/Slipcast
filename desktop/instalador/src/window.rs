//! La ventana. No tiene permisos especiales: pide el trabajo a otro proceso que sí los tiene.

use crate::channel::{give_up, Aftermath, Listener, Message};
use crate::launch::{self, NoPermission, Process};
use crate::obstacle::{self, Obstacle, WEBVIEW_PAGE};
use crate::worker::Order;
use crate::PACKAGE;
use mirror_setup::names::{APP_ID, TRAY_ARG};
use mirror_setup::package::Package;
use mirror_setup::setup::Action;
use mirror_setup::system::System;
use mirror_setup::windows::{system_dir, Windows};
use mirror_setup::{next_action, status};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use tauri::webview::{Color, PageLoadEvent};
use tauri::{Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Marca la segunda vez que se abre, para no repetirlo sin fin si el escritorio también va elevado.
pub const REOPENED: &str = "--otra-vez";
/// Con este argumento la app se abre en la pantalla de unir un celular.
const PAIR_ARG: &str = "--unir";
/// Lo que se espera a ver la app. La primera vez prepara su navegador, y en un disco lento eso tarda.
const HANDOVER: Duration = Duration::from_secs(20);

/// Con qué empieza la página.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Start {
    pub action: &'static str,
    /// La versión que trae este instalador.
    version: Option<String>,
    installed: Option<String>,
    size_mb: u64,
}

impl Start {
    pub fn new(system: &dyn System, package: Option<&Package>) -> io::Result<Self> {
        let status = status(system)?;
        let action = match next_action(status.as_ref(), package) {
            Action::Install => "install",
            Action::Update => "update",
            Action::Repair => "repair",
            Action::Uninstall => "uninstall",
            Action::Newer => "newer",
            Action::Nothing => "nothing",
        };
        Ok(Self {
            action,
            version: package.map(|p| p.version().to_owned()),
            installed: status.map(|s| s.version),
            size_mb: package.map_or(0, |p| p.size().div_ceil(1_000_000)),
        })
    }
}

/// Quien hace el trabajo y va contando cómo va. En las pruebas, alguien que no toca Windows.
pub type Perform = dyn Fn(&WebviewWindow, Order, &dyn Fn(Message)) -> Message + Send + Sync;

/// En las pruebas, la ventana no se ve y la maneja esta función.
pub type Driver = Box<dyn FnOnce(WebviewWindow) + Send>;

struct State {
    perform: Box<Perform>,
    busy: AtomicBool,
    app: PathBuf,
    /// En este PC no había nada: lo que toca al terminar es unir un celular.
    fresh: bool,
}

pub fn run(reopened: bool) -> i32 {
    match open(reopened) {
        Ok(code) => code,
        Err(error) => {
            launch::warn(&format!("No se pudo abrir el instalador.\n\n{error}"));
            1
        }
    }
}

fn open(reopened: bool) -> io::Result<i32> {
    // La página web de la ventana y Slipcast, que se abre desde aquí al final, no deben ir como administrador.
    if !reopened && launch::is_raised()? {
        if launch::as_user(&std::env::current_exe()?, REOPENED, SW_SHOWNORMAL).is_ok() {
            return Ok(0);
        }
        launch::warn(
            "Abre el instalador con doble clic, sin elegir Ejecutar como administrador. Él pedirá permiso \
             cuando haga falta.",
        );
        return Ok(1);
    }
    // Quedarse en la carpeta de Slipcast impediría borrarla.
    std::env::set_current_dir(system_dir()?)?;
    let system = Windows::new()?;
    // Sin paquete, este ejecutable es el desinstalador que se queda en el PC.
    let package = match PACKAGE {
        [] => None,
        bytes => Some(
            Package::open(bytes)
                .map_err(|_| io::Error::other("Está incompleto o dañado. Usa otra copia."))?,
        ),
    };
    match package {
        // Quien quiere quitarlo ya lo tenía funcionando: solo puede faltar con qué dibujar la ventana.
        None if !obstacle::has_webview() => return Ok(uninstall_without_window()),
        None => {}
        Some(_) => {
            if let Some(obstacle) = obstacle::find() {
                return explain(obstacle).map(|()| 1);
            }
        }
    }
    let start = Start::new(&system, package.as_ref())?;
    show(start, system.paths().app(), Box::new(elevated), None).map_err(io::Error::other)
}

fn explain(obstacle: Obstacle) -> io::Result<()> {
    match obstacle {
        Obstacle::OldWindows | Obstacle::Arm => launch::warn(obstacle.text()),
        Obstacle::NoWebView => {
            if launch::ask(obstacle.text()) {
                launch::page(WEBVIEW_PAGE)?;
            }
        }
    }
    Ok(())
}

/// Lo mismo que hace la ventana al desinstalar, con dos avisos de Windows.
fn uninstall_without_window() -> i32 {
    if !launch::ask("¿Quitar Slipcast de este PC? Tu celular dejará de verlo y de manejarlo.") {
        return 0;
    }
    let ask = |arguments: &str| launch::as_admin(HWND::default(), arguments);
    match delegate(Order::Uninstall { keep: false }, &|_| {}, ask) {
        Message::Done { note } => {
            remove_user_data();
            let gone = "Slipcast ya no está en este PC.";
            launch::tell(&note.map_or(gone.to_owned(), |note| format!("{gone}\n\n{note}")));
            0
        }
        // Dijo que no en el aviso de Windows.
        Message::Refused => 0,
        Message::Progress { .. } | Message::Failed { .. } => {
            launch::warn("No se pudo quitar Slipcast. Reinicia el PC y vuelve a intentarlo.");
            1
        }
    }
}

/// Muestra la ventana y vuelve al cerrarla.
pub fn show(start: Start, app: PathBuf, perform: Box<Perform>, driver: Option<Driver>) -> tauri::Result<i32> {
    let visible = driver.is_none();
    let profile = std::env::temp_dir().join(format!("Slipcast-Instalador-{}", std::process::id()));
    let script = format!("window.__START__ = {};", serde_json::to_string(&start)?);
    let fresh = start.action == "install";
    let data = profile.clone();
    let code = tauri::Builder::default()
        .manage(State { perform, busy: AtomicBool::new(false), app, fresh })
        .invoke_handler(tauri::generate_handler![work, open_app, close])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<State>().busy.load(Ordering::Relaxed) {
                    api.prevent_close();
                }
            }
        })
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Slipcast")
                .inner_size(440.0, 560.0)
                .resizable(false)
                .maximizable(false)
                .center()
                .visible(false)
                .focused(visible)
                .skip_taskbar(!visible)
                .data_directory(data)
                .browser_accelerator_keys(false)
                .initialization_script(script)
                .on_page_load(move |window, page| {
                    if visible && page.event() == PageLoadEvent::Finished {
                        let _ = window.show();
                    }
                })
                .build()?;
            // `mesa`, el color medio de la pared: que no asome un instante en blanco antes de la página.
            let wall = match window.theme()? {
                Theme::Dark => Color(0x2A, 0x27, 0x43, 0xFF),
                _ => Color(0xF4, 0xEB, 0xF3, 0xFF),
            };
            window.set_background_color(Some(wall))?;
            if let Some(driver) = driver {
                std::thread::spawn(move || driver(window));
            }
            Ok(())
        })
        .build(tauri::generate_context!())?
        .run_return(|_, _| {});
    remove(&profile);
    Ok(code)
}

/// Hace el trabajo y lo que toca después, ya sin permisos especiales. Devuelve cómo terminó.
#[tauri::command]
async fn work(window: WebviewWindow, order: Order, progress: Channel<Message>) -> Result<Message, String> {
    let run = move || {
        let state = window.state::<State>();
        if state.busy.swap(true, Ordering::Relaxed) {
            return Err("ya hay un trabajo en marcha".to_owned());
        }
        let outcome = (state.perform)(&window, order, &|message| drop(progress.send(message)));
        state.busy.store(false, Ordering::Relaxed);
        match (&outcome, order) {
            (Message::Done { .. }, Order::Uninstall { .. }) => remove_user_data(),
            (Message::Done { .. }, Order::Install) if state.fresh => hand_over(&window, &state.app),
            // El trabajo cierra la app: hay que devolver la bandeja, sea la versión nueva o la de antes.
            (Message::Done { .. } | Message::Failed { .. }, _) => drop(launch(&state.app, &[TRAY_ARG])),
            _ => {}
        }
        Ok(outcome)
    };
    tauri::async_runtime::spawn_blocking(run).await.map_err(|error| error.to_string())?
}

/// Abre la app para unir un celular y, en cuanto se ve, cierra esta ventana. Si no llega a verse, aquí
/// siguen los botones para abrirla.
fn hand_over(window: &WebviewWindow, app: &Path) {
    let Ok(mut opened) = launch(app, &[PAIR_ARG]) else { return };
    let window = window.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < HANDOVER {
            // Si ya había otra abierta, esta le pasa el encargo y termina.
            let ended = opened.try_wait().ok().flatten();
            if ended.is_some_and(|code| code.success()) || launch::has_window(opened.id()) {
                let _ = window.close();
            }
            if ended.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[tauri::command]
fn open_app(window: WebviewWindow) -> Result<(), String> {
    let state = window.state::<State>();
    let arguments: &[&str] = if state.fresh { &[PAIR_ARG] } else { &[] };
    launch(&state.app, arguments).map_err(|error| error.to_string())?;
    window.close().map_err(|error| error.to_string())
}

#[tauri::command]
fn close(window: WebviewWindow) -> Result<(), String> {
    window.close().map_err(|error| error.to_string())
}

fn launch(app: &Path, arguments: &[&str]) -> io::Result<Child> {
    Command::new(app).args(arguments).current_dir(system_dir()?).spawn()
}

/// Pide el trabajo a un proceso con permisos y espera a que termine.
fn elevated(window: &WebviewWindow, order: Order, progress: &dyn Fn(Message)) -> Message {
    let handle = window.hwnd().map_or(HWND::default(), |handle| HWND(handle.0));
    delegate(order, progress, |arguments| launch::as_admin(handle, arguments))
}

/// Abre con `launch` el proceso que hará el trabajo y escucha lo que cuente hasta que termine.
pub fn delegate(
    order: Order,
    progress: &dyn Fn(Message),
    launch: impl FnOnce(&str) -> Result<Process, NoPermission>,
) -> Message {
    let failed =
        |text: &str, cause: io::Error| Message::failed(text, Some(cause.to_string()), Aftermath::Untouched);
    let listener = match Listener::new() {
        Ok(listener) => listener,
        Err(error) => return failed("No se pudo preparar la instalación.", error),
    };
    let name = listener.name().to_owned();
    let (sender, messages) = channel();
    std::thread::spawn(move || listener.listen(|message| drop(sender.send(message))));
    let process = match launch(&format!("{} {name}", order.flag())) {
        Ok(process) => process,
        Err(no_permission) => {
            give_up(&name);
            return match no_permission {
                NoPermission::Refused => Message::Refused,
                NoPermission::Failed(error) => failed("Windows no pudo pedir el permiso.", error),
            };
        }
    };
    loop {
        match messages.recv_timeout(Duration::from_millis(300)) {
            Ok(message @ Message::Progress { .. }) => progress(message),
            Ok(last) => return last,
            // Si terminó sin llegar a conectarse, nadie más va a avisar.
            Err(RecvTimeoutError::Timeout) if process.exit_code().is_some() => give_up(&name),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let code = process.exit_code().map(|code| format!("código {code:#x}"));
                let text = "La instalación se cerró antes de terminar.";
                return Message::failed(text, code, Aftermath::Damaged);
            }
        }
    }
}

/// Lo que la app guardó en la cuenta de este usuario: tamaño de la ventana y caché.
fn remove_user_data() {
    for folder in ["LOCALAPPDATA", "APPDATA"].into_iter().filter_map(std::env::var_os) {
        remove(&Path::new(&folder).join(APP_ID));
    }
}

/// Los procesos de la página web tardan un momento en soltar sus archivos.
fn remove(folder: &Path) {
    for _ in 0..30 {
        match fs::remove_dir_all(folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(100))
            }
            _ => return,
        }
    }
}
