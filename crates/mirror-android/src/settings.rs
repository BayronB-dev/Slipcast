//! Con qué ajustes se abre cada códec de Android. Son listas de claves de `MediaFormat`:
//! un códec ignora las que no conoce, pero puede negarse a arrancar por las que conoce y
//! no admite, así que siempre hay una lista de reserva más corta.

use crate::decoder::Plan;
use crate::format::StreamFormat;
use crate::host::CaptureSpec;
use mirror_proto::session::Codec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i32),
    Long(i64),
    Text(&'static str),
    Bytes(Vec<u8>),
}

pub type Settings = Vec<(&'static str, Value)>;

const REALTIME: Value = Value::Int(0);
/// El valor con el que Qualcomm entiende «lo más rápido que se pueda».
const FULL_SPEED: Value = Value::Int(i16::MAX as i32);
const ON: Value = Value::Int(1);
/// BT.709 de rango limitado, en los dos sentidos.
const COLORS: [(&str, Value); 3] =
    [("color-standard", Value::Int(1)), ("color-transfer", Value::Int(3)), ("color-range", Value::Int(2))];

pub fn mime(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "video/avc",
        Codec::Hevc => "video/hevc",
    }
}

/// `name` es el del decodificador, que dice de qué fabricante es.
pub fn decoder(plan: &Plan, format: &StreamFormat, name: &str) -> Settings {
    let (width, height) = (format.width as i32, format.height as i32);
    let mut settings = vec![
        ("mime", Value::Text(mime(format.codec))),
        ("width", Value::Int(width)),
        ("height", Value::Int(height)),
        // Una clave a toda calidad debe caber entera.
        ("max-input-size", Value::Int((width * height * 3 / 4).max(512 * 1024))),
    ];
    let headers = format.headers.iter().cloned().map(Value::Bytes);
    settings.extend(["csd-0", "csd-1"].into_iter().zip(headers));
    if plan.low_latency || plan.vendor || plan.full_speed {
        settings.push(("priority", REALTIME));
        // El PC envía siempre los mismos, pero no todos sus codificadores los declaran.
        settings.extend(COLORS);
    }
    if plan.low_latency {
        settings.push(("low-latency", ON));
    }
    if plan.full_speed {
        settings.push(("operating-rate", FULL_SPEED));
    }
    if plan.vendor {
        settings.extend(vendor_keys(name).iter().map(|key| (*key, ON)));
    }
    settings
}

/// Lo que hace que cada fabricante entregue la imagen sin retenerla. Algunos no declaran
/// `FEATURE_LowLatency` aunque la tengan.
fn vendor_keys(name: &str) -> &'static [&'static str] {
    let name = name.to_ascii_lowercase();
    let is =
        |maker: &str| name.starts_with(&format!("omx.{maker}")) || name.starts_with(&format!("c2.{maker}"));
    match () {
        _ if is("qcom") || is("qti") => &[
            "vendor.qti-ext-dec-low-latency.enable",
            // Entregar en el orden de llegada: el PC nunca reordena.
            "vendor.qti-ext-dec-picture-order.enable",
        ],
        _ if is("exynos") => &["vendor.rtc-ext-dec-low-latency.enable"],
        _ if is("hisi") => &["vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req"],
        _ if is("mtk") => &["vdec-lowlatency"],
        _ if is("amlogic") => &["vendor.low-latency.enable"],
        _ => &[],
    }
}

/// Formas de abrir el codificador, de la mejor a la que casi cualquiera acepta.
pub fn encoder(spec: &CaptureSpec) -> [Settings; 3] {
    let common = |key_interval| {
        vec![
            ("mime", Value::Text(mime(spec.codec))),
            ("width", Value::Int(spec.width as i32)),
            ("height", Value::Int(spec.height as i32)),
            // La imagen llega por una superficie, no por búferes.
            ("color-format", Value::Int(0x7F00_0789)),
            ("bitrate", Value::Int(spec.bitrate_bps as i32)),
            ("frame-rate", Value::Int(spec.fps as i32)),
            ("i-frame-interval", Value::Int(key_interval)),
            // Con la pantalla quieta repite la última imagen unas cuantas veces: la afina.
            ("repeat-previous-frame-after", Value::Long(100_000)),
        ]
    };
    const ONLY_ON_REQUEST: i32 = -1;
    let quick = [
        ("priority", REALTIME),
        // Cuadros que puede retener.
        ("latency", ON),
        // Tasa constante: sin picos que se conviertan en cola.
        ("bitrate-mode", Value::Int(2)),
        ("max-bframes", Value::Int(0)),
        ("prepend-sps-pps-to-idr-frames", ON),
    ];
    let (profile, level) = profile(spec);
    let mut second = common(ONLY_ON_REQUEST);
    second.extend(quick);
    let mut first = second.clone();
    first.extend([("profile", Value::Int(profile)), ("level", Value::Int(level))]);
    first.extend(COLORS);
    if spec.speed > spec.fps.into() {
        // En el moto g60 cada cuadro pasa de esperar 21 ms a 13. Con el valor más alto, el que
        // acelera a los decodificadores, tarda más que sin pedirle nada.
        first.push(("operating-rate", Value::Int(spec.speed.into())));
    }
    [first, second, common(10)]
}

