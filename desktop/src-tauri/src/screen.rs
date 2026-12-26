//! Lo que la app hace en pantalla: bandeja, ventana, avisos y diálogos.

use crate::app::{self, App, Job, MAIN};
use crate::state::Tray;
use crate::toast::{self, Toast, Toaster};
use crate::window::{self, Frame, Settled, HOME_LEAST};
use crate::{picture, report, shell, tray};
use mirror_proto::signal::Alert;
use mirror_proto::{say, DeviceId, Language};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tauri::webview::{PageLoadEvent, PermissionKind, PermissionResponse};
use tauri::{
    AppHandle, DragDropEvent, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const TITLE: &str = "Slipcast";
/// Dónde se recuerda el sitio de la ventana, en la carpeta de ajustes de la app.
const PLACES: &str = ".window-state.json";

/// Ancho y alto de la imagen del celular.
pub type Shape = (u16, u16);
/// Ancho y alto de la ventana por dentro, en píxeles físicos.
pub type Room = (u32, u32);

/// Se llama siempre desde el hilo de la app, que puede esperar. Las pruebas ponen otra.
pub trait Screen: Send {
    fn show_tray(&mut self, tray: Tray);
    /// Aviso de Windows: alguien empezó a usar este PC.
    fn announce(&mut self, name: &str);
    /// Aviso de Windows: hay una versión nueva.
    fn announce_update(&mut self);
    /// Aviso de Windows: la versión `failed` no funcionó, y sigue puesta la `current`.
    fn announce_failure(&mut self, failed: &str, current: &str);
    /// Aviso de Windows: ese celular envió archivos, que están en Descargas. `path`: el último.
    fn files_received(&mut self, from: &str, count: u32, path: &str);
    /// Aviso de Windows: ese celular envió un texto, que ya está en el portapapeles.
    fn text_received(&mut self, from: &str);
    /// Aviso de Windows: una notificación de ese celular, que se llama `from`. Otra con la misma clave la sustituye. Con
    /// `quiet` va al centro de notificaciones, sin cartel ni sonido.
    fn phone_alert(&mut self, id: DeviceId, from: &str, alert: &Alert, quiet: bool);
    /// Esa ya no está en el celular.
    fn phone_alert_gone(&mut self, id: DeviceId, key: u64);
    /// Retira las notificaciones de los celulares que no estén aquí.
    fn keep_alerts(&mut self, phones: &[DeviceId]);
    /// Abre la carpeta de lo que llegó de un celular, desde su aviso.
    fn show_received(&mut self, which: u32);
    /// Y la de lo que se grabó, desde el suyo.
    fn show_filmed(&mut self, which: u32);
    /// La ventana está delante: lo que diga, la persona ya lo está viendo.
    fn is_watched(&self) -> bool;
    /// Abre la ventana o la trae al frente.
    fn open_main(&mut self);
    /// Por encima de las demás, para lo que no puede pasar desapercibido.
    fn keep_main_on_top(&mut self, on: bool);
    /// Además de abrirla, toma el nombre y la forma de un celular. Si va a cambiar a la vista, dice con qué tamaño
    /// queda; con `calm` cambia de golpe.
    fn show_phone(&mut self, name: &str, shape: Shape, calm: bool) -> anyhow::Result<Option<Room>>;
    /// El celular giró o cambió de tamaño.
    fn reshape(&mut self, shape: Shape, calm: bool) -> Option<Room>;
    /// Vuelve el inicio, con la forma y en el sitio que tenía.
    fn show_home(&mut self, calm: bool) -> Option<Room>;
    /// La persona soltó la ventana, o volvió a su tamaño normal.
    fn settle(&mut self, what: Settled);
    /// Pregunta qué archivos enviar. Lo elegido vuelve como [`Job::SendFiles`].
    fn choose_files(&mut self, id: DeviceId, name: &str);
    /// Pregunta dónde guardar el informe. Lo elegido vuelve como [`Job::SaveReport`].
    fn choose_report(&mut self);
    /// Abre algo fuera de la app, con el programa que tenga puesto la persona.
    fn open(&mut self, what: &OsStr) -> io::Result<()>;
    /// Abre la carpeta de un archivo, con él elegido.
    fn show_file(&mut self, path: &Path) -> io::Result<()>;
    /// Aviso de Windows: se guardó el video que se estaba grabando, o qué pasó. `path`: lo que quedó, si quedó algo.
    fn announce_video(&mut self, problem: Option<&str>, path: Option<&Path>);
    /// Lado largo, en píxeles, y cuadros por segundo que conviene pedirle al celular.
    fn wanted(&self) -> (u16, u8);
    /// La ventana se cerró.
    fn main_closed(&mut self);
    /// Guarda dónde está la ventana: la app se va.
    fn remember(&mut self);
}

pub struct TauriScreen<R: Runtime> {
    app: App,
    handle: AppHandle<R>,
    frame: Frame,
    toaster: Toaster,
    on_top: bool,
    choosing: Arc<AtomicBool>,
    /// Con qué dibujar las ventanas. Tauri lo mira una sola vez, al arrancar.
    webview: bool,
}

impl<R: Runtime> TauriScreen<R> {
    pub fn new(handle: &AppHandle<R>, app: App, first: &Tray) -> tauri::Result<Self> {
        tray::start(handle, app.clone(), first)?;
        let webview = tauri::webview_version().is_ok();
        let frame = Frame::new(handle.path().app_config_dir()?.join(PLACES));
        let toaster = Toaster::new(&handle.config().identifier);
        let handle = handle.clone();
        Ok(Self { app, handle, frame, toaster, on_top: false, choosing: Arc::default(), webview })
    }

    /// Antes de cada ventana. Si falta WebView2, Tauri lo diría en inglés y aquí ya no se abriría ninguna, tampoco
    /// después de instalarlo: se explica y se termina, y al volver a abrir Slipcast se mira otra vez.
    fn can_draw(&self) -> bool {
        if !self.webview {
            log::error!("a este Windows le falta WebView2");
            shell::explain_missing_webview();
            self.handle.exit(0);
        }
        self.webview
    }

    fn notify(&mut self, title: &str, body: &str) {
        self.toaster.show(&Toast::own(title, body));
    }

    /// Abre la carpeta de aquello de lo que habla un aviso. `folder`: donde quedan todos los que son como él.
    fn show_place(&self, which: u32, folder: fn() -> io::Result<PathBuf>) {
        if self.toaster.place(which).is_some_and(|path| shell::show_file(path).is_ok()) {
            return;
        }
        // Lo movieron, o el aviso es de antes de abrir la app.
        if let Err(e) = folder().and_then(|folder| shell::open(shell::nearest(&folder).as_os_str())) {
            log::warn!("no se pudo abrir la carpeta de un aviso: {e}");
        }
    }

    /// Un diálogo a la vez, y en su propio hilo: espera a la persona, y la app no puede quedarse esperando con él.
    fn ask(&self, title: String, show: impl FnOnce(rfd::FileDialog) -> Option<Job> + Send + 'static) {
        if self.choosing.swap(true, Ordering::AcqRel) {
            return;
        }
        let parent = self.handle.get_webview_window(MAIN);
        let (app, choosing) = (self.app.clone(), self.choosing.clone());
        thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title(title);
            if let Some(parent) = &parent {
                dialog = dialog.set_parent(parent);
            }
            let chosen = show(dialog);
            choosing.store(false, Ordering::Release);
            chosen.into_iter().for_each(|job| app.push(job));
        });
    }

    /// No llamar desde el hilo principal: WebView2 lo necesita libre.
    fn build_main(&mut self) -> tauri::Result<WebviewWindow<R>> {
        let window = WebviewWindowBuilder::new(&self.handle, MAIN, WebviewUrl::App("index.html".into()))
            .title(TITLE)
            .inner_size(880.0, 580.0)
            .min_inner_size(HOME_LEAST.width, HOME_LEAST.height)
            .center()
            // F5, Ctrl+P y demás son para el celular.
            .browser_accelerator_keys(false)
            .general_autofill_enabled(false)
            .devtools(cfg!(debug_assertions))
            .always_on_top(self.on_top)
            // Hoy WebView2 deja llegar a 127.0.0.1 sin preguntar. Chrome ya lo pide como permiso, y
            // aquí llegaría entre los que no tienen nombre propio.
            .on_permission_request(|_, kind| match kind {
                PermissionKind::Other => PermissionResponse::Allow,
                _ => PermissionResponse::Deny,
            })
            .on_navigation(app::is_own_page)
            .visible(false)
            .on_page_load(|window, page| {
                // Antes de esto solo se vería un rectángulo en blanco.
                if page.event() == PageLoadEvent::Finished {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            })
            .build()?;
        window::paint_wall(&window);
        let (app, asked) = (self.app.clone(), window.clone());
        let minimized = AtomicBool::new(false);
        window.on_window_event(move |event| match event {
            WindowEvent::Resized(_) => {
                let now = asked.is_minimized().unwrap_or_default();
                if minimized.swap(now, Ordering::Relaxed) != now {
                    app.push(Job::Minimized(now));
                }
            }
            WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => app.push(Job::DropTarget(true)),
            WindowEvent::DragDrop(DragDropEvent::Leave) => app.push(Job::DropTarget(false)),
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => app.push(Job::Dropped(paths.clone())),
            WindowEvent::Destroyed => app.push(Job::MainClosed),
            _ => {}
        });
        let app = self.app.clone();
        // Si algo la cerró mientras se creaba, ese aviso ya pasó. Sin él, la app la daría por abierta.
        if let Err(e) = self.frame.take(&window, move |what| app.push(Job::Settled(what))) {
            self.app.push(Job::MainClosed);
            return Err(e);
        }
        Ok(window)
    }

    /// `Some` si ya estaba abierta: viene al frente.
    fn bring(&self) -> Option<WebviewWindow<R>> {
        let window = self.handle.get_webview_window(MAIN)?;
        // Si la página tarda en cargar todavía no se ve, y quien insiste merece ver algo.
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        // Minimizada no tiene forma que cambiar, y el hilo principal tarda un momento en volver a abrirla.
        for _ in 0..50 {
            if !window.is_minimized().unwrap_or_default() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        Some(window)
    }
}

impl<R: Runtime> Screen for TauriScreen<R> {
    fn show_tray(&mut self, tray: Tray) {
        tray::show(&self.handle, self.app.clone(), tray);
    }

    fn announce(&mut self, name: &str) {
        let language = Language::current();
        self.notify(
            &say!(language, "{name} está usando este PC", "{name} is using this PC"),
            language.pick(
                "Abre Slipcast si quieres cortar la sesión.",
                "Open Slipcast if you want to end the session.",
            ),
        );
    }

    fn announce_update(&mut self) {
        let language = Language::current();
        self.notify(
            language.pick("Hay una versión nueva de Slipcast", "A new version of Slipcast is available"),
            language.pick(
                "Ábrelo para ver qué trae e instalarla cuando quieras.",
                "Open it to see what's new and install it whenever you want.",
            ),
        );
    }

    /// Lo mismo que dice la ventana: `updateCard`, en `update.ts`.
    fn announce_failure(&mut self, failed: &str, current: &str) {
        let language = Language::current();
        self.notify(
            &say!(
                language,
                "La versión {failed} no funcionó en este PC",
                "Version {failed} didn't work on this PC"
            ),
            &say!(
                language,
                "Se volvió sola a la {current} y todo sigue como antes.",
                "It went back to {current} on its own, and everything is as it was."
            ),
        );
    }

    fn files_received(&mut self, from: &str, count: u32, path: &str) {
        let which = self.toaster.remember(path.into());
        self.toaster.show(&Toast::files_received(from, count, which));
    }

    fn text_received(&mut self, from: &str) {
        self.toaster.show(&Toast::text_received(from));
    }

    fn phone_alert(&mut self, id: DeviceId, from: &str, alert: &Alert, quiet: bool) {
        // Lo último antes de enseñarla: con Windows bloqueado no se ve nada, ni en la pantalla de bloqueo.
        if toast::is_on_view() {
            self.toaster.show(&Toast::phone_alert(id, from, alert, quiet));
        }
    }

    fn phone_alert_gone(&mut self, id: DeviceId, key: u64) {
        self.toaster.remove_alert(id, key);
    }

    fn keep_alerts(&mut self, phones: &[DeviceId]) {
        self.toaster.keep_alerts(phones);
    }

    fn show_received(&mut self, which: u32) {
        self.show_place(which, picture::downloads);
    }

    fn show_filmed(&mut self, which: u32) {
        self.show_place(which, picture::videos);
    }

    fn is_watched(&self) -> bool {
        self.handle.get_webview_window(MAIN).is_some_and(|window| window.is_focused().unwrap_or_default())
    }

    fn open_main(&mut self) {
        if !self.can_draw() {
            return;
        }
        if self.bring().is_none() {
            if let Err(e) = self.build_main() {
                log::error!("no se pudo abrir la ventana: {e}");
            }
        }
    }

    fn keep_main_on_top(&mut self, on: bool) {
        self.on_top = on;
        if let Some(window) = self.handle.get_webview_window(MAIN) {
            let _ = window.set_always_on_top(on);
        }
    }

    fn show_phone(&mut self, name: &str, shape: Shape, calm: bool) -> anyhow::Result<Option<Room>> {
        anyhow::ensure!(self.can_draw(), "falta WebView2");
        let open = self.bring();
        // Una ventana que se abre sale ya con su forma.
        let smooth = open.is_some() && !calm && window::wants_motion();
        let window = match open {
            Some(window) => window,
            None => self.build_main()?,
        };
        let _ = window.set_title(name);
        Ok(self.frame.show(shape, smooth))
    }

    fn reshape(&mut self, shape: Shape, calm: bool) -> Option<Room> {
        // Si todavía va de camino, sigue: el foco puede no haber llegado aún.
        let watched = self.is_watched() || self.frame.moving();
        self.frame.show(shape, !calm && watched && window::wants_motion())
    }

    fn show_home(&mut self, calm: bool) -> Option<Room> {
        if let Some(window) = self.handle.get_webview_window(MAIN) {
            let _ = window.set_title(TITLE);
        }
        self.frame.leave(!calm && window::wants_motion())
    }

    fn settle(&mut self, what: Settled) {
        self.frame.settle(what, window::wants_motion());
    }

    fn choose_files(&mut self, id: DeviceId, name: &str) {
        self.ask(
            say!(Language::current(), "Elige qué enviar a {name}", "Choose what to send to {name}"),
            move |dialog| dialog.pick_files().map(|paths| Job::SendFiles(id, paths)),
        );
    }

    fn choose_report(&mut self) {
        let language = Language::current();
        self.ask(language.pick("Guardar informe", "Save report").into(), move |dialog| {
            let dialog = dialog
                .set_file_name(report::file_name())
                .add_filter(language.pick("Texto", "Text"), &["txt"]);
            dialog.save_file().map(Job::SaveReport)
        });
    }

    fn open(&mut self, what: &OsStr) -> io::Result<()> {
        shell::open(what)
    }

    fn show_file(&mut self, path: &Path) -> io::Result<()> {
        shell::show_file(path)
    }

    fn announce_video(&mut self, problem: Option<&str>, path: Option<&Path>) {
        let which = path.map(|path| self.toaster.remember(path.into()));
        self.toaster.show(&Toast::video(problem, which));
    }

    fn wanted(&self) -> (u16, u8) {
        (window::wanted_side(&self.handle), window::wanted_fps())
    }

    fn main_closed(&mut self) {
        self.frame.gone();
    }

    fn remember(&mut self) {
        self.frame.remember();
    }
}
