//! `desarrollo.json`, en la carpeta de datos: ajustes para probar en este PC, con el servicio instalado, lo que
//! pasa en otros. Esa carpeta solo la puede tocar un administrador. Si el archivo existe, Diagnóstico lo dice.
//!
//! ```json
//! {"codificador":"nvenc|tarjeta|windows","grafica":"warp","descargas":"http://127.0.0.1:8797"}
//! ```

use mirror_proto::ipc::Via;
use serde::Deserialize;
use std::io;
use std::path::Path;

const FILE: &str = "desarrollo.json";

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    codificador: Option<Via>,
    grafica: Option<Graphics>,
    descargas: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Graphics {
    /// El Direct3D por software de Windows, como en un PC sin tarjeta gráfica útil.
    Warp,
}

/// Lo que cambia ese archivo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Development {
    /// Lo que dice Diagnóstico. Sin archivo, nada.
    pub told: Option<String>,
    /// Con qué se lanza además el agente.
    pub agent_args: Vec<String>,
    /// De dónde se bajan las versiones nuevas, en lugar de donde diga el programa.
    pub downloads: Option<String>,
}

pub fn read(folder: &Path) -> Development {
    let text = match std::fs::read_to_string(folder.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Development::default(),
        Err(error) => return refused(&error.to_string()),
    };
    // Los editores de Windows ponen a veces esa marca delante.
    match serde_json::from_str::<Settings>(text.trim_start_matches('\u{FEFF}')) {
        Ok(settings) => settings.apply(),
        Err(error) => refused(&error.to_string()),
    }
}

/// Un agente con un argumento que no entiende no arranca: mejor como si el archivo no estuviera.
fn refused(why: &str) -> Development {
    log::warn!("{FILE} no se entiende y no se usa: {why}");
    Development { told: Some(format!("{FILE} no se entiende y no se usa")), ..Development::default() }
}

impl Settings {
    fn apply(self) -> Development {
        let mut agent_args = Vec::new();
        if let Some(via) = self.codificador {
            agent_args.extend(["--codificador".into(), via.as_str().into()]);
        }
        if let Some(Graphics::Warp) = self.grafica {
            agent_args.extend(["--grafica".into(), "warp".into()]);
        }
        let mut told: Vec<String> = agent_args.chunks(2).map(|pair| pair.join(" ")).collect();
        told.extend(self.descargas.iter().map(|from| format!("descargas de {from}")));
        let told = if told.is_empty() { format!("{FILE} no cambia nada") } else { told.join(", ") };
        log::warn!("ajustes de desarrollo: {told}");
        Development { told: Some(told), agent_args, downloads: self.descargas }
    }
}

#[cfg(test)]
mod tests {
    use super::super::store::tests::Folder;
    use super::*;

    fn with(text: &str) -> Development {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::write(folder.0.join(FILE), text).unwrap();
        read(&folder.0)
    }

    #[test]
    fn sin_archivo_no_cambia_nada() {
        assert_eq!(read(&Folder::new().0), Development::default());
    }

    #[test]
    fn se_puede_forzar_por_donde_va_el_video_y_siempre_se_dice() {
        let forced =
            with(r#"{"codificador":"tarjeta","grafica":"warp","descargas":"http://127.0.0.1:8797"}"#);
        assert_eq!(forced.agent_args, ["--codificador", "vendor", "--grafica", "warp"]);
        assert_eq!(forced.downloads.as_deref(), Some("http://127.0.0.1:8797"));
        let told = forced.told.unwrap();
        assert!(told.contains("vendor") && told.contains("warp") && told.contains("descargas"), "{told}");
        // Un editor de Windows puede ponerle una marca delante.
        assert_eq!(with("\u{FEFF}{\"codificador\":\"windows\"}").agent_args, ["--codificador", "windows"]);
        assert!(with("{}").told.is_some(), "aunque no cambie nada: el archivo está ahí");
    }

    /// Con un argumento que no entiende, el agente no arranca: el PC se quedaría sin imagen por una errata.
    #[test]
    fn lo_que_no_se_entiende_no_se_usa() {
        for wrong in [
            "",
            "codificador: nvenc",
            r#"{"codificador":"amd"}"#,
            r#"{"codificador":"nvenc --romper nvenc:1"}"#,
            r#"{"grafica":"nvidia"}"#,
            r#"{"codificadro":"nvenc"}"#,
        ] {
            let found = with(wrong);
            assert!(found.agent_args.is_empty() && found.downloads.is_none(), "{wrong}");
            assert!(found.told.is_some_and(|told| told.contains("no se entiende")), "{wrong}");
        }
    }
}
