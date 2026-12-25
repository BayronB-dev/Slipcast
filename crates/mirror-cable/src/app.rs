//! Cómo se llama la app del celular.

/// Su identificador: el `applicationId` de `android/app/build.gradle.kts`. Cambiarlo es cambiar esta línea y
/// aquella.
pub const PACKAGE: &str = "com.getslipcast.app";

/// El paquete de sus clases, que no cambia con el identificador.
const CLASSES: &str = "dev.mirror.app";

/// Una de sus clases como la escribe Android en sus listas. Hay órdenes, como `ime`, que solo la reconocen así.
pub(crate) fn component(class: &str) -> String {
    short(PACKAGE, class)
}

/// Si esa entrada de una lista de Android es esa clase, abreviada o no.
pub(crate) fn is_component(entry: &str, class: &str) -> bool {
    same(PACKAGE, entry, class)
}

/// Lo mismo que `ComponentName.flattenToShortString`: solo se abrevia lo que cuelga del identificador.
fn short(package: &str, class: &str) -> String {
    let whole = format!("{CLASSES}.{class}");
    let inside = whole.strip_prefix(package).filter(|rest| rest.starts_with('.'));
    format!("{package}/{}", inside.unwrap_or(&whole))
}

fn same(package: &str, entry: &str, class: &str) -> bool {
    entry == short(package, class) || entry == format!("{package}/{CLASSES}.{class}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombra_las_clases_como_android() {
        assert_eq!(short("dev.mirror.app", "control.RemoteIme"), "dev.mirror.app/.control.RemoteIme");
        // Con otro identificador, las clases siguen donde estaban.
        for other in ["com.ejemplo.otra", "dev.mirror.apps", "dev.mirror.app.dos"] {
            assert_eq!(short(other, "MainActivity"), format!("{other}/dev.mirror.app.MainActivity"));
        }
        assert_eq!(short("dev.mirror", "MainActivity"), "dev.mirror/.app.MainActivity");
    }

    #[test]
    fn la_reconoce_abreviada_o_entera() {
        for entry in
            ["dev.mirror.app/.control.InputService", "dev.mirror.app/dev.mirror.app.control.InputService"]
        {
            assert!(same("dev.mirror.app", entry, "control.InputService"), "{entry}");
        }
        assert!(same("com.otra", "com.otra/dev.mirror.app.control.InputService", "control.InputService"));
        // Parecerse no es ser la misma, y la de la app con el identificador anterior es de otra app.
        for (package, entry) in [
            ("dev.mirror.app", "dev.mirror.app/.control.InputServiceOld"),
            ("dev.mirror.app", "dev.mirror.app"),
            ("com.otra", "dev.mirror.app/.control.InputService"),
            ("com.otra", "com.otra/.control.InputService"),
        ] {
            assert!(!same(package, entry, "control.InputService"), "{package}: {entry}");
        }
    }
}
