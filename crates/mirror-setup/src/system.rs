//! Windows visto por el instalador: lo que lee y lo que cambia, y nada más.

use crate::names::{Paths, FIREWALL_GROUP};
use crate::state::{Change, State};
use mirror_proto::Language;
use std::any::Any;
use std::io;
use std::path::Path;
use std::time::Duration;

/// El de verdad es [`crate::Windows`]; el de las pruebas, en memoria, [`crate::fake::Fake`].
///
/// Quitar algo que no está no es un error. Poner algo que ya está lo deja como se pide.
pub trait System {
    fn paths(&self) -> &Paths;
    /// Este proceso puede cambiar Windows: es de un administrador que dio permiso, o de SYSTEM.
    fn elevated(&self) -> bool;
    /// Impide dos cambios a la vez mientras viva lo devuelto. `None` si, tras esperar un poco, sigue otro.
    fn lock(&self) -> io::Result<Option<Box<dyn Any>>>;
    /// Bytes libres donde va la carpeta de programa.
    fn free_space(&self) -> io::Result<u64>;

    fn exists(&self, path: &Path) -> bool;
    fn is_empty(&self, dir: &Path) -> bool;
    /// Tamaño de un archivo, o de todo lo que hay en una carpeta. `None` si no existe.
    fn size(&self, path: &Path) -> Option<u64>;
    /// Carpeta donde, desde que nace, solo escriben SYSTEM y los administradores.
    fn create_program_dir(&self, dir: &Path) -> io::Result<()>;
    /// Vuelve cuando el contenido está en el disco, no en la memoria de Windows.
    fn write_file(&self, path: &Path, source: &mut dyn io::Read) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Un archivo, o una carpeta con lo que tenga. Borra todo lo que pueda aunque algo se resista.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Encarga a Windows que borre una carpeta la próxima vez que arranque, antes de que nadie la use.
    fn remove_at_boot(&self, dir: &Path) -> io::Result<()>;
    /// Deja la carpeta de datos lista y cerrada, sin fiarse de una que hubiera creado otra cuenta.
    fn prepare_data_dir(&self) -> io::Result<()>;
    /// Deja en [`Paths::helper`] una copia de `host`. Si quien trabaja es ya esa copia, no hace nada.
    fn put_helper(&self, host: &Path) -> io::Result<()>;

    /// Lo que se recuerda de los cambios de versión. Si falta o no se entiende, nada.
    fn recall(&self) -> State;
    /// Solo con el servicio detenido: si no, lo lleva él.
    fn remember(&self, state: &State) -> io::Result<()>;

    /// Cierra los procesos cuyo ejecutable está en la carpeta, salvo este instalador. Devuelve las sesiones
    /// de Windows donde estaba abierta la app.
    fn close_processes(&self, dir: &Path) -> io::Result<Vec<u32>>;

    fn service(&self) -> io::Result<Option<Service>>;
    /// Crea o corrige el servicio: SYSTEM e inicio automático. Vuelve cuando está en el disco.
    fn put_service(&self, command: &str) -> io::Result<()>;
    /// Qué hace Windows, desde ya, si el servicio se cae.
    fn on_failure(&self, what: OnFailure) -> io::Result<()>;
    /// Vuelve cuando lleva un momento en marcha; si se cae al arrancar, falla. Si es que Windows se está apagando,
    /// el error es `ERROR_SHUTDOWN_IN_PROGRESS`, y lo mismo en [`System::await_life`].
    fn start_service(&self) -> io::Result<()>;
    /// Vuelve cuando el servicio recién puesto dice que está bien. Falla si en ese tiempo, sin contar el que el PC
    /// pase dormido, no lo dice, si le falta algo de lo que tenía el de antes o si se cae.
    fn await_life(&self, change: &Change, limit: Duration) -> io::Result<()>;
    /// Vuelve cuando su proceso terminó. Desde entonces Windows no lo arranca si se cae: hay que decírselo
    /// otra vez con [`System::on_failure`].
    fn stop_service(&self) -> io::Result<()>;
    fn delete_service(&self) -> io::Result<()>;
    /// Que el punto de encuentro olvide a este PC. Lo hace `host` con los datos, y si no puede o tarda, da
    /// igual: lo que nadie borra caduca solo.
    fn forget_cloud(&self, host: &Path);

    fn read_value(&self, value: Value) -> io::Result<Option<Data>>;
    fn write_value(&self, value: Value, data: Option<&Data>) -> io::Result<()>;
    fn remove_key(&self, key: &str) -> io::Result<()>;

    /// `None` si el firewall de Windows está desactivado: entonces no hay nada que abrir.
    fn firewall_rules(&self) -> io::Result<Option<Vec<Rule>>>;
    fn add_firewall_rule(&self, rule: &Rule) -> io::Result<()>;
    fn remove_firewall_rules(&self, which: &dyn Fn(&Rule) -> bool) -> io::Result<()>;

    /// Deja en `at` un acceso directo a la app: [`Paths::shortcut`] o [`Paths::desktop`]. Si en el registro está quién
    /// atiende los avisos ([`crate::names::ACTIVATOR`]), lo dice también él; si no, los clics irían a nadie.
    fn put_shortcut(&self, at: &Path) -> io::Result<()>;
    fn remove_shortcut(&self, at: &Path) -> io::Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub command: String,
    pub running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFailure {
    Nothing,
    /// Lo vuelve a arrancar siempre.
    Restart,
    /// Lo vuelve a arrancar dos veces. A la tercera caída seguida, y en las siguientes, llama a la versión
    /// anterior para que decida ella.
    GoBack,
}

/// Un valor del registro, dentro de `HKEY_LOCAL_MACHINE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Value {
    pub key: &'static str,
    pub name: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Text(String),
    Number(u32),
    Binary(Vec<u8>),
}

/// Regla del firewall. Las que se añaden valen para todas las redes y direcciones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub group: String,
    /// Ruta completa, sin variables de entorno.
    pub program: String,
    pub inbound: bool,
    pub allow: bool,
    pub enabled: bool,
    /// Número de protocolo IP; 17 es UDP.
    pub protocol: i32,
    /// `*` son todos.
    pub ports: String,
}

impl Rule {
    /// Si hace lo mismo que `other`. No compara el texto que Windows podría guardar a su manera.
    pub(crate) fn does_the_same(&self, other: &Self) -> bool {
        self.group == other.group
            && self.program.eq_ignore_ascii_case(&other.program)
            && (self.inbound, self.allow, self.enabled) == (other.inbound, other.allow, other.enabled)
            && (self.protocol, &self.ports) == (other.protocol, &other.ports)
    }

    /// Es del programa y no de un puerto: si el de siempre está ocupado, Slipcast usa otro.
    pub(crate) fn ours(paths: &Paths) -> Self {
        let name = Language::of_machine()
            .pick("Slipcast: conexión de tus dispositivos", "Slipcast: connection for your devices");
        Self {
            name: name.into(),
            group: FIREWALL_GROUP.into(),
            program: paths.host().display().to_string(),
            inbound: true,
            allow: true,
            enabled: true,
            protocol: 17,
            ports: "*".into(),
        }
    }
}