/// Perfil y nivel, con los números de `MediaCodecInfo.CodecProfileLevel`: el menor nivel
/// que admite ese tamaño a esa velocidad.
fn profile(spec: &CaptureSpec) -> (i32, i32) {
    let (width, height) = (spec.width as u32, spec.height as u32);
    if spec.codec == Codec::Hevc {
        let samples = width * height;
        let rate = samples as u64 * spec.fps as u64;
        // (muestras por cuadro, muestras por segundo, nivel) del perfil Main, tier Main.
        let levels = [
            (2_228_224, 66_846_720, 1 << 8),
            (2_228_224, 133_693_440, 1 << 10),
            (8_912_896, 267_386_880, 1 << 12),
            (8_912_896, 534_773_760, 1 << 14),
            (8_912_896, 1_069_547_520, 1 << 16),
        ];
        let level = levels.iter().find(|(size, speed, _)| samples <= *size && rate <= *speed);
        return (1, level.map_or(1 << 16, |(.., level)| *level));
    }
    let blocks = width.div_ceil(16) * height.div_ceil(16);
    let rate = blocks * spec.fps as u32;
    // (macrobloques por cuadro, por segundo, nivel) del perfil High.
    let levels = [
        (3_600, 108_000, 0x200),
        (8_192, 245_760, 0x800),
        (8_704, 522_240, 0x2000),
        (22_080, 589_824, 0x4000),
        (36_864, 983_040, 0x8000),
        (36_864, 2_073_600, 0x10000),
    ];
    let level = levels.iter().find(|(size, speed, _)| blocks <= *size && rate <= *speed);
    (8, level.map_or(0x10000, |(.., level)| *level))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::tests::keyframe;

    fn has(settings: &Settings, key: &str) -> Option<Value> {
        let mut found = settings.iter().filter(|(name, _)| *name == key).map(|(_, value)| value.clone());
        let value = found.next();
        assert_eq!(found.next(), None, "{key} repetida");
        value
    }

    fn plan(low_latency: bool, vendor: bool, full_speed: bool) -> Plan {
        Plan { decoder: None, low_latency, vendor, full_speed }
    }

    #[test]
    fn cada_plan_pone_solo_sus_claves() {
        let format = StreamFormat::of_keyframe(Codec::H264, &keyframe(0, 10)).unwrap();
        let qti = "vendor.qti-ext-dec-low-latency.enable";
        let full = decoder(&plan(true, true, true), &format, "c2.qti.avc.decoder");
        assert_eq!(has(&full, "low-latency"), Some(ON));
        assert_eq!(has(&full, "operating-rate"), Some(Value::Int(32767)));
        assert_eq!(has(&full, qti), Some(ON));
        assert_eq!(has(&full, "csd-1"), Some(Value::Bytes(format.headers[1].clone())));
        // El codificador de Windows no los declara, y Android supondría otros en tamaños raros.
        let colors = ["color-standard", "color-range", "color-transfer"];
        assert_eq!(colors.map(|key| has(&full, key)), [1, 2, 3].map(|value| Some(Value::Int(value))));
        let bare = decoder(&plan(false, false, false), &format, "c2.qti.avc.decoder");
        assert_eq!(
            bare.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            ["mime", "width", "height", "max-input-size", "csd-0", "csd-1"]
        );
        let other = decoder(&plan(false, true, false), &format, "OMX.Exynos.avc.dec");
        assert_eq!(has(&other, qti), None);
        assert_eq!(has(&other, "vendor.rtc-ext-dec-low-latency.enable"), Some(ON));
        assert!(vendor_keys("OMX.qcom.video.decoder.avc").contains(&qti));
        assert!(vendor_keys("c2.android.avc.decoder").is_empty());
    }

    #[test]
    fn el_nivel_alcanza_para_la_pantalla() {
        let spec = |codec, width, height, fps| CaptureSpec {
            codec,
            width,
            height,
            fps,
            speed: fps.into(),
            bitrate_bps: 1,
        };
        for (width, height, fps, level) in [
            (720, 1280, 30, 0x200),
            (720, 1640, 60, 0x2000),
            (1080, 1920, 30, 0x800),
            (1080, 1920, 60, 0x2000),
            (1080, 2460, 60, 0x8000),
            (1080, 2460, 120, 0x10000),
            (4000, 4000, 240, 0x10000),
        ] {
            assert_eq!(profile(&spec(Codec::H264, width, height, fps)), (8, level), "{width}x{height}@{fps}");
        }
        assert_eq!(profile(&spec(Codec::Hevc, 1080, 2460, 60)), (1, 1 << 12));
    }

    #[test]
    fn la_ultima_forma_de_codificar_no_pide_nada_raro() {
        let spec = CaptureSpec {
            codec: Codec::H264,
            width: 720,
            height: 1640,
            fps: 60,
            speed: 120,
            bitrate_bps: 4_000_000,
        };
        let [first, second, last] = encoder(&spec);
        assert!(first.len() > second.len() && second.len() > last.len());
        for settings in [&first, &second, &last] {
            assert_eq!(has(settings, "bitrate"), Some(Value::Int(4_000_000)));
            assert_eq!(has(settings, "color-format"), Some(Value::Int(0x7F000789)));
        }
        assert_eq!(has(&first, "i-frame-interval"), Some(Value::Int(-1)));
        assert_eq!(has(&first, "latency"), Some(ON));
        assert_eq!(has(&last, "latency"), None);
        assert_eq!(has(&last, "profile"), None);
        assert_eq!(has(&first, "operating-rate"), Some(Value::Int(120)));
        assert_eq!([&second, &last].map(|settings| has(settings, "operating-rate")), [None, None]);
        let calm = encoder(&CaptureSpec { speed: 60, ..spec });
        assert_eq!(has(&calm[0], "operating-rate"), None, "sin margen no se le pide nada");
    }
}
