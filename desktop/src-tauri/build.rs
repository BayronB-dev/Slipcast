fn main() {
    // Media Foundation se carga al usarla: a los Windows «N» les falta, y de otra manera Slipcast ni arrancaría.
    println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
    println!("cargo:rustc-link-arg=delayimp.lib");
    // Con la lista puesta, cada ventana solo puede llamar a lo que permita su archivo en capabilities/.
    let commands = tauri_build::AppManifest::new().commands(&["connect", "request", "viewer_channel"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("no se pudo preparar la app");
}
