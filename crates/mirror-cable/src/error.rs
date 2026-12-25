use crate::{Brand, Connected, Help};

/// Por qué no se pudo seguir. Cada texto dice qué pasó y qué hacer, listo para mostrarlo.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CableError {
    #[error("Se canceló la preparación.")]
    Cancelled,
    #[error("Falta una pieza de Slipcast en este PC (adb.exe). Vuelve a instalar Slipcast.")]
    AdbMissing,
    #[error("La conexión por cable no funcionó en este PC. Cierra Slipcast, ábrelo otra vez y repite.")]
    AdbFailed,
    #[error("La app para el celular falta o está dañada en este PC. Vuelve a instalar Slipcast.")]
    ApkDamaged,
    #[error("Se perdió la conexión con el celular. Revisa el cable y repite.")]
    Disconnected,
    #[error("{}", .0.help().unwrap_or_default())]
    NotReady(Connected),
    #[error("El celular tardó demasiado en responder. Desbloquéalo, revisa el cable y repite.")]
    Timeout,
    #[error("Slipcast necesita Android 11 o posterior, y este celular tiene Android {0}.")]
    AndroidTooOld(String),
    #[error("Slipcast solo funciona en celulares de 64 bits, y este no lo es.")]
    Not64Bits,
    /// Para seguir hace falta que la persona lo confirme y repetir con [`Order::replace`](crate::Order).
    #[error(
        "El celular tiene otra copia de Slipcast, firmada con una clave distinta, y no se puede actualizar. \
         Para instalar esta hay que borrar la otra, con sus ajustes y su unión con este PC."
    )]
    SignatureMismatch,
    #[error("No se pudo borrar la copia anterior de Slipcast. Desinstálala en el celular y repite.")]
    UninstallFailed,
    #[error("El celular no tiene espacio suficiente. Libera unos 200 MB y repite.")]
    NoSpace,
    #[error(
        "El celular bloqueó la instalación. Desbloquéalo, repite y acepta el aviso que aparezca. Si no aparece \
         ninguno, en Opciones para desarrolladores desactiva «Verificar aplicaciones por USB» o, si es Xiaomi, \
         activa «Instalar vía USB»."
    )]
    InstallBlocked(Brand),
    #[error("El celular no pudo instalar Slipcast ({0}). Reinícialo y repite.")]
    InstallFailed(String),
    #[error("Slipcast no contesta en el celular. Desbloquea el celular, abre Slipcast en él y repite.")]
    AppSilent,

    // Solo al preparar un televisor, por la red.
    #[error(
        "Escribe la dirección completa, también los números que van después de los dos puntos. Por ejemplo: \
         192.168.1.86:37205."
    )]
    BadAddress,
    #[error("El código tiene seis números.")]
    BadCode,
    #[error(
        "No se llega al televisor en esa dirección. Compruébala, no cierres la pantalla donde aparece y revisa \
         que el televisor esté en la misma red que este PC."
    )]
    NotReached,
    #[error(
        "El televisor no aceptó el código. Compruébalo. Si cerraste esa pantalla, copia otra vez los dos datos: \
         cambian cada vez que se abre."
    )]
    CodeRejected,
    #[error("El televisor no dejó entrar a este PC. Pide en él un código nuevo y escríbelo aquí.")]
    NotAccepted,
    /// Ya aceptó este PC: falta su otra dirección, y con ella no hace falta otro código.
    #[error(
        "Falta la otra dirección del televisor: la que se ve ahora en «Depuración inalámbrica», en «Dirección IP \
         y puerto». No hace falta otro código."
    )]
    NoPort,
    #[error("Eso no es un televisor, sino «{0}». Un celular se prepara por cable.")]
    NotTelevision(String),
}

impl CableError {
    /// Lo mismo con los pasos de su marca, si los tiene. `None`: vale el texto de siempre.
    pub fn help(&self) -> Option<Help> {
        let steps = match self {
            Self::InstallBlocked(brand) => brand.install(),
            _ => &[],
        };
        (!steps.is_empty()).then_some(Help { text: "El celular bloqueó la instalación. Haz esto:", steps })
    }

    /// Lo mismo, para quien prepara un televisor: ahí no hay cable ni pantalla que desbloquear.
    pub fn on_television(&self) -> String {
        match self {
            Self::AdbFailed => {
                "La conexión con el televisor no funcionó en este PC. Cierra Slipcast, ábrelo otra vez y repite."
            }
            Self::ApkDamaged => {
                "La app para el televisor falta o está dañada en este PC. Vuelve a instalar Slipcast."
            }
            Self::Disconnected | Self::NotReady(_) | Self::Timeout => {
                "El televisor dejó de responder. Comprueba que siga encendido y en la misma red que este PC, y \
                 repite."
            }
            Self::Not64Bits => {
                "Este televisor usa un Android de 32 bits, y Slipcast todavía no tiene una versión para él."
            }
            Self::NoSpace => "El televisor no tiene espacio suficiente. Quita alguna app y repite.",
            Self::InstallBlocked(_) => {
                "El televisor bloqueó la instalación. Repite y acepta el aviso que aparezca en su pantalla."
            }
            Self::AppSilent => "Slipcast no contesta en el televisor. Ábrelo allí y repite.",
            same => return same.to_string().replace("celular", "televisor"),
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quien_prepara_un_televisor_no_se_le_habla_de_cables() {
        let serial = || "192.168.1.86:41235".to_owned();
        for error in [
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
            CableError::AppSilent,
            CableError::BadAddress,
            CableError::BadCode,
            CableError::NotReached,
            CableError::CodeRejected,
            CableError::NotAccepted,
            CableError::NoPort,
        ] {
            let text = error.on_television();
            for wrong in ["celular", "cable", "USB", "esbloqu", "  "] {
                assert!(!text.contains(wrong), "{error:?}: {text}");
            }
            assert!(text.ends_with('.') && text.len() > 20, "{text}");
        }
        assert!(CableError::AndroidTooOld("10".into())
            .on_television()
            .contains("televisor tiene Android 10"));
        // Aquí sí: es lo que se conectó.
        assert!(CableError::NotTelevision("moto g(60)".into()).to_string().contains("moto g(60)"));
    }
}
