fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows pide permiso de administrador para abrir cualquier ejecutable con "setup" en el nombre,
    // como el de estas pruebas, salvo que su manifiesto diga que no lo necesita.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
}
