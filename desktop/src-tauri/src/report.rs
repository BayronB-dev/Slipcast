//! El informe que la persona guarda para contar un problema. Lo escribe el servicio, que es quien más sabe. Aquí
//! está lo que él no puede leer, el registro de la ventana, y el que se guarda si no contesta.

use crate::journal;
use mirror_proto::ipc::UiState;
use mirror_proto::report::clean;
use mirror_proto::{say, Language};
use windows::core::{w, Owned, PCWSTR};
use windows::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::{GetLocalTime, OSVERSIONINFOW};

/// Lo que admite el servicio.
const LOG: usize = 64 * 1024;
/// Cómo lo conoce Windows: igual que en `mirror_setup::names`.
const SERVICE: PCWSTR = w!("Slipcast");

/// Cómo se llama el archivo si la persona no dice otra cosa.
pub fn file_name() -> String {
    // En el nombre de un archivo no puede haber dos puntos.
    let date = date().replace(':', ".");
    say!(Language::current(), "Informe de Slipcast {date}.txt", "Slipcast report {date}.txt")
}

fn date() -> String {
    let now = unsafe { GetLocalTime() };
    let (year, month, day, hour, minute) = (now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// El final del registro de la ventana, sin nada que diga de quién es.
pub fn window_log(state: Option<&UiState>) -> String {
    without_names(&journal::tail(LOG), state)
}

/// El informe sin el servicio: qué le pasa, según Windows, y lo que anotó la ventana. El registro va siempre en español.
pub fn without_service(state: Option<&UiState>) -> String {
    let language = Language::current();
    say!(
        language,
        "Informe de Slipcast\n{}\n\nVersión: {}\nWindows: compilación {}\nServicio: {}\nWebView2: {}\n\n\
         Ventana\n-------\n{}",
        "Slipcast report\n{}\n\nVersion: {}\nWindows: build {}\nService: {}\nWebView2: {}\n\n\
         Window\n------\n{}",
        date(),
        env!("CARGO_PKG_VERSION"),
        windows_build(),
        service_status(language),
        tauri::webview_version().unwrap_or_else(|_| language.pick("no se encontró", "not found").into()),
        window_log(state)
    )
}

fn without_names(text: &str, state: Option<&UiState>) -> String {
    // Lo que se pone en su lugar va como en el resto del informe.
    let language = Language::current();
    let this_pc = || language.pick("Este PC", "This PC").to_owned();
    let own = |variable| std::env::var(variable).unwrap_or_default();
    let mut names =
        vec![(own("USERNAME"), language.pick("Cuenta", "Account").into()), (own("COMPUTERNAME"), this_pc())];
    if let Some(state) = state {
        names.push((state.name.clone(), this_pc()));
        let devices = state.devices.iter().zip(1..);
        names.extend(
            devices.map(|(device, n)| (device.name.clone(), say!(language, "Dispositivo {n}", "Device {n}"))),
        );
    }
    clean(&without_serials(text), &names)
}

/// Al quejarse, adb nombra a cada celular por su número de serie.
fn without_serials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, mark)) = ["device '", "adb-"].iter().filter_map(|m| Some((rest.find(m)?, m))).min() {
        let (before, serial) = rest.split_at(at + mark.len());
        let end = serial.find(|c: char| c.is_whitespace() || "'],)".contains(c)).unwrap_or(serial.len());
        out += before;
        out += "[identificador]";
        rest = &serial[end..];
    }
    out + rest
}

fn windows_build() -> u32 {
    windows::core::link!("ntdll.dll" "system" fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32);
    let mut info =
        OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // Nunca falla.
    unsafe { RtlGetVersion(&mut info) };
    info.dwBuildNumber
}

