//! Bandeja: siempre está, dice quién usa el PC y permite cortarlo.

use crate::app::{App, Job};
use crate::contract::AppRequest;
use crate::state::{Tray, TrayIcon as Face};
use mirror_proto::{say, DeviceId, Language};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Runtime};

const ID: &str = "slipcast";
const OPEN: &str = "open";
const QUIT: &str = "quit";
const VIEW: &str = "view:";
const CUT: &str = "cut:";

/// Llamar una sola vez.
pub fn start<R: Runtime>(handle: &AppHandle<R>, app: App, tray: &Tray) -> tauri::Result<()> {
    let clicks = app.clone();
    // Aquí y no en el icono: Tauri no lo olvida al quitarlo, y cada icono rehecho sumaría otro.
    handle.on_menu_event(move |handle, event| match event.id().as_ref() {
        QUIT => handle.exit(0),
        id => job_for(id).into_iter().for_each(|job| clicks.push(job)),
    });
    create(handle, app, tray)
}

fn create<R: Runtime>(handle: &AppHandle<R>, app: App, tray: &Tray) -> tauri::Result<()> {
    TrayIconBuilder::with_id(ID)
        .icon(icon(tray.icon)?)
        .tooltip(tooltip(tray))
        .menu(&menu(handle, tray)?)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(move |_, event| {
            let TrayIconEvent::Click {
                button: MouseButton::Left, button_state: MouseButtonState::Up, ..
            } = event
            else {
                return;
            };
            app.push(Job::OpenMain);
        })
        .build(handle)?;
    Ok(())
}

/// Vuelve enseguida: el cambio lo hace el hilo principal cuando pueda.
pub fn show<R: Runtime>(handle: &AppHandle<R>, app: App, tray: Tray) {
    let turn = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    draw(handle.clone(), app, tray, turn);
}

/// El último cambio pedido: los intentos de los anteriores ya no interesan.
static LAST: AtomicU32 = AtomicU32::new(0);
/// Para anotarlo una vez y no en cada intento: llenaría el registro y taparía lo demás.
static MISSING: AtomicBool = AtomicBool::new(false);
const RETRY: Duration = Duration::from_secs(5);

fn draw<R: Runtime>(handle: AppHandle<R>, app: App, tray: Tray, turn: u32) {
    let owner = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        if LAST.load(Ordering::Relaxed) != turn {
            return;
        }
        let update = || -> tauri::Result<()> {
            let Some(shown) = owner.tray_by_id(ID) else { return create(&owner, app.clone(), &tray) };
            shown.set_icon(Some(icon(tray.icon)?))?;
            shown.set_tooltip(Some(tooltip(&tray)))?;
            shown.set_menu(Some(menu(&owner, &tray)?))
        };
        let Err(e) = update() else { return MISSING.store(false, Ordering::Relaxed) };
        // Al iniciar sesión en un PC ocupado, Windows puede rechazar el icono y no avisa de
        // cuándo aceptaría otro: se pone uno nuevo cada poco hasta que lo muestre.
        if !MISSING.swap(true, Ordering::Relaxed) {
            log::warn!("Windows no mostró el icono de la bandeja y se sigue intentando: {e}");
        }
        owner.remove_tray_by_id(ID);
        if let Err(e) = create(&owner, app.clone(), &tray) {
            log::warn!("no se pudo rehacer el icono de la bandeja: {e}");
        }
        std::thread::spawn(move || {
            std::thread::sleep(RETRY);
            draw(owner, app, tray, turn);
        });
    });
}

fn job_for(id: &str) -> Option<Job> {
    let device = |prefix| id.strip_prefix(prefix).and_then(|id: &str| id.parse::<DeviceId>().ok());
    match id {
        OPEN => Some(Job::OpenMain),
        _ => device(VIEW)
            .map(|id| Job::Request(AppRequest::OpenPhone { id }))
            .or_else(|| device(CUT).map(|id| Job::Request(AppRequest::EndSession { id }))),
    }
}

fn icon(face: Face) -> tauri::Result<Image<'static>> {
    Image::from_bytes(match face {
        Face::Available => include_bytes!("../icons/bandeja-disponible.png"),
        Face::InUse => include_bytes!("../icons/bandeja-en-uso.png"),
        Face::NoService => include_bytes!("../icons/bandeja-sin-servicio.png"),
    })
}

fn tooltip(tray: &Tray) -> String {
    // Windows corta el texto a los 127 caracteres.
    format!("Slipcast: {}", tray.status).chars().take(120).collect()
}

fn menu<R: Runtime>(handle: &AppHandle<R>, tray: &Tray) -> tauri::Result<Menu<R>> {
    // En un menú, «&» subraya la letra siguiente.
    let plain = |text: String| text.replace('&', "&&");
    let status = MenuItemBuilder::new(plain(tray.status.clone())).enabled(false).build(handle)?;
    let language = Language::current();
    let open = language.pick("Abrir Slipcast", "Open Slipcast");
    let mut menu = MenuBuilder::new(handle).item(&status).separator().text(OPEN, open);
    for (id, name) in &tray.phones {
        menu = menu.text(format!("{VIEW}{id}"), plain(say!(language, "Ver {name}", "View {name}")));
    }
    for (id, name) in &tray.using {
        let cut = say!(language, "Cortar la sesión de {name}", "End {name}'s session");
        menu = menu.text(format!("{CUT}{id}"), plain(cut));
    }
    menu.separator().text(QUIT, language.pick("Salir", "Quit")).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_entrada_del_menu_hace_lo_suyo() {
        let id = DeviceId([9; 16]);
        assert!(matches!(job_for(OPEN), Some(Job::OpenMain)));
        let Some(Job::Request(view)) = job_for(&format!("{VIEW}{id}")) else { panic!() };
        assert_eq!(view, AppRequest::OpenPhone { id });
        let Some(Job::Request(cut)) = job_for(&format!("{CUT}{id}")) else { panic!() };
        assert_eq!(cut, AppRequest::EndSession { id });
        assert!(job_for("view:otra-cosa").is_none() && job_for("").is_none());
    }

    #[test]
    fn los_iconos_se_pueden_leer() {
        for face in [Face::Available, Face::InUse, Face::NoService] {
            assert_eq!(icon(face).unwrap().width(), 32);
        }
    }
}
