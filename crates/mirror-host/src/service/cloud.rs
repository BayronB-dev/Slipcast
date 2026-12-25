//! Qué punto de encuentro usa este PC: el de Slipcast, otro o ninguno. El de Slipcast va en el programa, para que una
//! versión nueva pueda cambiarlo.

use mirror_proto::cloud::CloudAddress;
use mirror_proto::ipc::{CloudChoice, Settings};

/// El de Slipcast: `https://servidor`.
const COMPILED: Option<&str> = option_env!("MIRROR_NUBE");
// Con algo detrás no vale como dirección, y si fuera una clave la leería cualquiera dentro del programa.
const _: () = assert!(!has_path(COMPILED), "MIRROR_NUBE es solo https://servidor");

pub fn official() -> Option<String> {
    COMPILED.filter(|url| is_usable(url)).map(str::to_owned)
}

/// Si lleva algo detrás del servidor. Se comprueba al compilar.
const fn has_path(url: Option<&str>) -> bool {
    let Some(url) = url else { return false };
    let (url, mut at, mut slashes) = (url.as_bytes(), 0, 0);
    while at < url.len() {
        match url[at] {
            b'/' => slashes += 1,
            // Las dos primeras son las de `https://`.
            _ if slashes > 2 => return true,
            _ => {}
        }
        at += 1;
    }
    false
}

/// Sin cifrar solo se admite un servidor de pruebas en este mismo equipo.
fn is_usable(url: &str) -> bool {
    let Some(address) = CloudAddress::parse(url) else { return false };
    let host = address.server().split(':').next();
    let here = matches!(host, Some("127.0.0.1" | "localhost"));
    let url = url.trim().to_ascii_lowercase();
    url.starts_with("https://") || here && url.starts_with("http://")
}

/// La dirección para el núcleo.
pub fn address(settings: &Settings, official: Option<&str>) -> Option<String> {
    match settings.cloud {
        CloudChoice::Slipcast => official.map(str::to_owned),
        CloudChoice::Own => settings.cloud_url.clone(),
    }
}

/// Lo que pide la ventana, si se puede cumplir. La dirección solo cuenta con [`CloudChoice::Own`]: con los demás no
/// se guarda.
pub fn accepted(asked: Settings) -> Option<Settings> {
    let url = asked.cloud_url.as_deref().map(str::trim).filter(|url| !url.is_empty());
    let (cloud, cloud_url) = match (asked.cloud, url) {
        (CloudChoice::Own, Some(url)) if is_usable(url) => (CloudChoice::Own, Some(url.to_owned())),
        (CloudChoice::Own, Some(_)) => return None,
        // Otro, sin decir cuál, es ninguno.
        (CloudChoice::Own, None) => (CloudChoice::Slipcast, None),
        (choice, _) => (choice, None),
    };
    Some(Settings { cloud, cloud_url, ..asked })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CloudChoice::{Own, Slipcast};

    const OFFICIAL: &str = "https://encuentro.ejemplo.app";
    const MINE: &str = "https://el-mio.workers.dev";

    fn with(cloud: CloudChoice, url: Option<&str>) -> Settings {
        Settings { cloud, cloud_url: url.map(str::to_owned), ..Settings::default() }
    }

    #[test]
    fn el_programa_solo_puede_llevar_el_servidor() {
        for fine in [None, Some(""), Some(OFFICIAL), Some("https://encuentro.ejemplo.app/")] {
            assert!(!has_path(fine), "{fine:?}");
        }
        for wrong in ["https://encuentro.ejemplo.app/a", "https://encuentro.ejemplo.app/Clave-1/"] {
            assert!(has_path(Some(wrong)), "{wrong}");
        }
    }

    #[test]
    fn el_nucleo_recibe_la_del_que_se_eligio() {
        let given = |settings| address(&settings, Some(OFFICIAL));
        assert_eq!(given(with(Slipcast, None)).as_deref(), Some(OFFICIAL));
        assert_eq!(given(with(Own, Some(MINE))).as_deref(), Some(MINE));
        assert_eq!(address(&with(Slipcast, None), None), None, "compilado sin ninguno");
    }

    #[test]
    fn se_puede_cambiar_por_otro_y_volver() {
        for (asked, expected) in [
            (with(Own, Some("  https://el-mio.workers.dev ")), with(Own, Some(MINE))),
            (with(Own, Some("http://127.0.0.1:8787")), with(Own, Some("http://127.0.0.1:8787"))),
            // Dejarlo vacío es volver al de Slipcast, lo diga la página o no.
            (with(Own, None), with(Slipcast, None)),
            (with(Own, Some("  ")), with(Slipcast, None)),
            (with(Slipcast, Some(MINE)), with(Slipcast, None)),
        ] {
            assert_eq!(accepted(asked.clone()), Some(expected.clone()), "{asked:?}");
            // La página devuelve todos los ajustes cada vez que se toca un interruptor.
            let other = Settings { allow_control: false, ..expected };
            assert_eq!(accepted(other.clone()), Some(other));
        }
        for wrong in [
            "http://otra.dev",
            "ftp://otra.dev",
            "texto",
            "https://",
            "https://otra.dev/ruta",
            "http://127.0.0.1.otra.dev",
        ] {
            assert_eq!(accepted(with(Own, Some(wrong))), None, "{wrong}");
        }
    }
}
