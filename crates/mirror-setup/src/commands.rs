//! Las órdenes de `slipcast-host.exe` que cambian la versión instalada.
//!
//! Las lanza otra versión de Slipcast, así que cómo terminan no puede cambiar nunca: 0 si todo quedó como se
//! pedía; 1 si no se tocó nada, o se deshizo; 2 si algo quedó a medias. Lo que se anote con `log` va a
//! `registro\version.log`, en la carpeta de datos.

use crate::names::SERVICE;
use crate::package::Package;
use crate::setup::{change, Aftermath, During, Failure, Progress, Said, SetupError, Step};
use crate::windows::{harden, service, Windows};
use sha2::{Digest, Sha256};
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

/// La de este programa, que es la de todo el proyecto.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `actualizar --paquete <ruta> --huella <sha256>`. La lanza el servicio de la versión instalada y la cumple
/// la nueva, desde una copia fuera de la carpeta de programa. Vuelve cuando la nueva ya dio señales de vida, o
/// cuando la de antes funciona otra vez.
pub fn update(package: &Path, digest: [u8; 32]) -> ExitCode {
    obey("actualizar", |system| {
        const WHAT: Said = (
            "No se pudo abrir el paquete de la versión nueva",
            "The new version's package couldn't be opened",
        );
        let bytes = std::fs::read(package).during(WHAT).map_err(untouched)?;
        let package = open(&bytes, digest).during(WHAT).map_err(untouched)?;
        log::info!("se va a poner la {}", package.version());
        change::update(system, &package, &mut each_step())
    })
}

/// `volver`. La lanza Windows a la tercera caída del servicio, y la cumple la versión anterior desde
/// `Slipcast.anterior`. Solo vuelve atrás si [`crate::state`] dice que fue la nueva la que falló; si no,
/// arranca el servicio y termina.
pub fn go_back() -> ExitCode {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    obey("volver", |system| change::go_back(system, VERSION, now.as_millis() as u64, &mut each_step()))
}

/// `rescate`. Windows la arranca en lugar del servicio si se fue la luz a mitad de un cambio. Deja puesta la
/// última versión buena y termina siempre con un fallo, sin decir que se detuvo: así Windows arranca el
/// servicio de verdad.
pub fn rescue() -> ExitCode {
    let rescue = || _ = obey("rescate", |system| change::rescue(system));
    // Si todo va bien no vuelve.
    if let Err(error) = service::work_and_fall(SERVICE, rescue) {
        log::error!("«rescate» solo lo puede arrancar Windows: {error}");
    }
    ExitCode::from(1)
}

fn obey(order: &str, work: impl FnOnce(&Windows) -> Result<(), Failure>) -> ExitCode {
    let ready = harden()
        .and_then(|()| Windows::new())
        .during(("No se pudo consultar Windows", "Windows couldn't be checked"));
    let result = ready.map_err(untouched).and_then(|system| work(&system));
    match &result {
        Ok(()) => log::info!("«{order}» terminó bien"),
        Err(failure) => {
            let cause = failure.detail().map(|cause| format!(" ({cause})")).unwrap_or_default();
            log::error!("«{order}» falló: {failure}{cause}");
        }
    }
    ExitCode::from(code(&result))
}

fn untouched(error: SetupError) -> Failure {
    Failure { error, aftermath: Aftermath::Kept }
}

fn code(result: &Result<(), Failure>) -> u8 {
    match result {
        Ok(()) => 0,
        Err(Failure { aftermath: Aftermath::Untouched | Aftermath::Kept, .. }) => 1,
        Err(Failure { aftermath: Aftermath::Damaged(_), .. }) => 2,
    }
}

/// La huella ya la comprobó quien lo descargó. Aquí se mira lo que se va a usar, ya en memoria.
fn open(bytes: &[u8], digest: [u8; 32]) -> io::Result<Package<'_>> {
    if Sha256::digest(bytes)[..] != digest {
        return Err(io::Error::other("no es el que se anunció"));
    }
    Package::open(bytes).map_err(|_| io::Error::other("está dañado"))
}

/// Nadie mira el progreso: basta con anotar cada paso.
fn each_step() -> impl FnMut(Progress) {
    let mut last: Option<Step> = None;
    move |progress| {
        if last.replace(progress.step) != Some(progress.step) {
            log::info!("{}", progress.step.text());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::write_package;

    /// Los lee la versión que lanzó la orden, que es otra.
    #[test]
    fn cada_final_tiene_su_codigo() {
        let failed = |aftermath| Err(Failure { error: SetupError::Busy, aftermath });
        assert_eq!(code(&Ok(())), 0);
        assert_eq!(code(&failed(Aftermath::Untouched)), 1);
        assert_eq!(code(&failed(Aftermath::Kept)), 1);
        assert_eq!(code(&failed(Aftermath::Damaged(vec!["restaurar el servicio"]))), 2);
    }

    #[test]
    fn el_paquete_tiene_que_ser_el_que_se_anuncio() {
        let mut bytes = Vec::new();
        write_package("0.5.0", &[("slipcast-host.exe", b"host")], &mut bytes).unwrap();
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        assert_eq!(open(&bytes, digest).unwrap().version(), "0.5.0");
        assert!(open(&bytes, [0; 32]).is_err());
        assert!(
            open(b"otra cosa", Sha256::digest(b"otra cosa").into()).is_err(),
            "tiene su huella, pero no vale"
        );
    }
}
