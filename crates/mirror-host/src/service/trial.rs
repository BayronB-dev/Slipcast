//! «Probar el video»: lanza `slipcast-host prueba` en la sesión de la persona, con los permisos del agente, y
//! cuenta cómo fue. Solo cuando alguien lo pide.

use super::launch::{active_session, Child};
use super::supervisor::Launch;
use crate::agent::video::trial::{arguments, summary};
use std::io;
use std::path::Path;
use std::time::Duration;

/// Una que se corta también sirve: lo que dejó escrito dice hasta dónde llegó.
const PATIENCE: Duration = Duration::from_secs(60);
const FILE: &str = "prueba.json";
/// Cómo se llama en Diagnóstico.
pub const ROW: &str = "Prueba de video";

/// Tarda hasta un minuto: corre en su propio hilo. `launch`: cómo se lanza el agente.
pub fn run(launch: &Launch, folder: &Path) -> Vec<(String, String)> {
    let result = folder.join(FILE);
    // Lo que quedara de otra no es de esta.
    let _ = std::fs::remove_file(&result);
    if let Err(error) = test(launch, &result) {
        log::error!("no se pudo probar el video: {error}");
        return vec![(ROW.into(), format!("no se pudo hacer: {error}"))];
    }
    let written = std::fs::read(&result).unwrap_or_default();
    let _ = std::fs::remove_file(&result);
    if written.is_empty() {
        return vec![(ROW.into(), "no llegó a empezar".into())];
    }
    summary(&String::from_utf8_lossy(&written))
}

fn test(launch: &Launch, result: &Path) -> io::Result<()> {
    let session = match (launch.privileged, active_session()) {
        (false, _) => None,
        (true, None) => return Err(io::Error::other("Windows está cambiando de sesión")),
        (true, session) => session,
    };
    let child = Child::launch(&launch.exe, &arguments(result), session)?;
    if !child.wait(PATIENCE) {
        log::warn!("la prueba de video no terminó a tiempo");
    }
    Ok(())
}
