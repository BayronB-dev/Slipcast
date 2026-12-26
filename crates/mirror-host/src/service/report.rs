//! El informe que la persona guarda para contar un problema: lo mismo que Diagnóstico y el final de los
//! registros, sin nombres, direcciones ni nada de lo que se ve o se escribe. Se guarda en este PC, y nadie lo
//! recibe si ella no lo envía.

use super::machine::webview_version;
use crate::journal::{last_lines, tail};
use mirror_proto::report::clean;
use mirror_proto::Language;
use std::path::Path;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Líneas y bytes de cada registro. Todo junto no pasa de 256 KB.
const SERVICE: (usize, usize) = (400, 120 * 1024);
const AGENT: (usize, usize) = (200, 50 * 1024);
const WINDOW: (usize, usize) = (200, 64 * 1024);
/// De los programas que cambian la versión instalada.
const VERSIONS: (usize, usize) = (80, 12 * 1024);

/// `lines`: lo de Diagnóstico. `names`: los nombres propios que se conocen, y con qué cambiarlos. `window`: el
/// registro de la ventana, que el servicio no puede leer. `language`: el de la persona que lo guarda, que lo puede leer
/// antes de enviarlo. Los registros van como están, en español.
pub fn write(
    lines: &[(String, String)],
    names: &[(String, String)],
    window: &str,
    logs: &Path,
    language: Language,
) -> String {
    let now = unsafe { GetLocalTime() };
    let (year, month, day, hour, minute) = (now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute);
    let title = language.pick("Informe de Slipcast", "Slipcast report");
    let mut text = format!("{title}\n{year}-{month:02}-{day:02} {hour:02}:{minute:02}\n\n");
    lines.iter().for_each(|(name, value)| text += &format!("{name}: {value}\n"));
    let webview = webview_version();
    let webview = webview.as_deref().unwrap_or(language.pick("no se encontró", "not found"));
    text += &format!("WebView2: {webview}\n");
    text = clean(&text, names);
    let logs = [
        (language.pick("Servicio", "Service"), tail(logs, "servicio", SERVICE.0, SERVICE.1)),
        (language.pick("Agente", "Agent"), tail(logs, "agente", AGENT.0, AGENT.1)),
        (language.pick("Ventana", "Window"), last_lines(window, WINDOW.0, WINDOW.1).to_owned()),
        (language.pick("Versiones", "Versions"), tail(logs, "version", VERSIONS.0, VERSIONS.1)),
    ];
    for (title, log) in logs {
        let log = without_quoted(&clean(&log, names), names);
        text += &format!("\n{title}\n{}\n{log}", "-".repeat(title.len()));
    }
    text
}

/// También van entre comillas, y no son el nombre de nadie: las órdenes con las que se cambia de versión.
const ORDERS: [&str; 3] = ["actualizar", "volver", "rescate"];

