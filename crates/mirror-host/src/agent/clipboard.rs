//! Portapapeles de texto, para compartirlo con el celular.
//!
//! Fuera de este módulo los saltos de línea son siempre `\n`; en el portapapeles
//! de Windows, `\r\n`. El contenido nunca se anota en el log.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{sleep, Builder, JoinHandle};
use std::time::Duration;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Límite del texto compartido, en bytes de UTF-8. Lo que lo supera no se
/// comparte: un texto cortado sin avisar sería peor.
const MAX_TEXT: usize = 1024 * 1024;
/// Hay aplicaciones que copian en varios pasos: se espera a que terminen.
const SETTLE: Duration = Duration::from_millis(50);
/// Cada cuánto se vuelve a intentar poner un texto del celular. Al principio lo tendrá ocupado otra aplicación, que tarda
/// poco. Si después sigue sin poderse, quizá es que Windows está bloqueado, y puede ser toda la noche: al desbloquear tiene
/// que estar puesto antes de que nadie llegue a pegar.
const RETRY: Duration = Duration::from_millis(250);
const MAX_RETRY: Duration = Duration::from_secs(1);

const TEXT: u32 = CF_UNICODETEXT.0 as u32;
/// Mensaje propio: hay un texto que poner.
const SET_TEXT: u32 = WM_APP;
const SETTLE_TIMER: usize = 1;
const RETRY_TIMER: usize = 2;

/// Al soltarlo termina su hilo.
pub struct Clipboard {
    texts: Sender<String>,
    /// `None` si no pudo arrancar: entonces no hace nada.
    thread: Option<(JoinHandle<()>, u32)>,
}

impl Clipboard {
    /// `on_change` recibe el texto que se copie en este equipo, nunca el que puso
    /// [`Clipboard::set`] ni el que su aplicación marcó como privado. Debe volver
    /// enseguida: mientras tanto, copiar en otra aplicación puede quedar en espera.
    pub fn spawn(on_change: impl FnMut(String) + Send + 'static) -> Self {
        Self::spawn_after(|| {}, on_change)
    }

    /// `prepare` corre al principio del hilo: las pruebas lo llevan ahí a un
    /// portapapeles que no es el del usuario.
    fn spawn_after(
        prepare: impl FnOnce() + Send + 'static,
        on_change: impl FnMut(String) + Send + 'static,
    ) -> Self {
        let (texts, to_set) = channel();
        let (ready, is_ready) = channel();
        let thread = Builder::new().name("mirror-portapapeles".into()).spawn(move || {
            prepare();
            if let Err(error) = run(ready, to_set, on_change) {
                log::error!("no se puede compartir el portapapeles: {error}");
            }
        });
        Self { texts, thread: thread.ok().zip(is_ready.recv().ok()) }
    }

    pub fn set(&self, text: String) {
        if text.len() > MAX_TEXT {
            return log::warn!("el texto del celular es demasiado largo para el portapapeles");
        }
        if self.texts.send(text).is_ok() {
            self.post(SET_TEXT);
        }
    }

