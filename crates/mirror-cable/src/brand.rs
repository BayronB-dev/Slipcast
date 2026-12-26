//! De qué marca es el celular y lo que cambia en cada una: dónde está cada ajuste y qué más hay que activar.
//! Los textos están en un archivo por idioma, que también lee la app del celular.
//!
//! Una marca sin «depurar» no tiene guía, y se le dice lo de siempre. A las demás, lo que les falte se les
//! dice con las palabras de «otra», que valen para cualquiera.

use mirror_proto::Language;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const IN_SPANISH: &str = include_str!("../../../android/app/src/main/res/raw-es/marcas.json");
const IN_ENGLISH: &str = include_str!("../../../android/app/src/main/res/raw/marcas.json");
/// La de los celulares que no se reconocen.
const OTHER: &str = "otra";

static SPANISH: LazyLock<Guides> = LazyLock::new(|| Guides::read(Language::Es));
static ENGLISH: LazyLock<Guides> = LazyLock::new(|| Guides::read(Language::En));

/// Todo lo que se dice en un idioma.
struct Guides {
    /// Por su nombre en el archivo, que es el mismo en los dos.
    brands: BTreeMap<String, Guide>,
    first: Vec<String>,
}

impl Guides {
    fn of(language: Language) -> &'static Self {
        language.pick(&SPANISH, &ENGLISH)
    }

    fn read(language: Language) -> Self {
        let text = language.pick(IN_SPANISH, IN_ENGLISH);
        let brands: BTreeMap<String, Guide> = serde_json::from_str(text).expect("lo comprueban las pruebas");
        let cable = language.pick(
            "Conecta el celular a este PC con un cable USB y desbloquéalo. Si aquí no cambia nada, prueba con otro \
             cable: algunos solo cargan.",
            "Connect the phone to this PC with a USB cable and unlock it. If nothing changes here, try another \
             cable: some only charge.",
        );
        let first = std::iter::once(cable.into()).chain(brands[OTHER].debugging.iter().cloned()).collect();
        Self { brands, first }
    }
}

/// Lo que se dice de una marca. Cada lista son pasos, en orden.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Guide {
    /// Se buscan dentro del nombre del fabricante, en minúsculas.
    #[serde(rename = "fabricantes")]
    makers: Vec<String>,
    /// Números de fabricante USB.
    usb: Vec<String>,
    #[serde(rename = "depurar")]
    debugging: Vec<String>,
    #[serde(rename = "controlador")]
    driver: Vec<String>,
    #[serde(rename = "instalar")]
    install: Vec<String>,
    #[serde(rename = "permitir")]
    grant: Vec<String>,
    #[serde(rename = "al_terminar")]
    after: Option<String>,
}

/// Lo que hay que hacer con cualquiera, dicho antes de que se conecte ninguno. El cable va primero: en cuanto está, estos
/// pasos dejan sitio a los de su marca.
pub(crate) fn first(language: Language) -> &'static [String] {
    &Guides::of(language).first
}

/// La marca, por su nombre en los archivos de textos. Por defecto, una que no se conoce.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Brand(&'static str);

impl Default for Brand {
    fn default() -> Self {
        Self(OTHER)
    }
}

impl Brand {
    /// Por lo que el celular dice de su fabricante, a Windows o a adb: «Xiaomi», «samsung»…
    pub fn named(text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        Self::find(|guide| guide.makers.iter().any(|maker| text.contains(maker.as_str())))
    }

    /// Por el identificador que Windows le da, como `USB\VID_04E8&PID_6860\…`. Hay fabricantes que usan el
    /// número de Google o el del chip: con esos no se sabe.
    pub(crate) fn numbered(device: &str) -> Option<Self> {
        let device = device.to_ascii_uppercase();
        let (_, id) = device.split_once("VID_")?;
        Self::find(|guide| guide.usb.iter().any(|known| id.starts_with(known.as_str())))
    }

    fn find(test: impl Fn(&Guide) -> bool) -> Option<Self> {
        // Los nombres y los números de cada marca son los mismos en los dos idiomas.
        SPANISH.brands.iter().find(|(_, guide)| test(guide)).map(|(name, _)| Self(name))
    }

