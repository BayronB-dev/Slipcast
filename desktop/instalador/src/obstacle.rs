//! Lo que impide que Slipcast funcione en este PC. Se mira antes de abrir la ventana: si no, lo diría Windows, en
//! otro idioma o con un número, y la persona no sabría qué hacer.

use mirror_setup::windows::{build, is_arm};

/// Windows 10 de mayo de 2020. De ahí a la última de Windows 10 son todas la misma base.
const OLDEST_BUILD: u32 = 19041;
/// La página de Microsoft de donde cualquiera puede instalar lo que falta.
pub const WEBVIEW_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/consumer/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    OldWindows,
    Arm,
    /// Falta WebView2, con lo que se dibujan esta ventana y las de Slipcast.
    NoWebView,
}

impl Obstacle {
    /// Qué pasa y qué se puede hacer.
    pub fn text(self) -> &'static str {
        match self {
            Self::OldWindows => {
                "Slipcast necesita Windows 11, o Windows 10 de 2020 o posterior. Actualiza Windows y vuelve a \
                 abrir este instalador."
            }
            Self::Arm => "Este PC tiene un procesador ARM y Slipcast todavía no funciona en él.",
            Self::NoWebView => {
                "A este Windows le falta WebView2, una pieza gratuita de Microsoft con la que Slipcast dibuja \
                 sus ventanas. Pulsa Aceptar para abrir su página, instálala y vuelve a abrir este instalador."
            }
        }
    }
}

pub fn find() -> Option<Obstacle> {
    judge(build(), is_arm(), has_webview)
}

/// En este orden: lo primero que no tenga arreglo ahorra instalar lo demás.
fn judge(build: u32, arm: bool, webview: impl FnOnce() -> bool) -> Option<Obstacle> {
    if build < OLDEST_BUILD {
        Some(Obstacle::OldWindows)
    } else if arm {
        Some(Obstacle::Arm)
    } else {
        (!webview()).then_some(Obstacle::NoWebView)
    }
}

pub fn has_webview() -> bool {
    tauri::webview_version().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn dice_lo_primero_que_lo_impide() {
        let (yes, no) = (|| true, || false);
        assert_eq!(judge(19040, true, no), Some(Obstacle::OldWindows), "Windows 10 de 2019");
        assert_eq!(judge(9600, false, yes), Some(Obstacle::OldWindows), "Windows 8.1");
        assert_eq!(judge(26200, true, no), Some(Obstacle::Arm));
        assert_eq!(judge(19041, false, no), Some(Obstacle::NoWebView));
        assert_eq!(judge(19041, false, yes), None);
        assert_eq!(judge(26200, false, yes), None);
    }

    #[test]
    fn en_este_pc_no_hay_ninguno() {
        assert_eq!(find(), None);
    }

    /// Lo que le pasa a un Windows sin WebView2, sin quitarle nada a este: se pregunta en un proceso aparte.
    #[test]
    fn se_nota_que_falta_webview2() {
        let empty = std::env::temp_dir().join(format!("mirror-sin-webview-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "obstacle::tests::sin_webview2", "--ignored"])
            .env("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", &empty)
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&empty).unwrap();
        assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stdout));
    }

    #[test]
    #[ignore = "la ejecuta la anterior en un proceso aparte"]
    fn sin_webview2() {
        assert_eq!(find(), Some(Obstacle::NoWebView));
    }
}
