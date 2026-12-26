//! El celular con el que se trabaja: órdenes para su consola y conversación con la app.

use crate::adb::{Adb, Link, Output, SHORT};
use crate::app::component;
use crate::{Brand, CableError, Cancel, Phone, PAUSE};
use serde::Deserialize;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

/// Lo que puede tardar en volver el celular cuando su conexión USB se reinicia.
const BLIP: Duration = Duration::from_secs(10);
/// La app contesta en 7 s como mucho. El resto es por los avisos que Android pueda tener en cola
/// justo después de instalarla.
const APP_LIMIT: Duration = Duration::from_secs(30);

const DESCRIBE: &str =
    "getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; \
                        getprop ro.product.manufacturer; getprop ro.product.brand";

pub(crate) struct Handset<'a> {
    pub adb: &'a Adb,
    pub serial: &'a str,
    pub cancel: Cancel<'a>,
}

/// Lo que se le puede pedir a la app por el cable.
pub(crate) enum Ask<'a> {
    State,
    /// Que ponga en marcha todo lo que se le concedió.
    Repair,
    Pair(&'a str),
}

/// Lo que contesta la app.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct AppState {
    pub version: String,
    pub paired: Vec<String>,
    pub permissions: AppPermissions,
    pub ok: bool,
    /// Por qué no pudo, en una frase y en el idioma del celular.
    pub error: Option<String>,
    /// Lo mismo con un nombre que no cambia con el idioma. `None` si es una versión anterior a la 0.5.0.
    pub code: Option<String>,
    /// Se queda en casa para encender el PC. `None` si es una versión que no lo dice.
    pub helper: Option<bool>,
    /// Android 17 no deja que nadie lo maneje, porque la persona activó su Protección avanzada.
    pub advanced_protection: Option<bool>,
    /// La persona encendió en el celular «Notificaciones en el PC».
    pub wants_alerts: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct AppPermissions {
    pub capture: Option<bool>,
    pub secure_settings: Option<bool>,
    pub accessibility: Option<bool>,
    pub ime: Option<bool>,
    pub battery: Option<bool>,
    pub notifications: Option<bool>,
    /// Abrir una ventana sin estar a la vista. Solo Xiaomi lo prohíbe.
    pub windows: Option<bool>,
}

