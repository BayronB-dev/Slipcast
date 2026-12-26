//! El celular simulado. Vive en un archivo junto al adb de mentira, que lo lee, lo cambia
//! y lo vuelve a guardar en cada orden; las pruebas lo preparan y lo revisan.
#![allow(dead_code)] // Cada lado usa una parte.

pub use mirror_cable::PACKAGE;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const WORLD: &str = "mundo.json";
pub const CALLS: &str = "ordenes.jsonl";
pub const INPUT_SERVICE: &str = "control.InputService";
pub const KEYBOARD: &str = "control.RemoteIme";
pub const ALERT_LISTENER: &str = "service.AlertListener";
/// La clave pública del único PC que hay.
pub const PC_KEY: [u8; 32] = [2; 32];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct World {
    pub phones: Vec<Phone>,
    /// Respuestas forzadas. Mientras quede alguna que encaje, manda sobre el celular simulado.
    pub rules: Vec<Rule>,
    /// El servidor no hace caso cuando se le pide que cierre.
    pub deaf: bool,
    #[serde(default)]
    pub wireless: Option<Wireless>,
}

/// Un equipo con la depuración inalámbrica activada. Al conectar aparece entre los demás.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wireless {
    /// Lo que se ve en la pantalla del código; vacía si se cerró.
    pub pairing: String,
    pub code: String,
    /// Lo que se ve en la pantalla principal.
    pub address: String,
    /// Cómo se anuncia en la red.
    pub name: String,
    /// Ya aceptó a este PC.
    pub trusted: bool,
    pub phone: Phone,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Phone {
    pub serial: String,
    /// Como lo escribe `adb devices`.
    pub state: String,
    pub model: String,
    /// Sin ellos es de una marca que no se conoce.
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub brand: String,
    pub sdk: u32,
    pub app: Option<App>,
    /// Exenta del ahorro de batería.
    pub battery: bool,
    /// Lista de servicios de accesibilidad; `None` si nunca se escribió.
    pub accessibility: Option<String>,
    pub keyboards: Vec<String>,
    /// Llega al PC por la red.
    pub wifi: bool,
    /// Consultas que tarda en emparejarse. Mientras tanto la app contesta que tardó demasiado.
    pub slow_pairing: u32,
    /// Contesta enseguida que falta aceptar en el PC, como la app cuando el PC aún no la conocía.
    #[serde(default)]
    pub confirm: bool,
    #[serde(default)]
    pub television: bool,
    /// Corta la red a las apps mientras está apagado.
    #[serde(default)]
    pub offline_standby: bool,
    /// Puede detener la app si nadie la abre.
    #[serde(default)]
    pub unused_exempt: bool,
    /// Veces que Android vuelve a restringir los ajustes de la app poco después de que se le permitan, como hace
    /// la versión 15 con las recién instaladas.
    #[serde(default)]
    pub relapses: u32,
    /// Con la Protección avanzada de Android 17, que corta la accesibilidad de apps como esta.
    #[serde(default)]
    pub protected: bool,
    /// La app no dice todo lo que se le pregunta, como haría una de otra versión.
    #[serde(default)]
    pub terse: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct App {
    pub signer: String,
    pub version: u32,
    /// Nunca abierta: Android la da por detenida.
    pub stopped: bool,
    pub visible: bool,
    pub secure_settings: bool,
    pub capture: bool,
    pub notifications: bool,
    #[serde(default)]
    pub sound: bool,
    pub paired: Vec<String>,
    /// Equipo que se añadirá en cuanto termine un emparejamiento lento.
    pub pairing: Option<String>,
    /// La última invitación que recibió, tal como le llegó.
    pub invite: Option<String>,
    /// Consultas que faltan para que Android ponga en marcha la accesibilidad.
    pub binding: u32,
    /// Veces que Android la cerró por iniciar su servicio sin permiso para ello.
    pub crashes: u32,
    /// Está como ayudante; `None` si es una versión que no lo dice.
    #[serde(default)]
    pub helper: Option<bool>,
    /// Android ya la compiló. Instalar otra vez lo deshace.
    #[serde(default)]
    pub compiled: bool,
    /// Puede instalar su propia versión nueva.
    #[serde(default)]
    pub installs: bool,
    /// Desde Android 13, si no se le permite, Android apaga su accesibilidad en cuanto la pone en marcha.
    #[serde(default)]
    pub restricted: bool,
    /// Los permisos propios de Xiaomi que tiene, por su número.
    #[serde(default)]
    pub miui: Vec<u32>,
    /// La persona encendió «Notificaciones en el PC», y Android le deja leerlas.
    #[serde(default)]
    pub wants_alerts: bool,
    #[serde(default)]
    pub reads_alerts: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Rule {
    /// Fragmento de la orden a la que contesta.
    pub on: String,
    pub times: u32,
    pub out: String,
    pub err: String,
    pub code: i32,
    pub delay_ms: u64,
    /// El celular sí ejecuta la orden; lo que se pierde es su respuesta.
    pub done: bool,
}

/// Una línea por orden al empezar y otra al terminar.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Call {
    /// `console`: usa una consola que se ve.
    Started {
        pid: u32,
        args: Vec<String>,
        console: bool,
        env: Vec<(String, String)>,
    },
    Ended {
        pid: u32,
        code: i32,
    },
}

impl Phone {
    pub fn new(sdk: u32) -> Self {
        Self {
            serial: "ZY22FAKE01".into(),
            state: "device".into(),
            model: "moto g(60)".into(),
            manufacturer: "motorola".into(),
            brand: "motorola".into(),
            sdk,
            app: None,
            battery: false,
            accessibility: None,
            keyboards: vec![
                "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME".into()
            ],
            wifi: true,
            slow_pairing: 0,
            confirm: false,
            television: false,
            offline_standby: false,
            unused_exempt: false,
            relapses: 0,
            protected: false,
            terse: false,
        }
    }

    /// De otra marca, según lo que dice de sí mismo.
    pub fn of(self, manufacturer: &str, brand: &str) -> Self {
        Self { manufacturer: manufacturer.into(), brand: brand.into(), ..self }
    }

    pub fn is_xiaomi(&self) -> bool {
        self.manufacturer == "Xiaomi"
    }

    pub fn television(sdk: u32) -> Self {
        let keyboards = vec!["com.google.android.katniss/.TvIme".into()];
        Self { model: "onn. Full HD".into(), television: true, keyboards, ..Self::new(sdk) }
    }

    pub fn release(&self) -> &'static str {
        match self.sdk {
            29 => "10",
            30 => "11",
            31 | 32 => "12",
            33 => "13",
            34 => "14",
            35 => "15",
            36 => "16",
            _ => "17",
        }
    }
}

