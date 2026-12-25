//! Lo que la app hace en pantalla: bandeja, ventanas, avisos y diálogos.

use crate::app::{self, App, Job, MAIN};
use crate::state::Tray;
use crate::{report, shell, tray, viewer};
use mirror_proto::DeviceId;
use std::ffi::OsStr;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

/// Lo que se recuerda de cada ventana.
pub const REMEMBERED: StateFlags = StateFlags::SIZE.union(StateFlags::POSITION);

/// Ancho y alto de la imagen del celular.
pub type Shape = (u16, u16);

/// Se llama siempre desde el hilo de la app, que puede esperar. Las pruebas ponen otra.
pub trait Screen: Send {
    fn show_tray(&mut self, tray: Tray);
    /// Aviso de Windows: alguien empezó a usar este PC.
    fn announce(&mut self, name: &str);
    /// Aviso de Windows: hay una versión nueva.
    fn announce_update(&mut self);
    /// Aviso de Windows: la versión `failed` no funcionó, y sigue puesta la `current`.
    fn announce_failure(&mut self, failed: &str, current: &str);
    /// La ventana principal está delante: lo que diga, la persona ya lo está viendo.
    fn is_watched(&self) -> bool;
    /// Abre la ventana principal o la trae al frente.
    fn open_main(&mut self);
    /// Por encima de las demás, para lo que no puede pasar desapercibido.
    fn keep_main_on_top(&mut self, on: bool);
    fn open_viewer(&mut self, label: &str, name: &str, shape: Shape) -> anyhow::Result<()>;
    fn focus_viewer(&mut self);
    /// El celular giró o cambió de tamaño.
    fn reshape_viewer(&mut self, shape: Shape);
    fn close_viewer(&mut self);
    /// Pregunta qué archivos enviar. Lo elegido vuelve como [`Job::SendFiles`].
    fn choose_files(&mut self, id: DeviceId, name: &str, over_viewer: bool);
    /// Pregunta dónde guardar el informe. Lo elegido vuelve como [`Job::SaveReport`].
    fn choose_report(&mut self);
    /// Abre algo fuera de la app, con el programa que tenga puesto la persona.
    fn open(&mut self, what: &OsStr) -> io::Result<()>;
    /// Lado largo, en píxeles, y cuadros por segundo que conviene pedirle al celular.
    fn wanted(&self) -> (u16, u8);
    /// Se cerró una ventana: guarda dónde estaba. El complemento solo escribe al salir, y
    /// apagar el PC no siempre le da tiempo.
    fn remember(&mut self);
}

pub struct TauriScreen<R: Runtime> {
    app: App,
    handle: AppHandle<R>,
    viewer: Option<(WebviewWindow<R>, Arc<viewer::Aspect>)>,
    on_top: bool,
    choosing: Arc<AtomicBool>,
    /// Con qué dibujar las ventanas. Tauri lo mira una sola vez, al arrancar.
    webview: bool,
}

impl<R: Runtime> TauriScreen<R> {
    pub fn new(handle: &AppHandle<R>, app: App, first: &Tray) -> tauri::Result<Self> {
        tray::start(handle, app.clone(), first)?;
        let webview = tauri::webview_version().is_ok();
        Ok(Self {
            app,
            handle: handle.clone(),
            viewer: None,
            on_top: false,
            choosing: Arc::default(),
            webview,
        })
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

    fn notify(&self, title: &str, body: &str) {
        if let Err(e) = self.handle.notification().builder().title(title).body(body).show() {
            log::warn!("no se pudo mostrar el aviso: {e}");
        }
    }

    /// Un diálogo a la vez, y en su propio hilo: espera a la persona, y la app no puede quedarse esperando con él.
    fn ask(
        &self,
        over_viewer: bool,
        title: String,
        show: impl FnOnce(rfd::FileDialog) -> Option<Job> + Send + 'static,
    ) {
        if self.choosing.swap(true, Ordering::AcqRel) {
            return;
        }
        let viewer = self.viewer.as_ref().filter(|_| over_viewer).map(|(window, _)| window.clone());
        let parent = viewer.or_else(|| self.handle.get_webview_window(MAIN));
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

    fn build_main(&self) -> tauri::Result<()> {
        let app = self.app.clone();
        let window = WebviewWindowBuilder::new(&self.handle, MAIN, WebviewUrl::App("index.html".into()))
            .title("Slipcast")
            .inner_size(880.0, 580.0)
            .min_inner_size(720.0, 520.0)
            .center()
            .browser_accelerator_keys(cfg!(debug_assertions))
            .devtools(cfg!(debug_assertions))
            .always_on_top(self.on_top)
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
        viewer::paint_wall(&window);
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                app.push(Job::MainClosed);
            }
        });
        viewer::keep_reachable(&window)
    }
}

