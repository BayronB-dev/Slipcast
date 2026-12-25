fn main() {
    // Con la lista puesta, cada ventana solo puede llamar a lo que permita su archivo en capabilities/.
    let commands = tauri_build::AppManifest::new().commands(&["connect", "request", "viewer_channel"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("no se pudo preparar la app");
}
