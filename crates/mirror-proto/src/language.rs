//! El idioma en que Slipcast habla con la persona: español o inglés.
//!
//! Los dos textos van juntos donde se usan, con [`say!`](crate::say) o [`Language::pick`]: así no puede faltar uno, y
//! el español se sigue encontrando con una búsqueda. Lo que solo va al registro se queda en español.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Es,
    En,
}

/// El de este proceso. Hasta que alguien lo diga, español.
static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Language {
    pub const ALL: [Self; 2] = [Self::Es, Self::En];

    /// El de este proceso. Solo sirve en los que hablan con una sola persona: el servicio atiende a varias.
    pub fn current() -> Self {
        match CURRENT.load(Ordering::Relaxed) {
            0 => Self::Es,
            _ => Self::En,
        }
    }

    pub fn speak(self) {
        CURRENT.store(self as u8, Ordering::Relaxed);
    }

    pub fn pick<T>(self, es: T, en: T) -> T {
        match self {
            Self::Es => es,
            Self::En => en,
        }
    }

    /// `es` o `en`, como se guarda y como se pasa entre procesos.
    pub fn code(self) -> &'static str {
        self.pick("es", "en")
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.code() == code.trim())
    }

    /// Quien no usa el español lee el inglés, sea cual sea su idioma.
    pub fn of_windows(id: u16) -> Self {
        const SPANISH: u16 = 0x0A;
        if id & 0x3FF == SPANISH {
            Self::Es
        } else {
            Self::En
        }
    }

    /// El de Windows para la persona que ejecuta este proceso.
    #[cfg(windows)]
    pub fn of_user() -> Self {
        // SAFETY: no recibe nada y no puede fallar.
        Self::of_windows(unsafe { GetUserDefaultUILanguage() })
    }

    /// El de la instalación de Windows, para lo que ven todas las cuentas y solo se puede escribir en uno. Quizá no lo use
    /// nadie: un Windows en inglés al que se le puso el español sigue diciendo que está en inglés.
    #[cfg(windows)]
    pub fn of_machine() -> Self {
        // SAFETY: no recibe nada y no puede fallar.
        Self::of_windows(unsafe { GetSystemDefaultUILanguage() })
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
    fn GetSystemDefaultUILanguage() -> u16;
}

/// Un texto en los dos idiomas a la vez, para quien lo escribe sin saber quién lo leerá: otro hilo, otro proceso o algo
/// que se guarda y se enseña después.
///
/// `{}` lo escribe en español, como van los registros, y `{:+}` en inglés. Así también se puede contar en los dos un
/// error de `anyhow` que lo lleve dentro, porque él no cambia el formato con que se escribe cada una de sus causas.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Both {
    es: Cow<'static, str>,
    en: Cow<'static, str>,
}

pub fn both(es: impl Into<Cow<'static, str>>, en: impl Into<Cow<'static, str>>) -> Both {
    Both { es: es.into(), en: en.into() }
}

impl Both {
    pub fn text(&self, language: Language) -> &str {
        language.pick(&self.es, &self.en)
    }
}

impl fmt::Display for Both {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.text(if f.sign_plus() { Language::En } else { Language::Es }))
    }
}

impl std::error::Error for Both {}

/// `say!(idioma, "en español", "in English")`: el que toque, como `String`. Los dos admiten lo mismo que `format!`,
/// con las variables dentro (`{name}`) o detrás; detrás, los dos textos las reciben todas.
#[macro_export]
macro_rules! say {
    ($language:expr, $es:literal, $en:literal $(, $($given:tt)*)?) => {
        match $language {
            $crate::language::Language::Es => format!($es $(, $($given)*)?),
            $crate::language::Language::En => format!($en $(, $($given)*)?),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::Language::{self, En, Es};
    use super::{both, Both};

    #[test]
    fn dice_lo_mismo_en_los_dos() {
        let name = "moto g60";
        assert_eq!(say!(Es, "Ver {name}", "View {name}"), "Ver moto g60");
        assert_eq!(say!(En, "Ver {name}", "View {name}"), "View moto g60");
        assert_eq!(say!(En, "Faltan {}", "{} left", 1 + 2), "3 left");
        assert_eq!(say!(Es, "Faltan {n}", "{n} left", n = 3), "Faltan 3");
        assert_eq!((Es.pick("sí", "yes"), En.pick("sí", "yes")), ("sí", "yes"));
    }

    /// Lo escribe un proceso y lo lee otro, que es quien sabe en qué idioma.
    #[test]
    fn uno_sin_redactar_viaja_en_los_dos() {
        let code = 5;
        let text = both(format!("no se pudo abrir ({code})"), format!("couldn't open it ({code})"));
        let arrived: Both = crate::decode(&crate::encode(&text)).unwrap();
        assert_eq!((arrived.text(Es), arrived.text(En)), ("no se pudo abrir (5)", "couldn't open it (5)"));
        assert_eq!((format!("{arrived}"), format!("{arrived:+}")), (text.es.into(), text.en.into()));
    }

    #[test]
    fn cualquier_espanol_es_espanol_y_lo_demas_ingles() {
        // España, México, Colombia, Estados Unidos en español.
        for id in [0x0C0A, 0x080A, 0x240A, 0x540A] {
            assert_eq!(Language::of_windows(id), Es, "{id:#x}");
        }
        // Inglés, francés, portugués y catalán.
        for id in [0x0409, 0x040C, 0x0416, 0x0403] {
            assert_eq!(Language::of_windows(id), En, "{id:#x}");
        }
    }

    #[test]
    fn se_guarda_y_se_reconoce() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
            assert_eq!(serde_json::to_string(&language).unwrap(), format!("\"{}\"", language.code()));
        }
        assert_eq!((Language::from_code("en\r\n"), Language::from_code("fr")), (Some(En), None));
        assert_eq!(Language::default(), Es);
    }
}
