use crate::{Brand, Connected, Help, Role};
use mirror_proto::{say, Language};
use std::fmt;

/// Por qué no se pudo seguir. Escrito dice qué pasó y qué hacer, en el idioma de este proceso y listo para mostrarlo a
/// quien prepara un celular; a quien prepara un televisor, [`on_television`](Self::on_television).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CableError {
    Cancelled,
    AdbMissing,
    AdbFailed,
    ApkDamaged,
    Disconnected,
    NotReady(Connected),
    Timeout,
    /// La versión de Android que tiene.
    AndroidTooOld(String),
    Not64Bits,
    /// Para seguir hace falta que la persona lo confirme y repetir con [`Order::replace`](crate::Order).
    SignatureMismatch,
    UninstallFailed,
    NoSpace,
    InstallBlocked(Brand),
    /// El motivo como lo escribe Android; vacío si no dijo ninguno.
    InstallFailed(String),
    AppSilent,

    // Solo al preparar un televisor, por la red.
    BadAddress,
    BadCode,
    NotReached,
    CodeRejected,
    NotAccepted,
    /// Ya aceptó este PC: falta su otra dirección, y con ella no hace falta otro código.
    NoPort,
    /// Lo que es en realidad, con el nombre que le da su fabricante.
    NotTelevision(String),
}

impl fmt::Display for CableError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.told(Language::current(), Role::Phone))
    }
}

impl CableError {
    /// Lo mismo con los pasos de su marca, si los tiene. `None`: vale el texto de siempre.
    pub fn help(&self) -> Option<Help> {
        self.guide(Language::current())
    }

    pub(crate) fn guide(&self, language: Language) -> Option<Help> {
        let steps = match self {
            Self::InstallBlocked(brand) => brand.install(language),
            _ => &[],
        };
        let text = language.pick(
            "El celular bloqueó la instalación. Haz esto:",
            "The phone blocked the installation. Do this:",
        );
        (!steps.is_empty()).then_some(Help { text, steps })
    }

    /// Lo mismo, para quien prepara un televisor: ahí no hay cable ni pantalla que desbloquear.
    pub fn on_television(&self) -> String {
        self.told(Language::current(), Role::Helper)
    }