impl<R: Runtime> Screen for TauriScreen<R> {
    fn show_tray(&mut self, tray: Tray) {
        tray::show(&self.handle, self.app.clone(), tray);
    }

    fn announce(&mut self, name: &str) {
        self.notify(&format!("{name} está usando este PC"), "Abre Slipcast si quieres cortar la sesión.");
    }

    fn announce_update(&mut self) {
        let body = "Ábrelo para ver qué trae e instalarla cuando quieras.";
        self.notify("Hay una versión nueva de Slipcast", body);
    }

    /// Lo mismo que dice la ventana: `updateCard`, en `update.ts`.
    fn announce_failure(&mut self, failed: &str, current: &str) {
        self.notify(
            &format!("La versión {failed} no funcionó en este PC"),
            &format!("Se volvió sola a la {current} y todo sigue como antes."),
        );
    }

    fn is_watched(&self) -> bool {
        self.handle.get_webview_window(MAIN).is_some_and(|window| window.is_focused().unwrap_or_default())
    }

    fn open_main(&mut self) {
        if !self.can_draw() {
            return;
        }
        if let Some(window) = self.handle.get_webview_window(MAIN) {
            // Si la página tarda en cargar todavía no se ve, y quien insiste merece ver algo.
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        } else if let Err(e) = self.build_main() {
            log::error!("no se pudo abrir la ventana: {e}");
        }
    }

    fn keep_main_on_top(&mut self, on: bool) {
        self.on_top = on;
        if let Some(window) = self.handle.get_webview_window(MAIN) {
            let _ = window.set_always_on_top(on);
        }
    }

    fn open_viewer(&mut self, label: &str, name: &str, shape: Shape) -> anyhow::Result<()> {
        anyhow::ensure!(self.can_draw(), "falta WebView2");
        let opened = viewer::open(&self.handle, self.app.clone(), label, name, shape)?;
        // Puede traer el tamaño de la última vez, con otra forma.
        let _ = viewer::refit(&opened.0, shape);
        self.viewer = Some(opened);
        Ok(())
    }

    fn focus_viewer(&mut self) {
        if let Some((window, _)) = &self.viewer {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }

    fn reshape_viewer(&mut self, shape: Shape) {
        if let Some((window, aspect)) = &self.viewer {
            aspect.set(shape);
            if let Err(e) = viewer::refit(window, shape) {
                log::warn!("no se pudo ajustar el visor: {e}");
            }
        }
    }

    fn close_viewer(&mut self) {
        if let Some((window, _)) = self.viewer.take() {
            let _ = window.close();
        }
    }

    fn choose_files(&mut self, id: DeviceId, name: &str, over_viewer: bool) {
        self.ask(over_viewer, format!("Elige qué enviar a {name}"), move |dialog| {
            dialog.pick_files().map(|paths| Job::SendFiles(id, paths))
        });
    }

    fn choose_report(&mut self) {
        self.ask(false, "Guardar informe".into(), |dialog| {
            let dialog = dialog.set_file_name(report::file_name()).add_filter("Texto", &["txt"]);
            dialog.save_file().map(Job::SaveReport)
        });
    }

    fn open(&mut self, what: &OsStr) -> io::Result<()> {
        shell::open(what)
    }

    fn wanted(&self) -> (u16, u8) {
        (viewer::wanted_side(&self.handle), viewer::wanted_fps())
    }

    fn remember(&mut self) {
        let handle = self.handle.clone();
        // Solo en el hilo principal: el complemento bloquea su lista mientras pregunta por cada
        // ventana, y desde otro hilo se quedaría esperando a uno que a su vez espera esa lista
        // para anotar una ventana que se mueve. La app no volvería a responder.
        let _ = self.handle.run_on_main_thread(move || {
            if let Err(e) = handle.save_window_state(REMEMBERED) {
                log::warn!("no se guardó la posición de las ventanas: {e}");
            }
        });
    }
}
