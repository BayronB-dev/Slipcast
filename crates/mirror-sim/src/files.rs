//! Los archivos que manda el PC, recibidos como los recibe la app.

use anyhow::{ensure, Context, Result};
use mirror_proto::session::BulkMsg;
use mirror_proto::DeviceId;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Files {
    /// Sin carpeta no se acepta ninguno.
    folder: Option<PathBuf>,
    open: HashMap<(DeviceId, u32), Incoming>,
    done: Vec<String>,
}

struct Incoming {
    name: String,
    file: File,
    size: u64,
    received: u64,
}

impl Files {
    pub fn save_in(&mut self, folder: &Path) {
        self.folder = Some(folder.into());
    }

    /// Los que llegaron enteros desde la última vez que se preguntó.
    pub fn take_done(&mut self) -> Vec<String> {
        std::mem::take(&mut self.done)
    }

    /// Atiende lo que diga el PC. Devuelve qué contestarle.
    pub fn receive(&mut self, peer: DeviceId, msg: BulkMsg) -> Result<Option<BulkMsg>> {
        Ok(match msg {
            BulkMsg::Offer { id, name, size } => {
                let Some(folder) = &self.folder else { return Ok(Some(BulkMsg::Refuse { id })) };
                // El nombre lo pone el otro equipo: que no pueda salir de la carpeta.
                let name = Path::new(&name).file_name().context("un archivo sin nombre")?;
                std::fs::create_dir_all(folder)?;
                let file = File::create(folder.join(name))?;
                let name = name.to_string_lossy().into_owned();
                self.open.insert((peer, id), Incoming { name, file, size, received: 0 });
                Some(BulkMsg::Accept { id })
            }
            BulkMsg::Chunk { id, offset, data } => {
                let Some(incoming) = self.open.get_mut(&(peer, id)) else { return Ok(None) };
                ensure!(offset == incoming.received, "«{}» llegó desordenado", incoming.name);
                incoming.file.write_all(&data)?;
                incoming.received += data.len() as u64;
                Some(BulkMsg::Progress { id, received: incoming.received })
            }
            BulkMsg::Done { id } => {
                let Some(incoming) = self.open.remove(&(peer, id)) else { return Ok(None) };
                ensure!(incoming.received == incoming.size, "«{}» llegó incompleto", incoming.name);
                log::info!("llegó «{}», de {} bytes", incoming.name, incoming.size);
                self.done.push(incoming.name);
                Some(BulkMsg::Progress { id, received: incoming.received })
            }
            BulkMsg::Cancel { id } => {
                self.open.remove(&(peer, id));
                None
            }
            // Lo demás es para quien envía.
            _ => None,
        })
    }
}