/// Cómo está el servicio, según Windows, que se lo cuenta a cualquiera.
fn service_status(language: Language) -> String {
    let ask = || unsafe {
        let manager = Owned::new(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        let service = Owned::new(OpenServiceW(*manager, SERVICE, SERVICE_QUERY_STATUS)?);
        let mut status = SERVICE_STATUS::default();
        QueryServiceStatus(*service, &mut status)?;
        windows::core::Result::Ok(status)
    };
    match ask() {
        Ok(SERVICE_STATUS { dwCurrentState: SERVICE_RUNNING, .. }) => {
            say!(language, "en marcha, pero no contesta", "running, but not answering")
        }
        Ok(SERVICE_STATUS { dwCurrentState: SERVICE_START_PENDING, .. }) => {
            say!(language, "arrancando", "starting")
        }
        Ok(SERVICE_STATUS { dwCurrentState: SERVICE_STOP_PENDING, .. }) => {
            say!(language, "deteniéndose", "stopping")
        }
        Ok(SERVICE_STATUS { dwCurrentState: SERVICE_STOPPED, dwWin32ExitCode: code, .. }) => {
            say!(language, "detenido, con el código {code}", "stopped, with code {code}")
        }
        Ok(status) => say!(language, "en el estado {}", "in state {}", status.dwCurrentState.0),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            say!(language, "no está instalado", "not installed")
        }
        Err(e) => say!(language, "no se pudo saber: {e}", "couldn't be determined: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::ipc::{DeviceView, Settings, WakeStatus};
    use mirror_proto::{DeviceId, DeviceKind};

    fn state() -> UiState {
        let device = |name: &str| DeviceView {
            id: DeviceId([1; 16]),
            name: name.into(),
            kind: DeviceKind::Phone,
            online: true,
            last_seen_ms: 0,
            viewing_pc: false,
            viewed_from_pc: false,
            path: None,
            rtt_us: None,
            phone: None,
            outdated: None,
            version: None,
        };
        UiState {
            id: DeviceId([0; 16]),
            name: "PC de la sala".into(),
            version: "0.4.0".into(),
            devices: vec![device("Celular de Ana"), device("Tablet de Luis")],
            settings: Settings::default(),
            cloud_online: false,
            port_open: None,
            wake: WakeStatus::default(),
            cloud_refused: None,
            port_problem: None,
            no_picture: None,
        }
    }

    #[test]
    fn el_registro_de_la_ventana_no_dice_de_quien_es() {
        let (account, computer) =
            (std::env::var("USERNAME").unwrap(), std::env::var("COMPUTERNAME").unwrap());
        let log = format!(
            "2026-12-24 00:10:01 WARN  adb: error: device 'ZY22GH7C4N' not found\n\
             2026-12-24 00:10:02 INFO  adb: por la red: Successfully paired to 192.168.1.86:37205 [guid=adb-ZY22GH7C4N-k3XbQ9] \n\
             2026-12-24 00:10:03 WARN  install: C:\\Users\\{account}\\AppData\\Local\\Temp\\Slipcast.apk\n\
             2026-12-24 00:10:04 INFO  app: {account} en {computer}, con Celular de Ana y Tablet de Luis\n"
        );
        let text = without_names(&log, Some(&state()));
        for bait in ["ZY22GH7C4N", "k3XbQ9", "192.168.1.86", "Celular de Ana", "Tablet de Luis"] {
            assert!(!text.contains(bait), "«{bait}» sigue en:\n{text}");
        }
        assert!(!text.to_lowercase().contains(&format!(" {} en", account.to_lowercase())), "{text}");
        // Lo que hace falta para entender qué pasó sí está.
        for kept in
            ["not found", "Successfully paired", "Dispositivo 1 y Dispositivo 2", "2026-12-24 00:10:03 WARN"]
        {
            assert!(text.contains(kept), "falta «{kept}» en:\n{text}");
        }
    }

    #[test]
    fn sin_el_servicio_tambien_hay_informe() {
        let text = without_service(None);
        assert!(text.starts_with("Informe de Slipcast\n20"), "{text}");
        for part in
            [concat!("Versión: ", env!("CARGO_PKG_VERSION")), "Servicio: ", "WebView2: 1", "Ventana\n"]
        {
            assert!(text.contains(part), "falta «{part}» en:\n{text}");
        }
        assert!(windows_build() >= 19041);
        let status = service_status(Language::Es);
        assert!(!status.contains("no se pudo saber"), "{status}");
    }

    #[test]
    fn el_nombre_del_archivo_vale_en_windows() {
        let name = file_name();
        assert!(name.starts_with("Informe de Slipcast 20") && name.ends_with(".txt"), "{name}");
        assert!(!name.contains([':', '/', '\\']), "{name}");
    }
}
