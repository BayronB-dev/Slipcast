use std::path::Path;
use std::{env, fs};

fn main() {
    page();
    package();
    // Las bibliotecas que necesita el ejecutable se buscan solo en System32. Si no, quien deje una
    // DLL con el nombre adecuado en Descargas la vería cargada como administrador.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // La versión del ejecutable es la del proyecto, sin repetirla en tauri.conf.json.
    env::set_var("TAURI_CONFIG", format!(r#"{{"version":"{}"}}"#, env!("CARGO_PKG_VERSION")));
    // El manifiesto dice que la ventana se abre sin permisos especiales, que ya los pedirá el trabajo,
    // y que esto es para Windows 10 y 11: si no, Windows pregunta al cerrar si se instaló bien.
    let manifest =
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("mirror-instalador.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(manifest)).unwrap();
}

/// Si un archivo de los compartidos sale en esta ventana.
type Used = fn(&str) -> bool;

/// Junta en `dist` la página y lo que comparte con la app: estilo, tipografía, figuras e iconos.
fn page() {
    let sources: [(&str, &str, Used); 4] = [
        ("ui", "dist", |_| true),
        ("../src/estilo", "dist/estilo", |_| true),
        ("../public/personajes", "dist/personajes", |name| {
            (name.starts_with("pc-") || name.starts_with("pareja")) && !name.contains("-chica")
        }),
        ("../public/iconos", "dist/iconos", |name| {
            ["despertar.webp", "permisos.webp", "internet.webp", "reiniciar.webp"].contains(&name)
        }),
    ];
    for (from, to, used) in sources {
        println!("cargo:rerun-if-changed={from}");
        fs::create_dir_all(to).unwrap();
        // Lo que quede de otra versión también acabaría dentro del ejecutable.
        for old in fs::read_dir(to).unwrap().flatten().filter(|old| old.path().is_file()) {
            fs::remove_file(old.path()).unwrap();
        }
        for entry in fs::read_dir(from).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap();
            if path.is_file() && used(&name.to_string_lossy()) {
                println!("cargo:rerun-if-changed={}", path.display());
                fs::copy(&path, Path::new(to).join(name)).unwrap();
            }
        }
    }
}

/// El paquete que crea scripts/empaquetar.sh. Sin él, el ejecutable solo sirve para desinstalar.
fn package() {
    println!("cargo:rerun-if-env-changed=MIRROR_PAQUETE");
    let path = env::var("MIRROR_PAQUETE").unwrap_or_else(|_| {
        let empty = Path::new(&env::var("OUT_DIR").unwrap()).join("sin-paquete");
        fs::write(&empty, []).unwrap();
        empty.display().to_string()
    });
    println!("cargo:rerun-if-changed={path}");
    println!("cargo:rustc-env=MIRROR_PAQUETE={path}");
}