    /// Solo cambia de verdad lo que en un televisor se hace de otra forma. En lo demás basta con nombrarlo.
    pub(crate) fn told(&self, language: Language, role: Role) -> String {
        let device = role.device(language);
        let same = |es: &'static str, en: &'static str| language.pick(es, en).to_owned();
        match (self, role) {
            (Self::Cancelled, _) => same("Se canceló la preparación.", "Setup was canceled."),
            (Self::AdbMissing, _) => same(
                "Falta una pieza de Slipcast en este PC (adb.exe). Vuelve a instalar Slipcast.",
                "A part of Slipcast is missing from this PC (adb.exe). Install Slipcast again.",
            ),
            (Self::AdbFailed, Role::Phone) => same(
                "La conexión por cable no funcionó en este PC. Cierra Slipcast, ábrelo otra vez y repite.",
                "The cable connection didn't work on this PC. Close Slipcast, open it again, and try once more.",
            ),
            (Self::AdbFailed, Role::Helper) => same(
                "La conexión con el televisor no funcionó en este PC. Cierra Slipcast, ábrelo otra vez y repite.",
                "The connection to the TV didn't work on this PC. Close Slipcast, open it again, and try once more.",
            ),
            (Self::ApkDamaged, _) => say!(
                language,
                "La app para el {device} falta o está dañada en este PC. Vuelve a instalar Slipcast.",
                "The app for the {device} is missing or damaged on this PC. Install Slipcast again."
            ),
            (Self::Disconnected | Self::NotReady(_) | Self::Timeout, Role::Helper) => same(
                "El televisor dejó de responder. Comprueba que siga encendido y en la misma red que este PC, y repite.",
                "The TV stopped responding. Check that it's still on and on the same network as this PC, and try again.",
            ),
            (Self::Disconnected, Role::Phone) => same(
                "Se perdió la conexión con el celular. Revisa el cable y repite.",
                "The connection to the phone was lost. Check the cable and try again.",
            ),
            (Self::NotReady(phone), Role::Phone) => phone.told(language).unwrap_or_default().into(),
            (Self::Timeout, Role::Phone) => same(
                "El celular tardó demasiado en responder. Desbloquéalo, revisa el cable y repite.",
                "The phone took too long to respond. Unlock it, check the cable, and try again.",
            ),
            (Self::AndroidTooOld(version), _) => say!(
                language,
                "Slipcast necesita Android 11 o posterior, y este {device} tiene Android {version}.",
                "Slipcast needs Android 11 or later, and this {device} has Android {version}."
            ),
            (Self::Not64Bits, Role::Phone) => same(
                "Slipcast solo funciona en celulares de 64 bits, y este no lo es.",
                "Slipcast only works on 64-bit phones, and this isn't one.",
            ),
            (Self::Not64Bits, Role::Helper) => same(
                "Este televisor usa un Android de 32 bits, y Slipcast todavía no tiene una versión para él.",
                "This TV runs a 32-bit version of Android, and Slipcast doesn't have an app for it yet.",
            ),
            (Self::SignatureMismatch, _) => say!(
                language,
                "El {device} tiene otra copia de Slipcast, firmada con una clave distinta, y no se puede actualizar. \
                 Para instalar esta hay que borrar la otra, con sus ajustes y su unión con este PC.",
                "The {device} has another copy of Slipcast, signed with a different key, and it can't be updated. \
                 To install this one, the other has to be deleted, along with its settings and its pairing with this PC."
            ),
            (Self::UninstallFailed, _) => say!(
                language,
                "No se pudo borrar la copia anterior de Slipcast. Desinstálala en el {device} y repite.",
                "The previous copy of Slipcast couldn't be deleted. Uninstall it on the {device} and try again."
            ),
            (Self::NoSpace, Role::Phone) => same(
                "El celular no tiene espacio suficiente. Libera unos 200 MB y repite.",
                "The phone doesn't have enough space. Free up about 200 MB and try again.",
            ),
            (Self::NoSpace, Role::Helper) => same(
                "El televisor no tiene espacio suficiente. Quita alguna app y repite.",
                "The TV doesn't have enough space. Remove an app and try again.",
            ),
            (Self::InstallBlocked(_), Role::Phone) => same(
                "El celular bloqueó la instalación. Desbloquéalo, repite y acepta el aviso que aparezca. Si no aparece \
                 ninguno, en Opciones para desarrolladores desactiva «Verificar aplicaciones por USB» o, si es Xiaomi, \
                 activa «Instalar vía USB».",
                "The phone blocked the installation. Unlock it, try again, and accept the message that appears. If \
                 none does, open Developer options and turn off “Verify apps over USB” or, on a Xiaomi, turn on \
                 “Install via USB”.",
            ),
            (Self::InstallBlocked(_), Role::Helper) => same(
                "El televisor bloqueó la instalación. Repite y acepta el aviso que aparezca en su pantalla.",
                "The TV blocked the installation. Try again and accept the message that appears on its screen.",
            ),
            (Self::InstallFailed(why), _) => {
                let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
                say!(
                    language,
                    "El {device} no pudo instalar Slipcast{why}. Reinícialo y repite.",
                    "The {device} couldn't install Slipcast{why}. Restart it and try again."
                )
            }
            (Self::AppSilent, Role::Phone) => same(
                "Slipcast no contesta en el celular. Desbloquea el celular, abre Slipcast en él y repite.",
                "Slipcast isn't responding on the phone. Unlock the phone, open Slipcast on it, and try again.",
            ),
            (Self::AppSilent, Role::Helper) => same(
                "Slipcast no contesta en el televisor. Ábrelo allí y repite.",
                "Slipcast isn't responding on the TV. Open it there and try again.",
            ),
            (Self::BadAddress, _) => same(
                "Escribe la dirección completa, también los números que van después de los dos puntos. Por ejemplo: \
                 192.168.1.86:37205.",
                "Enter the full address, including the numbers after the colon. For example: 192.168.1.86:37205.",
            ),
            (Self::BadCode, _) => same("El código tiene seis números.", "The code has six digits."),
            (Self::NotReached, _) => same(
                "No se llega al televisor en esa dirección. Compruébala, no cierres la pantalla donde aparece y revisa \
                 que el televisor esté en la misma red que este PC.",
                "The TV can't be reached at that address. Check it, keep open the screen where it appears, and make \
                 sure the TV is on the same network as this PC.",
            ),
            (Self::CodeRejected, _) => same(
                "El televisor no aceptó el código. Compruébalo. Si cerraste esa pantalla, copia otra vez los dos \
                 datos: cambian cada vez que se abre.",
                "The TV didn't accept the code. Check it. If you closed that screen, copy both again: they change \
                 every time it opens.",
            ),
            (Self::NotAccepted, _) => same(
                "El televisor no dejó entrar a este PC. Pide en él un código nuevo y escríbelo aquí.",
                "The TV didn't let this PC in. Get a new code on it and enter it here.",
            ),
            (Self::NoPort, _) => same(
                "Falta la otra dirección del televisor: la que se ve ahora en «Depuración inalámbrica», en «Dirección \
                 IP y puerto». No hace falta otro código.",
                "The TV's other address is missing: the one now shown in “Wireless debugging”, under “IP address & \
                 Port”. You don't need another code.",
            ),
            (Self::NotTelevision(model), _) => say!(
                language,
                "Eso no es un televisor, sino «{model}». Un celular se prepara por cable.",
                "That isn't a TV, it's “{model}”. A phone is set up with a cable."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Language::{En, Es};

    /// Uno de cada, salvo el que dice qué se conectó en realidad.
    fn every_error() -> Vec<CableError> {
        let serial = || "192.168.1.86:41235".to_owned();
        vec![
            CableError::Cancelled,
            CableError::AdbMissing,
            CableError::AdbFailed,
            CableError::ApkDamaged,
            CableError::Disconnected,
            CableError::NotReady(Connected::Unauthorized { serial: serial() }),
            CableError::NotReady(Connected::Offline { serial: serial() }),
            CableError::Timeout,
            CableError::AndroidTooOld("10".into()),
            CableError::Not64Bits,
            CableError::SignatureMismatch,
            CableError::UninstallFailed,
            CableError::NoSpace,
            CableError::InstallBlocked(Brand::default()),
            CableError::InstallFailed("INSTALL_FAILED_X".into()),
            CableError::InstallFailed(String::new()),
            CableError::AppSilent,
            CableError::BadAddress,
            CableError::BadCode,
            CableError::NotReached,
            CableError::CodeRejected,
            CableError::NotAccepted,
            CableError::NoPort,
        ]
    }

    #[test]
    fn a_quien_prepara_un_televisor_no_se_le_habla_de_cables() {
        let not_there =
            [(Es, ["celular", "cable", "USB", "esbloqu"]), (En, ["phone", "cable", "USB", "nlock"])];
        for (language, words) in not_there {
            for error in every_error() {
                let text = error.told(language, Role::Helper);
                for wrong in words {
                    assert!(!text.contains(wrong), "{error:?}: {text}");
                }
            }
        }
        let old = CableError::AndroidTooOld("10".into());
        assert_eq!(old.on_television(), old.told(Es, Role::Helper));
        assert!(old.told(Es, Role::Helper).contains("televisor tiene Android 10"));
        assert!(old.told(En, Role::Helper).contains("TV has Android 10"));
        // Aquí sí: es lo que se conectó.
        for language in Language::ALL {
            let text = CableError::NotTelevision("moto g(60)".into()).told(language, Role::Helper);
            assert!(text.contains("moto g(60)"), "{text}");
        }
    }

    #[test]
    fn cada_uno_es_una_frase_entera_en_los_dos_idiomas() {
        for error in every_error() {
            for role in [Role::Phone, Role::Helper] {
                let [spanish, english] = Language::ALL.map(|language| error.told(language, role));
                assert_ne!(spanish, english, "{error:?}");
                for text in [&spanish, &english] {
                    assert!(
                        text.ends_with('.') && text.len() > 15 && !text.contains("  "),
                        "{error:?}: {text}"
                    );
                }
                assert!(!english.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '«', '¿']), "{english}");
            }
        }
    }

    #[test]
    fn un_motivo_que_no_se_sabe_no_deja_un_hueco() {
        let failed = |why: &str| CableError::InstallFailed(why.into()).to_string();
        assert_eq!(
            failed("INSTALL_FAILED_X"),
            "El celular no pudo instalar Slipcast (INSTALL_FAILED_X). Reinícialo y repite."
        );
        assert_eq!(failed(""), "El celular no pudo instalar Slipcast. Reinícialo y repite.");
    }
}
