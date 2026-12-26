//! Todo lo que Slipcast deja en Windows, con su nombre, en un solo sitio.
//!
//! La versión que vuelve atrás no es la que hizo el cambio, y la que quita Slipcast no es la que lo instaló: estos
//! nombres los comparten todas y no pueden cambiar nunca.

use crate::system::Value;
use std::path::{Path, PathBuf};
use windows::core::GUID;

/// Servicio de Windows.
pub const SERVICE: &str = "Slipcast";
/// Carpeta dentro de Archivos de programa y de ProgramData.
pub const FOLDER: &str = "Slipcast";
/// En el menú Inicio y en el escritorio de todos los usuarios.
pub(crate) const SHORTCUT: &str = "Slipcast.lnk";
/// Todas las reglas del firewall van en este grupo, para poder borrarlo entero.
pub const FIREWALL_GROUP: &str = "Slipcast";
/// Identificador de la app de escritorio: da nombre a sus carpetas de usuario y a sus avisos. El mismo que en
/// `desktop/src-tauri/tauri.conf.json`.
pub const APP_ID: &str = "com.getslipcast.app";

/// Con este número conoce Windows a quien atiende los clics en los avisos de la app: así funcionan también desde el centro
/// de notificaciones y con ella cerrada. El mismo que en `desktop/src-tauri/src/toast.rs`.
pub(crate) const ACTIVATOR_ID: GUID = GUID::from_u128(0x110f7eca_1db2_4c73_823e_66574429a37f);
pub(crate) const ACTIVATOR_KEY: &str = r"SOFTWARE\Classes\CLSID\{110F7ECA-1DB2-4C73-823E-66574429A37F}";
/// Lo que ejecuta Windows al pulsar uno si la app no está abierta.
pub(crate) const ACTIVATOR: Value =
    Value { key: r"SOFTWARE\Classes\CLSID\{110F7ECA-1DB2-4C73-823E-66574429A37F}\LocalServer32", name: "" };

/// La app arranca con Windows en la cuenta de cada usuario.
pub(crate) const RUN: Value =
    Value { key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run", name: "Slipcast" };
/// Donde el Administrador de tareas anota si el usuario quitó Slipcast del inicio.
pub(crate) const RUN_APPROVED: Value = Value {
    key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
    name: "Slipcast",
};
/// La entrada de Aplicaciones instaladas.
pub(crate) const ENTRY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Slipcast";
/// Propios de Slipcast, dentro de su entrada: qué compilación hay, si se cambió quién puede enviar Ctrl+Alt+Supr y si
/// ya se puso el acceso directo del escritorio.
pub(crate) const BUILD: Value = entry("Build");
pub(crate) const SAS_CHANGED: Value = entry("SasChanged");
pub(crate) const ON_DESKTOP: Value = entry("OnDesktop");

pub(crate) const fn entry(name: &'static str) -> Value {
    Value { key: ENTRY, name }
}

pub const HOST_EXE: &str = "slipcast-host.exe";
pub const APP_EXE: &str = "Slipcast.exe";
pub const UNINSTALL_EXE: &str = "Desinstalar.exe";

/// Con este argumento arranca Windows el servicio.
pub const SERVICE_ARG: &str = "servicio";
/// Con este otro lo arranca si se fue la luz a mitad de un cambio de versión.
pub const RESCUE_ARG: &str = "rescate";
/// Lo que ejecuta Windows, con la versión anterior, si la que está a prueba se cae una y otra vez.
pub const GO_BACK_ARG: &str = "volver";
/// Con este argumento la app arranca solo con la bandeja, sin ventana.
pub const TRAY_ARG: &str = "--bandeja";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// `C:\Program Files\Slipcast`
    pub program: PathBuf,
    /// `C:\ProgramData\Slipcast`
    pub data: PathBuf,
    /// Acceso directo del menú Inicio de todos los usuarios.
    pub shortcut: PathBuf,
    /// Acceso directo del escritorio de todos los usuarios.
    pub desktop: PathBuf,
}

impl Paths {
    pub fn host(&self) -> PathBuf {
        self.program.join(HOST_EXE)
    }

    pub fn app(&self) -> PathBuf {
        self.program.join(APP_EXE)
    }

    pub fn uninstaller(&self) -> PathBuf {
        self.program.join(UNINSTALL_EXE)
    }