impl Rule {
    /// Contesta así una sola vez.
    pub fn once(on: &str) -> Self {
        Self { on: on.into(), times: 1, ..Self::default() }
    }

    pub fn always(on: &str) -> Self {
        Self { times: u32::MAX, ..Self::once(on) }
    }
}

/// Una clase de la app como la escribe Android, que abrevia lo que cuelga del identificador
/// (`ComponentName.flattenToShortString`).
pub fn component(class: &str) -> String {
    let class = format!("dev.mirror.app.{class}");
    let short = class.strip_prefix(PACKAGE).filter(|rest| rest.starts_with('.'));
    format!("{PACKAGE}/{}", short.unwrap_or(&class))
}

/// Si nombra esa clase. Donde Android lee un nombre, y no una clave, admite las dos formas.
pub fn names(entry: &str, class: &str) -> bool {
    entry == component(class) || entry == format!("{PACKAGE}/dev.mirror.app.{class}")
}

/// Lo que hace de APK en las pruebas: quién lo firmó y su versión.
pub fn apk(signer: &str, version: u32) -> String {
    format!("{signer} {version}")
}

pub fn load<T: DeserializeOwned>(path: &Path) -> T {
    let text = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&text).unwrap()
}

/// De una vez: quien lea a la vez ve lo viejo o lo nuevo, nunca la mitad.
pub fn save<T: Serialize>(path: &Path, value: &T) {
    let draft = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&draft, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    fs::rename(&draft, path).unwrap();
}
