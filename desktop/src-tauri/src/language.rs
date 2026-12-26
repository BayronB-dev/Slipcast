//! En qué idioma habla la app: el que eligió la persona o, si no eligió ninguno, el de Windows.
//!
//! Lo elegido va en un archivo suelto, y no con los ajustes: esos son de todo el PC, y el idioma es de cada cuenta y
//! hace falta aunque el servicio no conteste. También lo lee el instalador.

use mirror_proto::Language;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// En la carpeta de ajustes de la app. Dentro, `es` o `en`; sin él, el de Windows.
const FILE: &str = "idioma";

pub struct Choice {
    file: PathBuf,
    chosen: Option<Language>,
    windows: Language,
    /// Cambia el de todo el programa. Las pruebas corren a la vez en uno solo, y no pueden cambiárselo a las demás.
    speak: fn(Language),
}

impl Choice {
    /// Lo que se eligió la última vez. Desde ahora se habla así.
    pub fn load(folder: &Path) -> Self {
        Self::with(folder, Language::of_user(), Language::speak)
    }

    fn with(folder: &Path, windows: Language, speak: fn(Language)) -> Self {
        let file = folder.join(FILE);
        let chosen = fs::read_to_string(&file).ok().and_then(|code| Language::from_code(&code));
        let choice = Self { file, chosen, windows, speak };
        speak(choice.now());
        choice
    }

    /// El que eligió la persona. `None`: el de Windows.
    pub fn chosen(&self) -> Option<Language> {
        self.chosen
    }

    pub fn now(&self) -> Language {
        self.chosen.unwrap_or(self.windows)
    }

    /// Vale desde ya, aunque no se pueda guardar.
    pub fn choose(&mut self, chosen: Option<Language>) -> io::Result<()> {
        self.chosen = chosen;
        (self.speak)(self.now());
        match chosen {
            Some(language) => {
                // La primera vez puede que todavía no haya carpeta.
                fs::create_dir_all(self.file.parent().unwrap_or(&self.file))?;
                fs::write(&self.file, language.code())
            }
            None => fs::remove_file(&self.file).or_else(|e| match e.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::tests::some_folder;

    impl Choice {
        /// En un Windows en español, y sin cambiarle el idioma a las demás pruebas.
        pub fn silent(folder: &Path) -> Self {
            Self::with(folder, Language::Es, |_| {})
        }
    }

    #[test]
    fn se_recuerda_de_una_vez_a_otra() {
        let folder = some_folder();
        let mut choice = Choice::silent(&folder);
        assert_eq!((choice.chosen(), choice.now()), (None, Language::Es), "sin elegir, el de Windows");
        choice.choose(Some(Language::En)).unwrap();
        assert_eq!(fs::read_to_string(folder.join("idioma")).unwrap(), "en", "así lo lee el instalador");
        let mut again = Choice::silent(&folder);
        assert_eq!((again.chosen(), again.now()), (Some(Language::En), Language::En));
        for _ in 0..2 {
            again.choose(None).unwrap();
            assert_eq!((again.now(), folder.join("idioma").exists()), (Language::Es, false));
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn un_archivo_estropeado_es_como_ninguno() {
        let folder = some_folder();
        fs::create_dir_all(&folder).unwrap();
        for (content, chosen) in
            [("en\r\n", Some(Language::En)), ("", None), ("fr", None), ("\u{0}\u{0}", None)]
        {
            fs::write(folder.join("idioma"), content).unwrap();
            assert_eq!(Choice::silent(&folder).chosen(), chosen, "{content:?}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn si_no_se_puede_guardar_se_habla_asi_mientras_dure() {
        // Donde tendría que ir la carpeta hay un archivo.
        let blocked = some_folder();
        fs::write(&blocked, "").unwrap();
        let mut choice = Choice::silent(&blocked.join("app"));
        assert!(choice.choose(Some(Language::En)).is_err());
        assert_eq!((choice.chosen(), choice.now()), (Some(Language::En), Language::En));
        fs::remove_file(blocked).unwrap();
    }
}