    fn post(&self, message: u32) {
        if let Some((_, id)) = &self.thread {
            let _ = unsafe { PostThreadMessageW(*id, message, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.post(WM_QUIT);
        if let Some((thread, _)) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(ready: Sender<u32>, texts: Receiver<String>, mut on_change: impl FnMut(String)) -> Result<()> {
    let window = message_window()?;
    unsafe { AddClipboardFormatListener(window) }?;
    let _ = ready.send(unsafe { GetCurrentThreadId() });

    let mut waiting: Option<Waiting> = None;
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        match message.message {
            WM_CLIPBOARDUPDATE => unsafe {
                // Volver a ponerlo reinicia la espera.
                SetTimer(Some(window), SETTLE_TIMER, SETTLE.as_millis() as u32, None);
            },
            WM_TIMER if message.wParam.0 == RETRY_TIMER => {
                let _ = unsafe { KillTimer(Some(window), RETRY_TIMER) };
                waiting = waiting.and_then(|text| text.put(window, Open::once(window)));
            }
            WM_TIMER => {
                let _ = unsafe { KillTimer(Some(window), SETTLE_TIMER) };
                if let Some(text) = copied_elsewhere(window) {
                    on_change(text);
                }
            }
            SET_TEXT => {
                // Si llegaron varios seguidos, solo importa el último.
                if let Some(text) = texts.try_iter().last() {
                    let text = Waiting::new(&text);
                    waiting = text.put(window, Open::with(window));
                    if waiting.is_some() {
                        log::info!("el portapapeles está ocupado: el texto del celular espera");
                    }
                }
            }
            _ => unsafe {
                DispatchMessageW(&message);
            },
        }
    }
    unsafe { DestroyWindow(window) }
}

/// Un texto del celular que hay que poner. A quien lo envió ya se le dijo que estaba copiado: se insiste hasta que lo esté.
struct Waiting {
    data: Vec<u8>,
    /// El número del portapapeles cuando llegó. Cambia con cada copia.
    copy: u32,
    retry: Duration,
}

impl Waiting {
    fn new(text: &str) -> Self {
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        Self { data: to_bytes(&text), copy: unsafe { GetClipboardSequenceNumber() }, retry: RETRY }
    }

    /// Lo devuelve si todavía no se puede, y deja puesto cuándo volver a intentarlo.
    fn put(mut self, window: HWND, clipboard: Option<Open>) -> Option<Self> {
        let Some(clipboard) = clipboard else {
            unsafe { SetTimer(Some(window), RETRY_TIMER, self.retry.as_millis() as u32, None) };
            self.retry = (self.retry * 2).min(MAX_RETRY);
            return Some(self);
        };
        // Con él abierto ya no cambia. Cero es que Windows no lo dice.
        let copy = unsafe { GetClipboardSequenceNumber() };
        if copy != self.copy && copy != 0 && self.copy != 0 {
            log::info!("se copió otra cosa antes de poder poner el texto del celular");
        } else if !clipboard.replace(&[(TEXT, &self.data)]) {
            log::warn!("no se pudo poner en el portapapeles el texto del celular");
        }
        None
    }
}

/// Contesta los mensajes de otros hilos que están esperando respuesta.
fn answer_messages() {
    let _ = unsafe { PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE) };
}

/// El texto que acaba de copiar otra aplicación, si se puede compartir.
fn copied_elsewhere(window: HWND) -> Option<String> {
    // El dueño es quien lo escribió por última vez.
    let own = unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == window);
    if own || unsafe { IsClipboardFormatAvailable(TEXT) }.is_err() {
        return None;
    }
    let clipboard = Open::with(window)?;
    if clipboard.is_private() {
        return None;
    }
    let text = clipboard.text()?.replace("\r\n", "\n");
    if text.len() > MAX_TEXT {
        log::info!("el texto copiado es demasiado largo para compartirlo");
        return None;
    }
    (!text.is_empty()).then_some(text)
}

/// El portapapeles abierto por este hilo; se cierra al soltarlo.
struct Open;

impl Open {
    /// Otra aplicación puede tenerlo abierto un momento: se insiste.
    fn with(window: HWND) -> Option<Self> {
        for _ in 0..20 {
            if let Some(open) = Self::once(window) {
                return Some(open);
            }
            // Quien está copiando espera a que conteste el dueño anterior, que
            // puede ser esta misma ventana.
            answer_messages();
            sleep(Duration::from_millis(10));
        }
        None
    }

    fn once(window: HWND) -> Option<Self> {
        unsafe { OpenClipboard(Some(window)) }.is_ok().then_some(Self)
    }

    fn text(&self) -> Option<String> {
        let units = self.read(TEXT, |bytes| {
            let units = bytes.as_chunks().0.iter().copied().map(u16::from_le_bytes);
            // Una unidad ocupa al menos un byte en UTF-8: con una de más ya no cabe.
            units.take_while(|&unit| unit != 0).take(MAX_TEXT + 1).collect::<Vec<_>>()
        })?;
        Some(String::from_utf16_lossy(&units))
    }

    /// Los gestores de contraseñas piden así que lo copiado no salga del equipo.
    /// <https://learn.microsoft.com/windows/win32/dataxchg/clipboard-formats#cloud-clipboard-and-clipboard-history-formats>
    fn is_private(&self) -> bool {
        let excluded = format_id(w!("ExcludeClipboardContentFromMonitorProcessing"));
        let can_upload = format_id(w!("CanUploadToCloudClipboard"));
        unsafe { IsClipboardFormatAvailable(excluded) }.is_ok()
            || self.read(can_upload, |value| value.starts_with(&[0; 4])).unwrap_or(false)
    }

    fn read<T>(&self, format: u32, parse: impl FnOnce(&[u8]) -> T) -> Option<T> {
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let data = GlobalLock(memory);
            if data.is_null() {
                return None;
            }
            let value = parse(std::slice::from_raw_parts(data.cast(), GlobalSize(memory)));
            let _ = GlobalUnlock(memory);
            Some(value)
        }
    }

    fn replace(&self, formats: &[(u32, &[u8])]) -> bool {
        unsafe { EmptyClipboard() }.is_ok()
            && formats.iter().all(|(format, data)| self.write(*format, data).is_ok())
    }

    fn write(&self, format: u32, data: &[u8]) -> Result<()> {
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
            let target = GlobalLock(memory);
            if !target.is_null() {
                target.cast::<u8>().copy_from_nonoverlapping(data.as_ptr(), data.len());
                let _ = GlobalUnlock(memory);
                if SetClipboardData(format, Some(HANDLE(memory.0))).is_ok() {
                    // Ahora la memoria es del portapapeles.
                    return Ok(());
                }
            }
            let error = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(memory));
            Err(error)
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Ventana invisible que solo recibe mensajes.
fn message_window() -> Result<HWND> {
    let (style, parent) = (Default::default(), Some(HWND_MESSAGE));
    unsafe {
        CreateWindowExW(style, w!("STATIC"), None, Default::default(), 0, 0, 0, 0, parent, None, None, None)
    }
}

fn format_id(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

fn to_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

#[cfg(test)]
mod tests {
    use super::super::desktop::tests::Turn;
    use super::*;
    use std::process::Command;
    use std::time::Instant;
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::*;

    const IN_OWN_STATION: &str = "MIRROR_PRUEBA_EN_ESTACION_PROPIA";

    /// Cada estación de ventanas tiene su portapapeles. La prueba se repite en
    /// otro proceso con una propia, y así el del usuario no se toca nunca.
    fn in_own_station(name: &str, test: fn(Station)) {
        if std::env::var_os(IN_OWN_STATION).is_some() {
            // El nombre de la estación depende del inicio de sesión: la comparten
            // todos estos procesos.
            let _turn = Turn::wait(w!("Local\\mirror-pruebas-de-portapapeles"));
            return test(Station::enter());
        }
        let (_, module) = module_path!().split_once("::").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
            .env(IN_OWN_STATION, "1")
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && printed.contains("1 passed"), "{printed}");
    }

    #[derive(Clone, Copy)]
    struct Station {
        desktop: HDESK,
    }
    // El identificador vale en todo el proceso.
    unsafe impl Send for Station {}

    impl Station {
        fn enter() -> Self {
            unsafe {
                let station = CreateWindowStationW(None, 0, GENERIC_ALL.0, None).unwrap();
                SetProcessWindowStation(station).unwrap();
                let flags = DESKTOP_CONTROL_FLAGS(0);
                let desktop = CreateDesktopW(w!("pruebas"), None, None, flags, GENERIC_ALL.0, None).unwrap();
                let this = Self { desktop };
                this.enter_thread();
                // La estación, con lo que dejó la prueba anterior, sobrevive si
                // otro proceso ya la tiene abierta.
                OtherApp::new().copy_formats(&[]);
                this
            }
        }

        fn enter_thread(self) {
            let mut name = [0u16; 64];
            unsafe {
                SetThreadDesktop(self.desktop).unwrap();
                let station = HANDLE(GetProcessWindowStation().unwrap().0);
                GetUserObjectInformationW(station, UOI_NAME, Some(name.as_mut_ptr().cast()), 128, None)
                    .unwrap();
            }
            let name = String::from_utf16_lossy(&name);
            assert!(!name.to_lowercase().starts_with("winsta0"), "es el portapapeles del usuario");
        }

        fn clipboard(self) -> (Clipboard, Receiver<String>) {
            let (changes, seen) = channel();
            let on_change = move |text| drop(changes.send(text));
            (Clipboard::spawn_after(move || self.enter_thread(), on_change), seen)
        }
    }

    /// Hace de cualquier otra aplicación del equipo.
    struct OtherApp(HWND);

    impl OtherApp {
        fn new() -> Self {
            Self(message_window().unwrap())
        }
        fn copy(&self, text: &str) {
            self.copy_formats(&[(TEXT, &to_bytes(text))]);
        }
        fn copy_formats(&self, formats: &[(u32, &[u8])]) {
            assert!(Open::with(self.0).unwrap().replace(formats));
        }
        fn paste(&self) -> Option<String> {
            Open::with(self.0).unwrap().text()
        }
        fn wait_for(&self, text: &str) {
            let start = Instant::now();
            while self.paste().as_deref() != Some(text) {
                assert!(start.elapsed() < Duration::from_secs(5), "nunca llegó al portapapeles");
                rest(Duration::from_millis(5));
            }
        }
    }

    impl Drop for OtherApp {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Espera atendiendo mensajes, como cualquier aplicación. Si no lo hiciera,
    /// quien vaciara después el portapapeles esperaría su respuesta hasta 5 s.
    fn rest(duration: Duration) {
        let start = Instant::now();
        while start.elapsed() < duration {
            answer_messages();
            sleep(Duration::from_millis(1));
        }
    }

    fn next(seen: &Receiver<String>) -> String {
        seen.recv_timeout(Duration::from_secs(5)).expect("no avisó del cambio")
    }

    #[test]
    fn avisa_de_lo_que_copia_otra_aplicacion() {
        in_own_station("avisa_de_lo_que_copia_otra_aplicacion", |station| {
            let (_clipboard, seen) = station.clipboard();
            OtherApp::new().copy("Ñandú «¿qué?»\r\n🙂");
            assert_eq!(next(&seen), "Ñandú «¿qué?»\n🙂");
        });
    }

    #[test]
    fn pone_texto_que_pegan_las_demas_aplicaciones() {
        in_own_station("pone_texto_que_pegan_las_demas_aplicaciones", |station| {
            let (clipboard, _seen) = station.clipboard();
            clipboard.set("señal\nuna\r\ndos 🙂".into());
            OtherApp::new().wait_for("señal\r\nuna\r\ndos 🙂");
        });
    }

    #[test]
    fn no_reenvia_lo_que_el_mismo_puso() {
        in_own_station("no_reenvia_lo_que_el_mismo_puso", |station| {
            let (clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            clipboard.set("del celular".into());
            other.wait_for("del celular");
            rest(SETTLE * 4);
            other.copy("del PC");
            assert_eq!(next(&seen), "del PC", "lo del celular no debe volver");

            // Copiar lo mismo en el PC sí es una copia nueva.
            other.copy("del celular");
            assert_eq!(next(&seen), "del celular");
        });
    }

    #[test]
    fn varias_escrituras_seguidas_son_una_copia() {
        in_own_station("varias_escrituras_seguidas_son_una_copia", |station| {
            let (_clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            for text in ["uno", "dos", "tres"] {
                other.copy(text);
            }
            assert_eq!(next(&seen), "tres");
            assert!(seen.recv_timeout(SETTLE * 4).is_err());
        });
    }

    #[test]
    fn el_texto_enorme_no_se_comparte() {
        in_own_station("el_texto_enorme_no_se_comparte", |station| {
            let (clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            // Cabe en unidades UTF-16, pero no en bytes de UTF-8.
            other.copy(&"ñ".repeat(MAX_TEXT / 2 + 1));
            rest(SETTLE * 4);
            let largest = "ñ".repeat(MAX_TEXT / 2);
            other.copy(&largest);
            assert_eq!(next(&seen).len(), MAX_TEXT, "el límite exacto sí se comparte");

            clipboard.set("x".repeat(MAX_TEXT + 1));
            rest(SETTLE * 4);
            assert!(other.paste() == Some(largest), "lo que había sigue intacto");
        });
    }

    #[test]
    fn respeta_lo_marcado_como_privado() {
        in_own_station("respeta_lo_marcado_como_privado", |station| {
            let (_clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            let secret = to_bytes("contraseña");
            let excluded = format_id(w!("ExcludeClipboardContentFromMonitorProcessing"));
            let can_upload = format_id(w!("CanUploadToCloudClipboard"));
            for mark in [(excluded, 1u32), (can_upload, 0)] {
                other.copy_formats(&[(TEXT, &secret), (mark.0, &mark.1.to_le_bytes())]);
                rest(SETTLE * 4);
            }
            other.copy_formats(&[(TEXT, &to_bytes("público")), (can_upload, &1u32.to_le_bytes())]);
            assert_eq!(next(&seen), "público");
        });
    }

    #[test]
    fn lo_que_no_es_texto_se_ignora() {
        in_own_station("lo_que_no_es_texto_se_ignora", |station| {
            let (_clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            other.copy_formats(&[(format_id(w!("Slipcast de prueba")), b"datos")]);
            rest(SETTLE * 4);
            other.copy("");
            rest(SETTLE * 4);
            // Sin terminar en cero y con un número impar de bytes.
            other.copy_formats(&[(TEXT, b"a\0b\0c")]);
            assert_eq!(next(&seen), "ab");
        });
    }

    #[test]
    fn insiste_si_otra_aplicacion_lo_tiene_abierto() {
        in_own_station("insiste_si_otra_aplicacion_lo_tiene_abierto", |station| {
            let (clipboard, _seen) = station.clipboard();
            let other = OtherApp::new();
            let busy = Open::with(other.0).unwrap();
            clipboard.set("con paciencia".into());
            rest(Duration::from_millis(80));
            drop(busy);
            other.wait_for("con paciencia");
        });
    }

    /// A quien lo envió ya se le dijo que estaba copiado.
    #[test]
    fn el_texto_del_celular_espera_a_que_se_pueda_poner() {
        in_own_station("el_texto_del_celular_espera_a_que_se_pueda_poner", |station| {
            let (clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            for texts in [&["uno"][..], &["dos", "tres"]] {
                let busy = Open::with(other.0).unwrap();
                for text in texts {
                    clipboard.set((*text).into());
                    rest(Duration::from_millis(700));
                }
                drop(busy);
                other.wait_for(texts.last().unwrap());
            }
            assert!(seen.recv_timeout(SETTLE * 4).is_err(), "lo del celular no debe volver");
        });
    }

    #[test]
    fn lo_que_espera_no_pisa_lo_que_se_copia_despues() {
        in_own_station("lo_que_espera_no_pisa_lo_que_se_copia_despues", |station| {
            let (clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            let busy = Open::with(other.0).unwrap();
            clipboard.set("del celular".into());
            rest(Duration::from_millis(700));
            assert!(busy.replace(&[(TEXT, &to_bytes("del PC"))]));
            drop(busy);
            assert_eq!(next(&seen), "del PC");
            rest(Duration::from_secs(2));
            assert_eq!(other.paste().as_deref(), Some("del PC"));
        });
    }

    /// Copiar espera a que conteste el dueño anterior, que puede ser Slipcast.
    #[test]
    fn no_frena_a_quien_copia() {
        in_own_station("no_frena_a_quien_copia", |station| {
            let (clipboard, seen) = station.clipboard();
            let other = OtherApp::new();
            clipboard.set("del celular".into());
            other.wait_for("del celular");

            let open = Open::with(other.0).unwrap();
            clipboard.set("no puede: está abierto".into());
            sleep(Duration::from_millis(20));
            let start = Instant::now();
            assert!(open.replace(&[(TEXT, &to_bytes("del PC"))]));
            let elapsed = start.elapsed();
            assert!(elapsed < Duration::from_millis(100), "copiar tardó {elapsed:?}");
            rest(Duration::from_millis(400));
            drop(open);
            assert_eq!(next(&seen), "del PC");
        });
    }

    #[test]
    fn arrancar_y_parar_es_rapido() {
        in_own_station("arrancar_y_parar_es_rapido", |station| {
            let start = Instant::now();
            for _ in 0..50 {
                station.clipboard();
            }
            let elapsed = start.elapsed();
            assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        });
    }
}