    /// Mientras existe, alguien está instalando o quitando Slipcast. En Archivos de programa nadie sin permisos
    /// puede ocuparlo, y Windows lo borra si quien lo tiene se cae.
    pub(crate) fn lock(&self) -> PathBuf {
        self.program.with_extension("instalando")
    }

    /// La versión nueva mientras se copia.
    pub(crate) fn staging(&self) -> PathBuf {
        self.program.with_extension("nueva")
    }

    /// La versión anterior mientras la nueva está a prueba, y nada más.
    pub fn previous(&self) -> PathBuf {
        self.program.with_extension("anterior")
    }

    /// El programa que sabe volver atrás. Sin él no hay a dónde volver, aunque quede su carpeta.
    pub fn previous_host(&self) -> PathBuf {
        self.previous().join(HOST_EXE)
    }

    /// Lo que se va a borrar. Primero se le pone este nombre, que es todo o nada: así una carpeta a medio
    /// borrar nunca se confunde con una versión entera.
    pub(crate) fn doomed(&self) -> PathBuf {
        self.program.with_extension("quitar")
    }

    /// Todo lo de las versiones nuevas. Está dentro de la carpeta de datos, que ya está cerrada a los demás.
    pub fn updates(&self) -> PathBuf {
        self.data.join("actualizacion")
    }

    /// Lo que se recuerda de un cambio de versión: [`crate::state`].
    pub fn state(&self) -> PathBuf {
        self.updates().join("estado.json")
    }

    /// El paquete mientras se descarga. Sobrevive a un corte, para seguir donde iba.
    pub fn download(&self) -> PathBuf {
        self.updates().join("descarga.paquete")
    }

    /// Lo que solo hace falta durante el cambio.
    pub fn change(&self) -> PathBuf {
        self.updates().join("cambio")
    }

    /// El paquete, ya entero y comprobado.
    pub fn package(&self) -> PathBuf {
        self.change().join("slipcast.paquete")
    }

    /// Copia del servicio fuera de la carpeta de programa: hace el cambio y, si se corta, lo termina.
    pub fn helper(&self) -> PathBuf {
        self.change().join(HOST_EXE)
    }

    /// Donde el servicio recién puesto dice que está bien: [`crate::life`].
    pub fn life(&self) -> PathBuf {
        self.change().join("vivo.json")
    }

    /// Los datos como los dejó la versión anterior, por si hay que volver a ella y no entiende los de ahora.
    pub fn kept_data(&self) -> PathBuf {
        self.data.join("slipcast.antes.dat")
    }

    /// Orden completa del servicio. Sin las comillas, Windows probaría antes con `C:\Program.exe`.
    pub fn service_command(&self) -> String {
        format!("\"{}\" {SERVICE_ARG}", self.host().display())
    }

    pub(crate) fn rescue_command(&self) -> String {
        format!("\"{}\" {RESCUE_ARG}", self.helper().display())
    }

    /// La ejecuta la versión anterior, que es la que se sabe que funciona en este PC.
    pub(crate) fn go_back_command(&self) -> String {
        format!("\"{}\" {GO_BACK_ARG}", self.previous_host().display())
    }
}

