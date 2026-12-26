//! «Probar el video»: lanza `slipcast-host prueba` en la sesión de la persona, con los permisos del agente, y
//! cuenta cómo fue. Solo cuando alguien lo pide.

use super::launch::{active_session, Child};
use super::supervisor::Launch;
use crate::agent::video::trial::{arguments, notes, Note};
use crate::win::reason;
use mirror_proto::language::both;
use std::io;
use std::path::Path;
use std::time::Duration;

/// Una que se corta también sirve: lo que dejó escrito dice hasta dónde llegó.
const PATIENCE: Duration = Duration::from_secs(60);
const FILE: &str = "prueba.json";

/// Tarda hasta un minuto: corre en su propio hilo. `launch`: cómo se lanza el agente. Devuelve lo que la prueba dejó
/// escrito: cada ventana lo lee en su idioma.
pub fn run(launch: &Launch, folder: &Path) -> Vec<Note> {
    let result = folder.join(FILE);
    // Lo que quedara de otra no es de esta.
    let _ = std::fs::remove_file(&result);
    if let Err(error) = test(launch, &result) {
        log::error!("no se pudo probar el video: {error}");
        let why = reason(&error);
        return vec![Note::Unable(both(
            format!("no se pudo hacer: {why}"),
            format!("it couldn't run: {why:+}"),
        ))];
    }
    let written = std::fs::read(&result).unwrap_or_default();
    let _ = std::fs::remove_file(&result);
    let notes = notes(&String::from_utf8_lossy(&written));
    if notes.is_empty() {
        return vec![Note::Unable(both("no llegó a empezar", "it didn't start"))];
    }
    notes
}

fn test(launch: &Launch, result: &Path) -> io::Result<()> {
    let session = match (launch.privileged, active_session()) {
        (false, _) => None,
        (true, None) => {
            let why = both("Windows está cambiando de sesión", "Windows is switching between users");
            return Err(io::Error::other(why));
        }
        (true, session) => session,
    };
    let child = Child::launch(&launch.exe, &arguments(result), session)?;
    if !child.wait(PATIENCE) {
        log::warn!("la prueba de video no terminó a tiempo");
    }
    Ok(())
}
