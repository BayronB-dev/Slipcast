//! Ventana del visor: sin marco, siempre con la forma del celular y gira con él.

use crate::app::{self, App, Job};
use crate::geometry::{self, Rect, Size};
use crate::screen::Shape;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::webview::{Color, PageLoadEvent, PermissionKind, PermissionResponse};
use tauri::{
    AppHandle, DragDropEvent, Monitor, PhysicalPosition, PhysicalSize, Runtime, Theme, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, VREFRESH};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, WM_NCDESTROY, WM_SIZING};

/// Parte del alto de la pantalla que ocupa la primera vez.
const FIRST_HEIGHT: f64 = 0.82;

/// Ancho entre alto de la imagen. Lo lee Windows mientras se arrastra un borde.
#[derive(Default)]
pub struct Aspect(AtomicU64);

impl Aspect {
    pub fn set(&self, (width, height): Shape) {
        let aspect = width.max(1) as f64 / height.max(1) as f64;
        self.0.store(aspect.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Crea la ventana. No llamar desde el hilo principal: WebView2 lo necesita libre.
pub fn open<R: Runtime>(
    handle: &AppHandle<R>,
    app: App,
    label: &str,
    name: &str,
    shape: Shape,
) -> tauri::Result<(WebviewWindow<R>, Arc<Aspect>)> {
    let (area, scale) =
        handle.primary_monitor()?.map_or((Size { width: 1280.0, height: 720.0 }, 1.0), |monitor| {
            let size = monitor.work_area().size;
            (Size { width: size.width as f64, height: size.height as f64 }, monitor.scale_factor())
        });
    let size = geometry::fit(shape, area.height * FIRST_HEIGHT, geometry::layout().around(scale), area);
    let window = WebviewWindowBuilder::new(handle, label, WebviewUrl::App("viewer.html".into()))
        .title(name)
        .inner_size(size.width / scale, size.height / scale)
        .min_inner_size(200.0, 200.0)
        .center()
        .decorations(false)
        .maximizable(false)
        // F5, Ctrl+P y demás son para el celular.
        .browser_accelerator_keys(false)
        .general_autofill_enabled(false)
        .devtools(cfg!(debug_assertions))
        // Hoy WebView2 deja llegar a 127.0.0.1 sin preguntar. Chrome ya lo pide como permiso, y
        // aquí llegaría entre los que no tienen nombre propio.
        .on_permission_request(|_, kind| match kind {
            PermissionKind::Other => PermissionResponse::Allow,
            _ => PermissionResponse::Deny,
        })
        .on_navigation(app::is_own_page)
        .visible(false)
        .on_page_load(|window, page| {
            if page.event() == PageLoadEvent::Finished {
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .build()?;
    paint_wall(&window);

    let (own, asked, closed) = (label.to_owned(), window.clone(), app.clone());
    let minimized = AtomicBool::new(false);
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) => {
            let now = asked.is_minimized().unwrap_or_default();
            if minimized.swap(now, Ordering::Relaxed) != now {
                app.push(Job::ViewerMinimized(now));
            }
        }
        WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => app.push(Job::DropTarget(true)),
        WindowEvent::DragDrop(DragDropEvent::Leave) => app.push(Job::DropTarget(false)),
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => app.push(Job::Dropped(paths.clone())),
        WindowEvent::Destroyed => app.push(Job::ViewerClosed(own.clone())),
        _ => {}
    });
    // Si algo la cerró mientras se creaba, ese aviso ya pasó. Sin él, la app la daría por abierta y
    // no volvería a abrir ninguna.
    if window.hwnd().is_err() {
        closed.push(Job::ViewerClosed(label.into()));
    }
    let aspect = Arc::new(Aspect::default());
    aspect.set(shape);
    keep_shape(&window, aspect.clone())?;
    Ok((window, aspect))
}

/// `mesa`, el color medio de la pared: una ventana se ve unas centésimas antes que su página, y de noche ese
/// blanco es un destello.
pub fn paint_wall<R: Runtime>(window: &WebviewWindow<R>) {
    let wall = match window.theme() {
        Ok(Theme::Dark) => Color(0x2A, 0x27, 0x43, 0xFF),
        _ => Color(0xF4, 0xEB, 0xF3, 0xFF),
    };
    let _ = window.set_background_color(Some(wall));
}

/// Ajusta la ventana a otra forma sin cambiar el tamaño de lo que se ve ni sacarla de la
/// pantalla. Espera al hilo principal: no llamar desde el que recibe el video.
pub fn refit<R: Runtime>(window: &WebviewWindow<R>, shape: Shape) -> tauri::Result<()> {
    // Minimizada no tiene medidas: se ajusta al volver.
    if window.is_minimized()? {
        return Ok(());
    }
    let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else { return Ok(()) };
    let around = geometry::layout().around(window.scale_factor()?);
    let (inner, outer) = (size(window.inner_size()?), size(window.outer_size()?));
    let area = work_area(&monitor);
    let frame = Size { width: outer.width - inner.width, height: outer.height - inner.height };
    let room =
        Size { width: area.right - area.left - frame.width, height: area.bottom - area.top - frame.height };
    let fitted = geometry::fit(shape, geometry::long_side(inner, around), around, room);
    let old = place(window)?;
    // Ya calza: se queda donde la persona la puso.
    if fitted == inner && geometry::reachable(old, area) {
        return Ok(());
    }
    let full = Size { width: fitted.width + frame.width, height: fitted.height + frame.height };
    let (x, y) = geometry::recenter(old, full, area);
    window.set_size(PhysicalSize::new(fitted.width as u32, fitted.height as u32))?;
    window.set_position(PhysicalPosition::new(x as i32, y as i32))
}

/// La posición y el tamaño recordados pueden ser de un monitor que ya no está. Si no cabe, la
/// encoge; si no quedó de dónde agarrarla, la pone en el centro.
pub fn keep_reachable<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else { return window.center() };
    let (area, inner, outer) = (work_area(&monitor), window.inner_size()?, window.outer_size()?);
    let (across, down) = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
    if inner.width > across || inner.height > down {
        let frame = (outer.width - inner.width, outer.height - inner.height);
        window.set_size(PhysicalSize::new(
            inner.width.min(across.saturating_sub(frame.0)),
            inner.height.min(down.saturating_sub(frame.1)),
        ))?;
        return window.center();
    }
    if geometry::reachable(place(window)?, area) {
        return Ok(());
    }
    window.center()
}

fn place<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<Rect> {
    let (at, size) = (window.outer_position()?, size(window.outer_size()?));
    let (left, top) = (at.x as f64, at.y as f64);
    Ok(Rect { left, top, right: left + size.width, bottom: top + size.height })
}

/// Lado largo que conviene pedirle al celular: algo más de lo que cabe en pantalla, para que
/// el texto pequeño se siga leyendo.
pub fn wanted_side<R: Runtime>(handle: &AppHandle<R>) -> u16 {
    let height = handle.primary_monitor().ok().flatten().map_or(1080, |m| m.work_area().size.height);
    (height * 3 / 2).clamp(1280, 1920) as u16
}

/// Más de 60 cuadros por segundo solo si el monitor principal los enseña.
pub fn wanted_fps() -> u8 {
    let hz = unsafe {
        let dc = GetDC(None);
        let hz = GetDeviceCaps(Some(dc), VREFRESH);
        ReleaseDC(None, dc);
        hz
    };
    if hz >= 100 {
        120
    } else {
        60
    }
}

fn size(size: PhysicalSize<u32>) -> Size {
    Size { width: size.width as f64, height: size.height as f64 }
}

fn work_area(monitor: &Monitor) -> Rect {
    let area = monitor.work_area();
    let (left, top) = (area.position.x as f64, area.position.y as f64);
    Rect { left, top, right: left + area.size.width as f64, bottom: top + area.size.height as f64 }
}

const SUBCLASS: usize = 0x4D49_5252;

/// Windows pregunta la medida mientras se arrastra un borde; Tauri no deja contestar.
fn keep_shape<R: Runtime>(window: &WebviewWindow<R>, aspect: Arc<Aspect>) -> tauri::Result<()> {
    let owner = window.clone();
    // Solo se puede hacer desde el hilo de la ventana.
    window.run_on_main_thread(move || match owner.hwnd() {
        Ok(hwnd) => unsafe { attach(hwnd, aspect) },
        Err(e) => log::warn!("el visor no conservará su forma al estirarlo: {e}"),
    })
}

/// La ventana se queda con `aspect` hasta que se destruya.
///
/// # Safety
/// `hwnd` debe ser una ventana de este mismo hilo.
unsafe fn attach(hwnd: HWND, aspect: Arc<Aspect>) {
    let data = Arc::into_raw(aspect);
    if !SetWindowSubclass(hwnd, Some(while_sizing), SUBCLASS, data as usize).as_bool() {
        drop(Arc::from_raw(data));
    }
}

unsafe extern "system" fn while_sizing(
    hwnd: HWND,
    message: u32,
    edge: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let aspect = data as *const Aspect;
    match message {
        WM_SIZING => {
            let (mut outer, mut client) = (RECT::default(), RECT::default());
            if GetWindowRect(hwnd, &mut outer).is_ok() && GetClientRect(hwnd, &mut client).is_ok() {
                let scale = GetDpiForWindow(hwnd).max(96) as f64 / 96.0;
                let page = geometry::layout().around(scale);
                let around = Size {
                    width: page.width + (outer.right - outer.left - client.right) as f64,
                    height: page.height + (outer.bottom - outer.top - client.bottom) as f64,
                };
                // Windows garantiza que aquí hay un RECT que se puede corregir.
                let asked = &mut *(lparam.0 as *mut RECT);
                let rect = Rect {
                    left: asked.left as f64,
                    top: asked.top as f64,
                    right: asked.right as f64,
                    bottom: asked.bottom as f64,
                };
                let fixed = geometry::constrain(rect, edge.0, (*aspect).get(), around, scale);
                *asked = RECT {
                    left: fixed.left as i32,
                    top: fixed.top as i32,
                    right: fixed.right as i32,
                    bottom: fixed.bottom as i32,
                };
                return LRESULT(1);
            }
        }
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(hwnd, Some(while_sizing), SUBCLASS);
            drop(Arc::from_raw(aspect));
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, edge, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WMSZ_RIGHT, WM_NULL, WS_OVERLAPPEDWINDOW,
    };

    /// Con una ventana de verdad que nunca se muestra.
    #[test]
    fn al_estirarla_la_ventana_conserva_la_forma() {
        let aspect = Arc::new(Aspect::default());
        aspect.set((720, 1640));
        unsafe {
            let style = WS_OVERLAPPEDWINDOW;
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                style,
                0,
                0,
                500,
                900,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            attach(hwnd, aspect.clone());
            assert_eq!(Arc::strong_count(&aspect), 2);

            let mut asked = RECT { left: 100, top: 100, right: 700, bottom: 1000 };
            let answer = SendMessageW(
                hwnd,
                WM_SIZING,
                Some(WPARAM(WMSZ_RIGHT as usize)),
                Some(LPARAM(&mut asked as *mut RECT as isize)),
            );
            assert_eq!(answer.0, 1);
            assert_eq!((asked.left, asked.top, asked.right), (100, 100, 700), "solo se corrige el alto");

            let (mut outer, mut client) = (RECT::default(), RECT::default());
            GetWindowRect(hwnd, &mut outer).unwrap();
            GetClientRect(hwnd, &mut client).unwrap();
            let around = geometry::layout().around(GetDpiForWindow(hwnd) as f64 / 96.0);
            let width = 600.0 - (outer.right - outer.left - client.right) as f64 - around.width;
            let height = (asked.bottom - 100) as f64
                - (outer.bottom - outer.top - client.bottom) as f64
                - around.height;
            assert!((width / height - 720.0 / 1640.0).abs() < 0.002, "{width}x{height}");

            SendMessageW(hwnd, WM_NULL, None, None);
            DestroyWindow(hwnd).unwrap();
        }
        assert_eq!(Arc::strong_count(&aspect), 1, "al destruirse la suelta");
    }
}