/// Los registros citan a los equipos entre comillas angulares. De los que ya se olvidaron, o no llegaron a
/// unirse, el servicio no sabe el nombre: fuera también.
fn without_quoted(text: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once('«') {
        out += before;
        // Si la comilla no se cierra en su línea, era otra cosa.
        let line = tail.lines().next().unwrap_or_default();
        let Some(quoted) = line.find('»').map(|end| &line[..end]) else {
            out.push('«');
            rest = tail;
            continue;
        };
        let known = ORDERS.contains(&quoted) || names.iter().any(|(_, other)| other == quoted);
        out += &format!("«{}»", if known { quoted } else { "[nombre]" });
        rest = &tail[quoted.len() + '»'.len_utf8()..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::super::store::tests::Folder;
    use super::*;

    /// Lo que no puede salir, escrito como acaba en los registros o en Diagnóstico.
    const BAITS: [&str; 14] = [
        "Celular de Ana",
        "PC-DE-ANA",
        "Ana Pérez",
        "Tablet de Luis",
        "192.168.1.34",
        "203.0.113.7",
        "2001:db8:1234:5678:9abc:def0:1234:56ab",
        "0a:1b:2c:3d:4e:5f",
        "https://mirror-encuentro.ana.workers.dev/Clave_Secreta-1",
        "mirror-encuentro.ana.workers.dev",
        "ni4ahvpqlgicuhdnv66jxjdssi",
        "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w",
        "ana.perez@ejemplo.com",
        "Clave_Secreta-1",
    ];

    fn names() -> Vec<(String, String)> {
        [("Celular de Ana", "Celular 1"), ("PC-DE-ANA", "Este PC"), ("Ana Pérez", "Cuenta")]
            .map(|(name, other)| (name.into(), other.into()))
            .into()
    }

    fn logs(service: &str, agent: &str) -> Folder {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::write(folder.0.join("servicio.log"), service).unwrap();
        std::fs::write(folder.0.join("agente.log"), agent).unwrap();
        folder
    }

    #[test]
    fn un_informe_con_cebos_no_deja_salir_ninguno() {
        let row = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let lines = [
            row("Versión", "0.4.0"),
            row("Celular de Ana", "red local, Up"),
            row("Celular de Ana: red", "4,2 ms ida y vuelta con 192.168.1.34:47821"),
            row("Último fallo del video", r"no se pudo abrir C:\Users\Ana Pérez\AppData\x.dll: 0x887A0004"),
            row("Prueba de video", "23 de diciembre, se cortó en «Tarjeta 1 con NVENC, HEVC»"),
        ];
        let stamp = "2026-12-23 15:42:01.123 INFO  hub: ";
        let service = format!(
            "{stamp}«Celular de Ana» conectado (Local)\n\
             {stamp}«Tablet de Luis» desconectado (Remote)\n\
             {stamp}el router dio 203.0.113.7:47820 y [2001:db8:1234:5678:9abc:def0:1234:56ab]:47820\n\
             {stamp}error en https://mirror-encuentro.ana.workers.dev/Clave_Secreta-1\n\
             {stamp}sin respuesta de mirror-encuentro.ana.workers.dev\n\
             {stamp}equipo ni4ahvpqlgicuhdnv66jxjdssi, clave iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w\n"
        );
        let agent = format!("{stamp}PC-DE-ANA con la tarjeta 0a:1b:2c:3d:4e:5f\n");
        let window = format!("{stamp}la cuenta Ana Pérez es ana.perez@ejemplo.com\n");
        let folder = logs(&service, &agent);
        let versions = format!("{stamp}«actualizar» falló: no se llegó a tocar «Tablet de Luis»\n");
        std::fs::write(folder.0.join("version.log"), versions).unwrap();
        let text = write(&lines, &names(), &window, &folder.0, Language::Es);
        for bait in BAITS {
            assert!(!text.to_lowercase().contains(&bait.to_lowercase()), "«{bait}» sigue en:\n{text}");
        }
        // Lo que hace falta para entender el problema sí está.
        for kept in [
            "Versión: 0.4.0",
            "0x887A0004",
            "«Celular 1» conectado (Local)",
            "Este PC con la tarjeta",
            "se cortó en «Tarjeta 1 con NVENC, HEVC»",
            "«actualizar» falló",
        ] {
            assert!(text.contains(kept), "falta «{kept}» en:\n{text}");
        }
    }

    #[test]
    fn se_queda_con_el_final_y_no_pasa_de_su_tamano() {
        let many =
            |what: &str| (0..5_000).map(|n| format!("{what} {n} {}\n", "x ".repeat(100))).collect::<String>();
        let folder = logs(&many("servicio"), &many("agente"));
        std::fs::write(folder.0.join("version.log"), many("version")).unwrap();
        let text = write(&[], &[], &many("ventana"), &folder.0, Language::Es);
        assert!(text.len() <= 256 * 1024, "{} bytes", text.len());
        for last in ["servicio 4999 ", "agente 4999 ", "ventana 4999 ", "version 4999 "] {
            assert!(text.contains(last), "{last}");
        }
        assert!(!text.contains("servicio 4000 ") && !text.contains("ventana 4000 "));
        // Sin ningún registro también se puede guardar.
        let nowhere = folder.0.join("nada");
        let text = write(&[("Versión".into(), "0.4.0".into())], &[], "", &nowhere, Language::Es);
        assert!(text.starts_with("Informe de Slipcast") && text.contains("Versión: 0.4.0"), "{text}");
    }

    /// Quien lo guarda tiene que poder leer qué manda. Quien arregla el problema lee los registros en español.
    #[test]
    fn los_titulos_van_en_el_idioma_de_quien_lo_guarda() {
        let folder = logs("«Celular de Ana» conectado (Local)\n", "agente listo\n");
        let names = [("Celular de Ana".to_owned(), "Phone 1".to_owned())];
        let lines = [("Celular de Ana".to_owned(), "local network".to_owned())];
        let text = write(&lines, &names, "la ventana se abrió\n", &folder.0, Language::En);
        assert!(
            text.starts_with("Slipcast report\n") && text.contains("\nPhone 1: local network\n"),
            "{text}"
        );
        for (title, log) in [
            ("Service", "«Phone 1» conectado (Local)"),
            ("Agent", "agente listo"),
            ("Window", "la ventana se abrió"),
            ("Versions", ""),
        ] {
            let section = format!("\n{title}\n{}\n{log}", "-".repeat(title.len()));
            assert!(text.contains(&section), "falta {section:?} en:\n{text}");
        }
    }
}
