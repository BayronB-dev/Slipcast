//! Lo que hay que decirle al enlazador, y la ficha con la que Windows enseña cada programa.

use std::{env, fs, path::Path};

#[path = "../mirror-setup/src/shown.rs"]
mod shown;

/// Donde están todos los nombres con los que se instala. Se lee como texto porque aquí aún no está compilado.
const NAMES: &str = "../mirror-setup/src/names.rs";
const SHOWN: &str = "../mirror-setup/src/shown.rs";
/// El de la app, para que se vea que son del mismo sitio.
const ICON: &str = "../../desktop/src-tauri/icons/icon.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={NAMES}");
    println!("cargo:rerun-if-changed={SHOWN}");
    println!("cargo:rerun-if-changed={ICON}");
    // Media Foundation se carga al usarla: a los Windows «N» les falta, y de otra manera Slipcast ni arrancaría.
    println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
    println!("cargo:rustc-link-arg=delayimp.lib");
    // La ventana del programa para voluntarios está en la versión 6 de los controles de Windows, que hay que
    // pedir en el manifiesto.
    let controls = "type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
                    processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'";
    println!("cargo:rustc-link-arg-bin=slipcast-prueba=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bin=slipcast-prueba=/MANIFESTDEPENDENCY:{controls}");
    // Y se abre desde Descargas: lo que necesita para arrancar solo se busca en System32, como en el instalador.
    println!("cargo:rustc-link-arg-bin=slipcast-prueba=/DEPENDENTLOADFLAG:0x800");

    let names = fs::read_to_string(NAMES).unwrap();
    let service = names.split_once("pub const SERVICE: &str = \"").and_then(|(_, rest)| rest.split_once('"'));
    let (name, _) = service.expect("names.rs ya no dice cómo se llama el servicio");
    describe("slipcast-host", name, &format!("Servicio de {name}"), &shown_strings());
    describe("slipcast-prueba", name, &format!("Prueba de {name}"), "");
}

/// Lo que Windows enseña de Slipcast, en los dos idiomas. Quien no usa ninguno de los dos lee el primero que haya, y
/// Windows los ordena por su número: el inglés va antes.
fn shown_strings() -> String {
    const SPANISH: u16 = 0x0A;
    const ENGLISH: u16 = 0x09;
    let table = |language: u16, text: fn(&shown::Shown) -> &str| {
        let line = |shown: &shown::Shown| {
            let text = text(shown);
            assert!(
                !text.contains(['"', '\\']),
                "en un recurso habría que escribirlo de otra manera: {text}"
            );
            format!("  {} \"{text}\"\n", shown.number)
        };
        let lines: String = shown::ALL.iter().map(line).collect();
        format!("LANGUAGE {language:#x}, 0\nSTRINGTABLE\n{{\n{lines}}}\n")
    };
    table(ENGLISH, |shown| shown.text.1) + &table(SPANISH, |shown| shown.text.0)
}

/// Nombre, descripción, versión e icono, como los que Tauri pone en la app. La descripción es lo que se lee en el
/// Administrador de tareas. Sin nada de esto, para un antivirus es un programa desconocido. `more`: otros recursos suyos.
fn describe(program: &str, name: &str, description: &str, more: &str) {
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.replace('.', ",");
    // Una barra al revés tendría que ir dos veces.
    let icon = format!("{}/{ICON}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let text = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO FILEVERSION {numbers} PRODUCTVERSION {numbers} FILEOS 0x40004 FILETYPE 1
{{
  BLOCK "StringFileInfo" {{ BLOCK "000004b0" {{
    VALUE "CompanyName", "{name}"
    VALUE "ProductName", "{name}"
    VALUE "FileDescription", "{description}"
    VALUE "FileVersion", "{version}"
    VALUE "ProductVersion", "{version}"
  }} }}
  BLOCK "VarFileInfo" {{ VALUE "Translation", 0, 0x04b0 }}
}}
{more}"#
    );
    let sheet = Path::new(&env::var("OUT_DIR").unwrap()).join(program).with_extension("rc");
    fs::write(&sheet, text).unwrap();
    embed_resource::compile_for(&sheet, [program], embed_resource::NONE).manifest_required().unwrap();
}