/// Si `path` está dentro de `dir`. Compara carpeta por carpeta: `Slipcast Studio` no está en `Slipcast`.
pub fn is_inside(dir: &Path, path: &Path) -> bool {
    let mut inner = path.components();
    dir.components()
        .all(|part| inner.next().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(part.as_os_str())))
        && inner.next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dentro_de_la_carpeta() {
        let dir = Path::new(r"C:\Program Files\Slipcast");
        assert!(is_inside(dir, Path::new(r"c:\program files\SLIPCAST\adb.exe")));
        assert!(is_inside(dir, Path::new(r"C:\Program Files\Slipcast\sub\x.dll")));
        assert!(!is_inside(dir, Path::new(r"C:\Program Files\Slipcast Studio\Slipcast.exe")));
        assert!(!is_inside(dir, Path::new(r"C:\Program Files\Slipcast.anterior\Slipcast.exe")));
        assert!(!is_inside(dir, Path::new(r"D:\Program Files\Slipcast\Slipcast.exe")));
        assert!(!is_inside(dir, dir));
        assert!(!is_inside(dir, Path::new("")));
    }

    /// Los usan dos versiones distintas: cambiar uno deja sin vuelta atrás, o con restos, a quien ya tenga Slipcast.
    #[test]
    fn los_nombres_que_comparten_dos_versiones_no_cambian() {
        let paths = Paths {
            program: r"C:\Program Files\Slipcast".into(),
            data: r"C:\ProgramData\Slipcast".into(),
            shortcut: PathBuf::new(),
            desktop: PathBuf::new(),
        };
        let names = [
            (paths.app(), r"C:\Program Files\Slipcast\Slipcast.exe"),
            (paths.uninstaller(), r"C:\Program Files\Slipcast\Desinstalar.exe"),
            (paths.lock(), r"C:\Program Files\Slipcast.instalando"),
            (paths.staging(), r"C:\Program Files\Slipcast.nueva"),
            (paths.previous(), r"C:\Program Files\Slipcast.anterior"),
            (paths.doomed(), r"C:\Program Files\Slipcast.quitar"),
            (paths.state(), r"C:\ProgramData\Slipcast\actualizacion\estado.json"),
            (paths.download(), r"C:\ProgramData\Slipcast\actualizacion\descarga.paquete"),
            (paths.package(), r"C:\ProgramData\Slipcast\actualizacion\cambio\slipcast.paquete"),
            (paths.life(), r"C:\ProgramData\Slipcast\actualizacion\cambio\vivo.json"),
            (paths.kept_data(), r"C:\ProgramData\Slipcast\slipcast.antes.dat"),
        ];
        for (path, expected) in names {
            assert_eq!(path, Path::new(expected));
        }
        assert_eq!(paths.service_command(), r#""C:\Program Files\Slipcast\slipcast-host.exe" servicio"#);
        let helper = r#""C:\ProgramData\Slipcast\actualizacion\cambio\slipcast-host.exe" rescate"#;
        assert_eq!(paths.rescue_command(), helper);
        assert_eq!(
            paths.go_back_command(),
            r#""C:\Program Files\Slipcast.anterior\slipcast-host.exe" volver"#
        );

        assert_eq!(
            [SERVICE, FOLDER, FIREWALL_GROUP, SHORTCUT],
            ["Slipcast", "Slipcast", "Slipcast", "Slipcast.lnk"]
        );
        let registry = [
            (RUN, r"Run\Slipcast"),
            (RUN_APPROVED, r"Explorer\StartupApproved\Run\Slipcast"),
            (BUILD, r"Uninstall\Slipcast\Build"),
            (SAS_CHANGED, r"Uninstall\Slipcast\SasChanged"),
            (ON_DESKTOP, r"Uninstall\Slipcast\OnDesktop"),
        ];
        for (Value { key, name }, expected) in registry {
            let expected = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\{expected}");
            assert_eq!(format!(r"{key}\{name}"), expected);
        }
        let activator = r"SOFTWARE\Classes\CLSID\{110F7ECA-1DB2-4C73-823E-66574429A37F}";
        assert_eq!(ACTIVATOR_KEY, activator);
        assert_eq!((ACTIVATOR.key, ACTIVATOR.name), (&*format!(r"{activator}\LocalServer32"), ""));
    }

    /// El acceso directo lleva el número, el registro dice a quién llama Windows con él, y la app se presenta con el
    /// suyo. Con uno distinto en cualquiera de los tres, los clics en los avisos se pierden.
    #[test]
    fn los_avisos_los_atiende_la_app_que_dice_el_acceso_directo() {
        let id = format!("{ACTIVATOR_ID:?}");
        assert_eq!(ACTIVATOR_KEY, format!(r"SOFTWARE\Classes\CLSID\{{{id}}}"));
        let app = include_str!("../../../desktop/src-tauri/src/toast.rs");
        let literal = format!("GUID::from_u128(0x{})", id.to_lowercase().replace('-', "_"));
        assert!(app.contains(&literal), "{literal}");
    }

    /// Windows solo enseña los avisos de la app si el acceso directo lleva su mismo identificador, y al desinstalar
    /// se borran las carpetas que tengan ese nombre.
    #[test]
    fn la_app_se_identifica_igual_que_en_su_acceso_directo() {
        let config = include_str!("../../../desktop/src-tauri/tauri.conf.json");
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        assert_eq!(config["identifier"], APP_ID);
    }
}
