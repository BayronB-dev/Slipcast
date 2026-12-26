//! `vivo.json`: el servicio recién puesto le dice a quien lo puso que está bien.
//!
//! Los dos son de la misma versión, así que su forma sí puede cambiar de una a otra.

use crate::state::Change;
use crate::windows::files;
use mirror_proto::language::{both, Both};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// Cómo está el servicio que se acaba de poner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Life {
    pub version: String,
    /// El identificador de este PC.
    pub id: String,
    /// Cuántos dispositivos tiene unidos.
    pub peers: usize,
    /// Tiene abierto su puerto.
    pub port: bool,
    /// El agente está listo.
    pub agent: bool,
}

impl Life {
    /// Lo cuenta en [`crate::names::Paths::life`]. Hay que repetirlo cada vez que cambie.
    pub fn tell(&self, file: &Path) -> io::Result<()> {
        files::replace(file, &serde_json::to_vec(self)?)
    }

    pub(crate) fn heard(file: &Path) -> Option<Self> {
        serde_json::from_slice(&files::read(file).ok()??).ok()
    }

    /// Es la versión que se puso, no perdió nada y hace lo que ya hacía la de antes. Si no, dice qué falta.
    pub(crate) fn proves(&self, change: &Change) -> Result<(), Both> {
        let Change { to, id, peers, agent, .. } = change;
        if self.version != *to {
            return Err(both(
                format!("contestó la {} y no la {to}", self.version),
                format!("{} answered instead of {to}", self.version),
            ));
        }
        // Sin nada anotado de la de antes no hay con qué comparar.
        if !id.is_empty() && self.id != *id {
            return Err(both("perdió la identidad de este PC", "it lost this PC's identity"));
        }
        if self.peers < *peers {
            return Err(both(
                format!("perdió dispositivos: tiene {} de {peers}", self.peers),
                format!("it lost devices: it has {} of {peers}", self.peers),
            ));
        }
        if !self.port {
            return Err(both("no abrió su puerto", "it didn't open its port"));
        }
        if *agent && !self.agent {
            return Err(both("su agente no está listo", "its agent isn't ready"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_vale_si_no_perdio_nada() {
        let change =
            Change { to: "0.5.0".into(), id: "este-pc".into(), peers: 2, agent: true, ..Change::default() };
        let good = Life { version: "0.5.0".into(), id: "este-pc".into(), peers: 2, port: true, agent: true };
        assert_eq!(good.proves(&change), Ok(()));
        assert_eq!(Life { peers: 3, ..good.clone() }.proves(&change), Ok(()), "se unió otro mientras tanto");
        let bad: [fn(&mut Life); 5] = [
            |life| life.version = "0.4.0".into(),
            |life| life.id = "otro-pc".into(),
            |life| life.peers = 1,
            |life| life.port = false,
            |life| life.agent = false,
        ];
        for (n, spoil) in bad.into_iter().enumerate() {
            let mut life = good.clone();
            spoil(&mut life);
            assert!(life.proves(&change).is_err(), "{n}");
        }
        // Antes tampoco había agente, por ejemplo con el PC recién encendido.
        let idle = Change { agent: false, ..change };
        assert_eq!(Life { agent: false, ..good.clone() }.proves(&idle), Ok(()));
        // Si se perdió lo anotado, basta con que funcione.
        let unknown = Change { to: "0.5.0".into(), ..Change::default() };
        assert_eq!(good.proves(&unknown), Ok(()));
    }

    #[test]
    fn se_cuenta_y_se_oye() {
        let dir = std::env::temp_dir().join(format!("mirror-vivo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("vivo.json");
        assert_eq!(Life::heard(&file), None);
        let life = Life { version: "0.5.0".into(), peers: 1, ..Life::default() };
        life.tell(&file).unwrap();
        assert_eq!(Life::heard(&file), Some(life));
        std::fs::write(&file, b"{").unwrap();
        assert_eq!(Life::heard(&file), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
