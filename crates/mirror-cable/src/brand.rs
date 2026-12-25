//! De qué marca es el celular y lo que cambia en cada una: dónde está cada ajuste y qué más hay que activar.
//! Los textos están en un solo archivo, que también lee la app del celular.
//!
//! Una marca sin «depurar» no tiene guía, y se le dice lo de siempre. A las demás, lo que les falte se les
//! dice con las palabras de «otra», que valen para cualquiera.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const GUIDES: &str = include_str!("../../../android/app/src/main/res/raw/marcas.json");
/// La de los celulares que no se reconocen.
const OTHER: &str = "otra";

static ALL: LazyLock<BTreeMap<String, Guide>> =
    LazyLock::new(|| serde_json::from_str(GUIDES).expect("lo comprueban las pruebas"));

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
pub(crate) static FIRST: LazyLock<Vec<String>> = LazyLock::new(|| {
    let cable = "Conecta el celular a este PC con un cable USB y desbloquéalo. Si aquí no cambia nada, prueba con otro \
                 cable: algunos solo cargan.";
    std::iter::once(cable.into()).chain(ALL[OTHER].debugging.iter().cloned()).collect()
});

/// La marca, por su nombre en el archivo de textos. Por defecto, una que no se conoce.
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
        ALL.iter().find(|(_, guide)| test(guide)).map(|(name, _)| Self(name))
    }

    /// Cómo activar la depuración. Vacío, como las tres siguientes, si vale lo que se dice siempre.
    pub(crate) fn debugging(self) -> &'static [String] {
        self.steps(|guide| &guide.debugging)
    }

    /// Qué hacer si Windows no lo reconoce.
    pub(crate) fn driver(self) -> &'static [String] {
        self.steps(|guide| &guide.driver)
    }

    /// Qué hacer si el celular bloquea la instalación.
    pub(crate) fn install(self) -> &'static [String] {
        self.steps(|guide| &guide.install)
    }

    /// Qué hacer si no deja dar los permisos por cable.
    pub(crate) fn grant(self) -> &'static [String] {
        self.steps(|guide| &guide.grant)
    }

    /// Lo que conviene dejar como estaba, si hubo que seguir su guía.
    pub fn after(self) -> Option<&'static str> {
        ALL[self.0].after.as_deref()
    }

    pub(crate) fn is_xiaomi(self) -> bool {
        self.0 == "xiaomi"
    }

    fn steps(self, which: fn(&Guide) -> &Vec<String>) -> &'static [String] {
        let guide = &ALL[self.0];
        let own = which(guide);
        if own.is_empty() && !guide.debugging.is_empty() {
            which(&ALL[OTHER])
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
            for steps in [brand.debugging(), brand.driver(), brand.install(), brand.grant()] {
                assert!(steps.is_empty(), "{name}: {steps:?}");
            }
            assert_eq!(brand.after(), None);
        }
    }

    /// Lo que una marca no trae se dice con lo general, no con lo de un Motorola.
    #[test]
    fn a_las_demas_nunca_les_falta_una_guia() {
        let other = Brand::default();
        assert!(!other.debugging().is_empty() && !other.install().is_empty() && !other.grant().is_empty());
        for name in ALL.keys().filter(|name| !["motorola", "google"].contains(&name.as_str())) {
            let brand = Brand(name);
            for steps in [brand.debugging(), brand.install(), brand.grant()] {
                assert!(steps.len() >= 2, "{name}: {steps:?}");
            }
        }
        let vivo = Brand::named("vivo").unwrap();
        assert_eq!((vivo.install(), vivo.grant()), (other.install(), other.grant()));
        assert_ne!(vivo.debugging(), other.debugging());
        // Este dato es optativo.
        assert_eq!(vivo.driver(), other.driver());
        assert!(Brand::named("samsung").unwrap().driver()[0].contains("developer.samsung.com"));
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
        let raw: BTreeMap<String, Value> = serde_json::from_str(GUIDES).unwrap();
        for (name, value) in &raw {
            let mut all = Vec::new();
            texts(value, &mut all);
            for text in all {
                assert!(text.ends_with('.') && !text.contains(['!', '¡']), "{name}: {text}");
                assert!(text.chars().count() <= 220, "{name}: {text}");
                assert_eq!(text.matches('«').count(), text.matches('»').count(), "{name}: {text}");
            }
            let guide = &ALL[name];
            assert!(guide.debugging.len() <= 3 && guide.driver.len() <= 3, "{name}: sin botones caben tres");
            assert!(guide.install.len() <= 2 && guide.grant.len() <= 2, "{name}: con botones, dos");
        }
        // Es lo primero que se lee: sin eso el cable no puede instalar nada, y todo lo demás sobra.
        let xiaomi = Brand::named("poco").unwrap();
        assert!(xiaomi.is_xiaomi());
        assert!(xiaomi.debugging()[0]
            .starts_with("Para preparar este celular hacen falta una tarjeta SIM y una cuenta de Xiaomi."));
        assert!(xiaomi.debugging()[1].contains("«Instalar vía USB»"));
    }
}