impl Handset<'_> {
    /// Ejecuta en la consola del celular una orden cuyas palabras llegan tal cual.
    pub fn shell(&self, words: &[&str]) -> Result<Output, CableError> {
        self.shell_within(words, SHORT, false)
    }

    /// `secret`: sus datos no deben quedar en el registro, ni si el celular los repite al quejarse.
    pub fn shell_within(&self, words: &[&str], limit: Duration, secret: bool) -> Result<Output, CableError> {
        let line = shell_line(words);
        let output = self.run(&["shell".as_ref(), line.as_ref()], limit, limit, || {})?;
        let name = words.iter().take(2).copied().collect::<Vec<_>>().join(" ");
        if secret {
            log::debug!("{name}: terminó con {}", output.code);
        } else if output.ok() {
            log::debug!("{name}: {}", brief(&output.out));
        } else {
            log::warn!("{name} falló ({}): {} {}", output.code, brief(&output.err), brief(&output.out));
        }
        Ok(output)
    }

    /// Ejecuta una orden de adb. Si se corta porque el celular desaparece un momento, espera a que
    /// vuelva y la repite: su conexión USB se reinicia sola, por ejemplo, al desbloquearlo.
    pub fn run(
        &self,
        args: &[&OsStr],
        limit: Duration,
        patience: Duration,
        mut slow: impl FnMut(),
    ) -> Result<Output, CableError> {
        let args = [&["-s".as_ref(), self.serial.as_ref()], args].concat();
        let output = self.adb.run_patiently(&args, limit, self.cancel, patience, &mut slow)?;
        if !output.cut() {
            return Ok(output);
        }
        self.wait_ready()?;
        self.adb.run_patiently(&args, limit, self.cancel, patience, slow)
    }

    /// Espera un poco a que esté listo; si no, dice qué le pasa.
    pub fn wait_ready(&self) -> Result<(), CableError> {
        let start = Instant::now();
        loop {
            let phone = self.adb.devices(self.cancel)?.into_iter().find(|phone| phone.serial == self.serial);
            if phone.as_ref().is_some_and(|phone| phone.link == Link::Ready) {
                return Ok(());
            }
            if start.elapsed() >= BLIP {
                let trouble = phone.and_then(|phone| phone.trouble());
                return Err(trouble.map_or(CableError::Disconnected, CableError::NotReady));
            }
            // Mientras lo tenga en su lista, adb vuelve a llamarlo solo. Un servidor recién arrancado no
            // sabe de él. Si no se puede, se verá en la próxima vuelta.
            if let (None, Ok(address)) = (&phone, self.serial.parse()) {
                let _ = self.adb.connect(address, self.cancel);
            }
            self.cancel.sleep(PAUSE)?;
        }
    }

    /// Modelo y versión. `None` si justo ahora no contesta.
    pub fn describe(&self) -> Result<Option<Phone>, CableError> {
        let args = ["-s".as_ref(), self.serial.as_ref(), "shell".as_ref(), DESCRIBE.as_ref()];
        let output = self.adb.run(&args, SHORT, self.cancel)?;
        Ok(output.ok().then(|| read_phone(self.serial, &output.out)))
    }

    /// Con el sistema de los televisores, sea un televisor o un aparato que se conecta a uno.
    pub fn is_television(&self) -> Result<bool, CableError> {
        let features = self.shell(&["pm", "list", "features"])?;
        Ok(features.out.lines().any(|line| line.trim() == "feature:android.software.leanback"))
    }

    /// Le pregunta algo a la app. `None` si no contesta.
    pub fn ask(&self, what: Ask) -> Result<Option<AppState>, CableError> {
        let (action, invite) = match what {
            Ask::State => ("dev.mirror.ESTADO", None),
            Ask::Repair => ("dev.mirror.REPARAR", None),
            Ask::Pair(invite) => ("dev.mirror.EMPAREJAR", Some(invite)),
        };
        let receiver = component("service.CableReceiver");
        // Sin la última opción, Android no entrega avisos a una app que nunca se ha abierto.
        let mut words = vec!["am", "broadcast", "-a", action, "-n", &receiver, "--include-stopped-packages"];
        if let Some(invite) = invite {
            words.extend(["--es", "invite", invite]);
        }
        match self.shell_within(&words, APP_LIMIT, invite.is_some()) {
            Ok(output) => Ok(read_answer(&output.out)),
            Err(CableError::Timeout) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Repite `check` hasta que dé algo o se acabe el tiempo.
    pub fn until<T>(
        &self,
        limit: Duration,
        mut check: impl FnMut() -> Result<Option<T>, CableError>,
    ) -> Result<Option<T>, CableError> {
        let start = Instant::now();
        loop {
            let found = check()?;
            if found.is_some() || start.elapsed() >= limit {
                return Ok(found);
            }
            self.cancel.sleep(PAUSE)?;
        }
    }
}

/// Une las palabras en una línea que la consola del celular vuelve a separar igual, sin
/// interpretar nada de lo que lleven dentro.
pub(crate) fn shell_line(words: &[&str]) -> String {
    let harmless = |b: u8| b.is_ascii_alphanumeric() || b"-_./+=:,".contains(&b);
    let quote = |word: &&str| {
        if !word.is_empty() && word.bytes().all(harmless) {
            word.to_string()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    };
    words.iter().map(quote).collect::<Vec<_>>().join(" ")
}

fn read_phone(serial: &str, text: &str) -> Phone {
    let mut lines = text.lines().map(|line| clean(line, 64));
    let mut next = || lines.next().unwrap_or_default();
    let (model, android, sdk) = (next(), next(), next().parse().unwrap_or(0));
    // Redmi, POCO e iQOO solo salen en el segundo.
    let brand = Brand::named(&next()).or_else(|| Brand::named(&next())).unwrap_or_default();
    Phone { serial: serial.into(), model, android, sdk, brand }
}

/// Texto del celular listo para mostrar: sin caracteres de control y con un largo razonable.
pub(crate) fn clean(text: &str, max_chars: usize) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(max_chars).collect()
}

/// Texto del celular para el registro, en una línea y acortado.
pub(crate) fn brief(text: &str) -> String {
    format!("{:?}", text.trim().chars().take(300).collect::<String>())
}

/// La respuesta viaja en los datos del resultado de `am broadcast`:
/// `Broadcast completed: result=-1, data="{…}"`.
fn read_answer(output: &str) -> Option<AppState> {
    let (_, result) = output.split_once("Broadcast completed:")?;
    let (_, data) = result.split_once("data=\"")?;
    // Android no escapa el texto, así que se lee un JSON completo y se ignora lo que siga.
    serde_json::Deserializer::from_str(data).into_iter().next()?.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_consola_no_interpreta_nada() {
        assert_eq!(
            shell_line(&["am", "start", "-n", "com.getslipcast.app/dev.mirror.app.MainActivity"]),
            "am start -n com.getslipcast.app/dev.mirror.app.MainActivity"
        );
        assert_eq!(shell_line(&["a", ""]), "a ''");
        assert_eq!(shell_line(&["it's"]), r"'it'\''s'");
        for word in
            ["$x", "`x`", "a b", "a;b", "a&b", "a|b", "~", "*", "#x", "\"", "\\", "a\nb", "ñ", "(", ">", "!"]
        {
            let line = shell_line(&[word]);
            assert!(line.starts_with('\'') && line.ends_with('\''), "{line}");
        }
    }

    #[test]
    fn lee_la_respuesta_de_la_app() {
        let head = "Broadcasting: Intent { act=dev.mirror.ESTADO flg=0x400020 cmp=com.getslipcast.app/dev.mirror.app.service.CableReceiver }\r\n";
        let json = r#"{"version":"0.1.0","paired":["abc"],"permissions":{"capture":true,"secure_settings":true,"accessibility":true,"ime":true,"battery":true,"notifications":false},"ok":true,"error":null}"#;
        let expected = AppState {
            version: "0.1.0".into(),
            paired: vec!["abc".into()],
            permissions: AppPermissions {
                capture: Some(true),
                secure_settings: Some(true),
                accessibility: Some(true),
                ime: Some(true),
                battery: Some(true),
                notifications: Some(false),
                windows: None,
            },
            ok: true,
            error: None,
            code: None,
            helper: None,
            advanced_protection: None,
            wants_alerts: None,
        };
        for tail in
            ["\"\r\n", "\", extras: Bundle[mParcelledData.dataSize=72]\r\n", "\"\nwarning: data=\"{}\""]
        {
            let text = format!("{head}Broadcast completed: result=-1, data=\"{json}{tail}");
            assert_eq!(read_answer(&text).as_ref(), Some(&expected), "{tail}");
        }
        let more = r#"Broadcast completed: result=-1, data="{"ok":true,"code":"slow","helper":true,"permissions":{"windows":false},"advanced_protection":true,"wants_alerts":true}""#;
        let more = read_answer(more).unwrap();
        assert_eq!(
            (more.helper, more.advanced_protection, more.wants_alerts),
            (Some(true), Some(true), Some(true))
        );
        assert_eq!(more.code.as_deref(), Some("slow"));
        assert_eq!(more.permissions.windows, Some(false));
        // Una versión que diga menos o más se entiende igual.
        let partial =
            r#"Broadcast completed: result=0, data="{"ok":false,"error":"no hay \"red\"","nuevo":1}""#;
        let state = read_answer(partial).unwrap();
        assert_eq!((state.ok, state.error.as_deref()), (false, Some("no hay \"red\"")));
        assert_eq!(state.permissions.capture, None);

        for silent in
            ["", "Broadcast completed: result=0\n", "Broadcast completed: result=0, data=\"hola\"", head]
        {
            assert_eq!(read_answer(silent), None, "{silent}");
        }
    }

    #[test]
    fn describe_el_celular() {
        let phone = read_phone("ZY22", "moto g(60)\r\n12\r\n31\r\nmotorola\r\nmotorola\r\n");
        assert_eq!((phone.model.as_str(), phone.android.as_str(), phone.sdk), ("moto g(60)", "12", 31));
        assert_eq!(Some(phone.brand), Brand::named("motorola"));
        // Lo que falte no descoloca lo demás.
        let phone = read_phone("ZY22", "\n14\n34\n\nPOCO\n");
        assert_eq!((phone.model.as_str(), phone.sdk, Some(phone.brand)), ("", 34, Brand::named("poco")));
        let unknown = read_phone("ZY22", "");
        assert_eq!((unknown.sdk, unknown.brand), (0, Brand::default()));
        assert_eq!(clean(" a\u{1b}[31mb\u{0} ", 5), "a[31m");
    }
}