    /// Cómo activar la depuración. Vacío, como las tres siguientes, si vale lo que se dice siempre.
    pub(crate) fn debugging(self, language: Language) -> &'static [String] {
        self.steps(language, |guide| &guide.debugging)
    }

    /// Qué hacer si Windows no lo reconoce.
    pub(crate) fn driver(self, language: Language) -> &'static [String] {
        self.steps(language, |guide| &guide.driver)
    }

    /// Qué hacer si el celular bloquea la instalación.
    pub(crate) fn install(self, language: Language) -> &'static [String] {
        self.steps(language, |guide| &guide.install)
    }

    /// Qué hacer si no deja dar los permisos por cable.
    pub(crate) fn grant(self, language: Language) -> &'static [String] {
        self.steps(language, |guide| &guide.grant)
    }

    /// Lo que conviene dejar como estaba, si hubo que seguir su guía.
    pub fn after(self) -> Option<&'static str> {
        Guides::of(Language::current()).brands[self.0].after.as_deref()
    }

    pub(crate) fn is_xiaomi(self) -> bool {
        self.0 == "xiaomi"
    }

    fn steps(self, language: Language, which: fn(&Guide) -> &Vec<String>) -> &'static [String] {
        let brands = &Guides::of(language).brands;
        let guide = &brands[self.0];
        let own = which(guide);
        if own.is_empty() && !guide.debugging.is_empty() {
            which(&brands[OTHER])
        } else {
            own
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn reconoce_cada_marca() {
        for (text, name) in [
            ("samsung", "samsung"),
            ("SAMSUNG_Android", "samsung"),
            ("Xiaomi", "xiaomi"),
            ("Redmi Note 13", "xiaomi"),
            ("POCO", "xiaomi"),
            ("OnePlus", "oppo"),
            ("realme", "oppo"),
            ("iQOO", "vivo"),
            ("HONOR", "honor"),
            ("HUAWEI", "huawei"),
            ("INFINIX MOBILITY LIMITED", "transsion"),
            ("TECNO MOBILE LIMITED", "transsion"),
            ("motorola", "motorola"),
            ("Google", "google"),
        ] {
            assert_eq!(Brand::named(text), Some(Brand(name)), "{text}");
        }
        for text in ["", "HMD Global", "ZTE", "Apple Inc.", "Microsoft", "Dispositivo WinUsb"] {
            assert_eq!(Brand::named(text), None, "{text}");
        }
        assert_eq!(Brand::numbered(r"USB\VID_04E8&PID_6860\R58M"), Some(Brand("samsung")));
        assert_eq!(Brand::numbered(r"usb\vid_2717&pid_ff40&mi_00\7&1"), Some(Brand("xiaomi")));
        for shared in
            [r"USB\VID_18D1&PID_4EE7\X", r"USB\VID_0E8D&PID_201C\X", r"USB\ROOT_HUB30\X", "", "VID_"]
        {
            assert_eq!(Brand::numbered(shared), None, "ese número lo usan varias marcas: {shared}");
        }
    }

    /// Un Motorola y un Pixel no tienen guía: se les dice lo de siempre.
    #[test]
    fn quien_ya_se_entendia_sigue_igual() {
        for name in ["motorola", "google"] {
            let brand = Brand::named(name).unwrap();
            for l in Language::ALL {
                for steps in [brand.debugging(l), brand.driver(l), brand.install(l), brand.grant(l)] {
                    assert!(steps.is_empty(), "{name}: {steps:?}");
                }
            }
            assert_eq!(brand.after(), None);
        }
    }

    /// Lo que una marca no trae se dice con lo general, no con lo de un Motorola.
    #[test]
    fn a_las_demas_nunca_les_falta_una_guia() {
        let other = Brand::default();
        for l in Language::ALL {
            assert!(
                !other.debugging(l).is_empty() && !other.install(l).is_empty() && !other.grant(l).is_empty()
            );
            for name in SPANISH.brands.keys().filter(|name| !["motorola", "google"].contains(&name.as_str()))
            {
                let brand = Brand(name);
                for steps in [brand.debugging(l), brand.install(l), brand.grant(l)] {
                    assert!(steps.len() >= 2, "{name}: {steps:?}");
                }
            }
            let vivo = Brand::named("vivo").unwrap();
            assert_eq!((vivo.install(l), vivo.grant(l)), (other.install(l), other.grant(l)));
            assert_ne!(vivo.debugging(l), other.debugging(l));
            // Este dato es optativo.
            assert_eq!(vivo.driver(l), other.driver(l));
            assert!(Brand::named("samsung").unwrap().driver(l)[0].contains("developer.samsung.com"));
        }
    }

    /// Lo que no es para leer no se traduce, y lo demás tiene que decirlo todo en los dos.
    #[test]
    fn los_dos_archivos_dicen_lo_mismo() {
        const DATA: [&str; 3] = ["abrir", "fabricantes", "usb"];
        fn same(at: &str, spanish: &Value, english: &Value) {
            match (spanish, english) {
                (Value::Object(one), Value::Object(other)) => {
                    let keys = |all: &serde_json::Map<String, Value>| all.keys().cloned().collect::<Vec<_>>();
                    assert_eq!(keys(one), keys(other), "{at}");
                    for (key, value) in one {
                        let at = format!("{at} > {key}");
                        if DATA.contains(&key.as_str()) {
                            assert_eq!(value, &other[key], "{at}: es un dato, no un texto");
                        } else {
                            same(&at, value, &other[key]);
                        }
                    }
                }
                (Value::Array(one), Value::Array(other)) => {
                    assert_eq!(one.len(), other.len(), "{at}: no son los mismos pasos");
                    one.iter().zip(other).for_each(|(one, other)| same(at, one, other));
                }
                (Value::String(one), Value::String(other)) => {
                    assert_ne!(one, other, "{at}: está sin traducir");
                }
                _ => panic!("{at}: no tienen la misma forma"),
            }
        }
        let [spanish, english] = [IN_SPANISH, IN_ENGLISH].map(|text| serde_json::from_str(text).unwrap());
        same("marcas", &spanish, &english);
    }

    /// Los lee la gente, y tienen que caber en la ventana más pequeña.
    #[test]
    fn los_textos_se_leen_bien() {
        fn texts<'a>(value: &'a Value, into: &mut Vec<&'a str>) {
            match value {
                Value::String(text) => into.push(text),
                Value::Array(all) => all.iter().for_each(|value| texts(value, into)),
                Value::Object(all) => {
                    let said = all
                        .iter()
                        .filter(|(key, _)| !["abrir", "fabricantes", "usb"].contains(&key.as_str()));
                    said.for_each(|(_, value)| texts(value, into));
                }
                _ => {}
            }
        }
        // Cada idioma, con sus comillas y sin las del otro.
        for (language, file, [open, close], wrong) in [
            (Language::Es, IN_SPANISH, ['«', '»'], ['“', '”', '"', '\'']),
            (Language::En, IN_ENGLISH, ['“', '”'], ['«', '»', '"', '’']),
        ] {
            let raw: BTreeMap<String, Value> = serde_json::from_str(file).unwrap();
            for (name, value) in &raw {
                let mut all = Vec::new();
                texts(value, &mut all);
                for text in all {
                    assert!(text.ends_with('.') && !text.contains(['!', '¡']), "{name}: {text}");
                    assert!(text.chars().count() <= 220, "{name}: {text}");
                    assert_eq!(text.matches(open).count(), text.matches(close).count(), "{name}: {text}");
                    assert!(!text.contains(wrong) && !text.contains("  "), "{name}: {text}");
                }
                let guide = &Guides::of(language).brands[name];
                assert!(
                    guide.debugging.len() <= 3 && guide.driver.len() <= 3,
                    "{name}: sin botones caben tres"
                );
                assert!(guide.install.len() <= 2 && guide.grant.len() <= 2, "{name}: con botones, dos");
            }
        }
        // Es lo primero que se lee: sin eso el cable no puede instalar nada, y todo lo demás sobra.
        let xiaomi = Brand::named("poco").unwrap();
        assert!(xiaomi.is_xiaomi());
        for (language, needs, setting) in [
            (
                Language::Es,
                "Para preparar este celular hacen falta una tarjeta SIM y una cuenta de Xiaomi.",
                "«Instalar vía USB»",
            ),
            (
                Language::En,
                "To set up this phone you need a SIM card and a Xiaomi account.",
                "“Install via USB”",
            ),
        ] {
            assert!(xiaomi.debugging(language)[0].starts_with(needs));
            assert!(xiaomi.debugging(language)[1].contains(setting));
        }
    }
}
