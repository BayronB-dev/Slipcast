//! `Prueba de Slipcast.exe`: para que un voluntario pruebe el video en su PC, sin instalar nada, sin permisos y
//! sin red. Hace lo mismo que «Probar el video», y deja el resultado en un archivo de su escritorio.
#![windows_subsystem = "windows"]

use anyhow::{bail, Context, Result};
use mirror_host::agent::video::trial::{self, Note};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread::JoinHandle;
use windows::core::{w, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, ShellExecuteW, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, IDCANCEL, SW_SHOWNORMAL};

const FILE: &str = "Prueba de Slipcast.txt";

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "prueba") {
        // Una de las cosas que se prueban por separado: la lanza este mismo programa.
        return trial::run(args.split_off(1));
    }
    let folder = match &args[..] {
        [] => desktop()?,
        // Para probarlo sin dejar nada en el escritorio de nadie.
        [name, folder] if name == "--carpeta" => PathBuf::from(folder),
        _ => bail!("solo entiende --carpeta <dónde dejar el resultado>"),
    };
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let test = TEST.get_or_init(|| Test { folder, ..Default::default() });
    let closed = unsafe { TaskDialogIndirect(&config(&WELCOME), None, None, None) };
    // Si la cerraron a mitad, se deja ahí, y se espera un instante a que recoja lo suyo.
    test.stop.store(true, Ordering::Relaxed);
    if let Some(running) = test.running.lock().take() {
        let _ = running.join();
    }
    closed.context("no se pudo abrir la ventana")
}

fn desktop() -> Result<PathBuf> {
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }?;
    let folder = unsafe { path.to_string() };
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    Ok(folder?.into())
}

/// La única que hay: la ventana y el hilo que prueba la comparten.
static TEST: OnceLock<Test> = OnceLock::new();

#[derive(Default)]
struct Test {
    folder: PathBuf,
    running: Mutex<Option<JoinHandle<()>>>,
    percent: AtomicUsize,
    stop: AtomicBool,
    /// Dónde quedó el resultado y si la prueba llegó al final.
    end: OnceLock<(PathBuf, bool)>,
    /// La ventana ya lo contó.
    told: AtomicBool,
}

impl Test {
    /// Va escribiendo el archivo a cada paso: si algo la corta, ahí queda hasta dónde llegó.
    fn run(&self) {
        let (mut notes, mut path) = (Vec::new(), self.folder.join(FILE));
        let done = trial::everything(&trial::temporary(), &self.stop, |note, part| {
            notes.push(note);
            save(&mut path, &trial::report(&notes));
            self.percent.store((part * 100.0) as usize, Ordering::Relaxed);
        });
        if let Err(error) = done {
            save(&mut path, &format!("{}{error:#}\r\n", trial::report(&notes)));
        }
        let _ = self.end.set((path, notes.last() == Some(&Note::Done)));
    }

    fn look(&self, window: HWND) {
        let position = WPARAM(self.percent.load(Ordering::Relaxed));
        unsafe { SendMessageW(window, TDM_SET_PROGRESS_BAR_POS.0 as u32, Some(position), None) };
        let Some((path, done)) = self.end.get() else { return };
        if !self.told.swap(true, Ordering::Relaxed) {
            show(
                window,
                match (done, path.starts_with(&self.folder)) {
                    (false, _) => &CUT,
                    (true, true) => &DONE,
                    (true, false) => &ELSEWHERE,
                },
            );
        }
    }

    fn open(&self) {
        let Some((path, _)) = self.end.get() else { return };
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_path()), None, None, SW_SHOWNORMAL) };
    }
}

/// En el escritorio; si Windows lo protege de los programas que no conoce, junto a este.
fn save(path: &mut PathBuf, text: &str) {
    if std::fs::write(&*path, text).is_ok() {
        return;
    }
    if let Some(own) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        *path = own.join(FILE);
        let _ = std::fs::write(&*path, text);
    }
}

struct Page {
    title: PCWSTR,
    text: PCWSTR,
    buttons: &'static [TASKDIALOG_BUTTON],
    progress: bool,
}

const START: i32 = 100;
const OPEN: i32 = 101;

const fn button(id: i32, text: PCWSTR) -> TASKDIALOG_BUTTON {
    TASKDIALOG_BUTTON { nButtonID: id, pszButtonText: text }
}

const CLOSE: TASKDIALOG_BUTTON = button(IDCANCEL.0, w!("Cerrar"));
const RESULT: &[TASKDIALOG_BUTTON] = &[button(OPEN, w!("Ver el archivo")), CLOSE];

const WELCOME: Page = Page {
    title: w!("Esta prueba mide la compatibilidad de este PC con las funciones de Slipcast."),
    text: w!("Tarda menos de un minuto. No instala nada, y no guarda ni envía lo que hay en tu pantalla."),
    buttons: &[button(START, w!("Empezar")), CLOSE],
    progress: false,
};
const TESTING: Page = Page {
    title: w!("Probando."),
    text: w!("No cierres esta ventana."),
    buttons: &[button(IDCANCEL.0, w!("Cancelar"))],
    progress: true,
};
const DONE: Page = Page {
    title: w!("Listo."),
    text: w!(
        "En tu escritorio está el archivo «Prueba de Slipcast.txt». Envíalo a quien te pidió la prueba."
    ),
    buttons: RESULT,
    progress: false,
};
const ELSEWHERE: Page = Page {
    text: w!(
        "Junto a este programa está el archivo «Prueba de Slipcast.txt». Envíalo a quien te pidió la prueba."
    ),
    ..DONE
};
const CUT: Page = Page {
    title: w!("La prueba no pudo terminar."),
    text: w!(
        "Envía de todos modos el archivo «Prueba de Slipcast.txt» de tu escritorio: dice hasta dónde llegó."
    ),
    ..DONE
};

fn config(page: &Page) -> TASKDIALOGCONFIG {
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER | TDF_CAN_BE_MINIMIZED;
    if page.progress {
        flags |= TDF_SHOW_PROGRESS_BAR;
    }
    TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: flags,
        pszWindowTitle: w!("Prueba de Slipcast"),
        pszMainInstruction: page.title,
        pszContent: page.text,
        cButtons: page.buttons.len() as u32,
        pButtons: page.buttons.as_ptr(),
        pfCallback: Some(on_event),
        ..Default::default()
    }
}

/// Cambia lo que enseña la ventana, sin abrir otra.
fn show(window: HWND, page: &Page) {
    let config = config(page);
    let config = LPARAM((&raw const config) as isize);
    unsafe { SendMessageW(window, TDM_NAVIGATE_PAGE.0 as u32, None, Some(config)) };
}

/// Al pulsar un botón, `S_OK` cierra la ventana.
unsafe extern "system" fn on_event(
    window: HWND,
    event: TASKDIALOG_NOTIFICATIONS,
    first: WPARAM,
    _second: LPARAM,
    _data: isize,
) -> HRESULT {
    let Some(test) = TEST.get() else { return S_OK };
    match (event, first.0 as i32) {
        (TDN_BUTTON_CLICKED, START) => {
            show(window, &TESTING);
            *test.running.lock() = Some(std::thread::spawn(|| test.run()));
            S_FALSE
        }
        (TDN_BUTTON_CLICKED, OPEN) => {
            test.open();
            S_FALSE
        }
        (TDN_TIMER, _) => {
            test.look(window);
            S_OK
        }
        _ => S_OK,
    }
}
