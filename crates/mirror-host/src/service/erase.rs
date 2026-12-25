//! Al desinstalar sin conservar los dispositivos, que el punto de encuentro olvide a este PC.

use super::cloud;
use super::store::Store;
use anyhow::Context;
use std::path::Path;
use std::time::Duration;

/// Hay una persona esperando a que termine de desinstalarse.
const PATIENCE: Duration = Duration::from_secs(8);

/// `slipcast-host borrar-nube --datos <carpeta>`, con el servicio ya parado. Si falla no pasa nada: un grupo
/// que nadie borra caduca solo.
pub fn run(data: &Path) -> anyhow::Result<()> {
    let Some(saved) = Store::peek(data).context("no se pudieron leer los datos")? else { return Ok(()) };
    let address = cloud::address(&saved.settings, cloud::official().as_deref());
    // A quien usa solo la red de casa no se le sale a internet ni para esto.
    let Some(url) = address.filter(|_| !saved.settings.lan_only) else { return Ok(()) };
    mirror_core::erase_cloud(&saved.seed(), &url, PATIENCE)
        .context("el punto de encuentro no confirmó que olvidara a este PC")
}

#[cfg(test)]
mod tests {
    use super::super::store::tests::Folder;
    use super::*;
    use mirror_proto::ipc::CloudChoice;

    /// Quien no llegó a usar Slipcast, o no salía de casa, no tiene nada fuera que borrar, y preguntar por la
    /// identidad de este PC no puede crearle una.
    #[test]
    fn sin_nada_que_borrar_no_llama_a_nadie_ni_crea_nada() {
        let folder = Folder::new();
        run(&folder.0).unwrap();
        assert!(!folder.0.exists());
        std::fs::create_dir_all(&folder.0).unwrap();
        run(&folder.0).unwrap();
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);

        let store = Store::open(&folder.0, false).unwrap();
        let mut saved = store.load().unwrap();
        saved.settings.lan_only = true;
        saved.settings.cloud = CloudChoice::Own;
        saved.settings.cloud_url = Some("https://no-contesta.invalid".to_owned());
        store.save(&saved).unwrap();
        run(&folder.0).unwrap();
    }
}
