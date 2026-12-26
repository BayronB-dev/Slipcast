//! La prueba para voluntarios, como la hace de verdad: cada cosa en otro proceso, que anota lo que pasa.
#![cfg(windows)]

mod video_util;

use mirror_host::agent::desktop::is_secure;
use mirror_host::agent::video::screens::Layout;
use mirror_host::agent::video::trial::{arguments, notes, summary};
use mirror_proto::Language;
use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Lo último que anotó quien probó esa pieza.
fn test(piece: &str) -> Value {
    let notes = std::env::temp_dir().join(format!("mirror-pieza-{}.txt", std::process::id()));
    let done = Command::new(env!("CARGO_BIN_EXE_slipcast-host"))
        .args(["prueba", "--pieza", piece, "--anotar", notes.to_str().unwrap()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&notes).unwrap();
    std::fs::remove_file(&notes).unwrap();
    assert!(done.success(), "{done:?}:\n{text}");
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    last["ended"].clone()
}

#[test]
fn un_codificador_se_prueba_en_su_propio_proceso() {
    let _turn = video_util::turn();
    let layout = Layout::read().unwrap();
    let card = layout.places.iter().position(|place| Some(*place) == layout.place(0)).unwrap();
    for via in ["vendor", "windows"] {
        let step = format!(r#"{{"via":"{via}","codec":"h264","rate":"own"}}"#);
        let facts = &test(&format!(r#"{{"encoder":[{card},{step}]}}"#))["encoded"];
        let number = |name: &str| facts[name].as_f64().unwrap_or_else(|| panic!("falta {name}: {facts}"));
        assert!(number("open_ms") > 0.0 && number("first_ms") > 0.0 && number("p50_ms") > 0.0, "{facts}");
        assert!(number("p95_ms") >= number("p50_ms") && number("extra_keys") == 0.0, "{facts}");
        assert!((1.0..=150.0).contains(&number("change_kb")) && number("still_bytes") < 1000.0, "{facts}");
        let mbps = |at: usize| facts["mbps"][at].as_f64().unwrap();
        assert!(mbps(0) < 22.0 && mbps(1) < 6.75, "respeta la tasa: {facts}");
        assert_eq!(facts["big"] != "untested", via == "vendor", "el de Windows no pasa de 1920: {facts}");
    }
}

#[test]
fn una_pantalla_se_prueba_en_su_propio_proceso() {
    let _turn = video_util::turn();
    if is_secure() {
        return eprintln!("omitida: el equipo está bloqueado");
    }
    assert!(test(r#"{"capture":0}"#)["captured"]["images"].as_u64().unwrap() > 0);
    let failed = test(r#"{"capture":77}"#)["failed"].clone();
    assert_eq!(failed[1]["es"], "esa pantalla ya no está", "{failed}");
    assert_eq!(failed[1]["en"], "that screen is no longer there", "{failed}");
}

/// Como la lanza el servicio, pero cortada a mitad: lo que llevaba hecho ya está escrito. Y no usa la carpeta
/// temporal, que en el servicio es de todos.
#[test]
fn si_se_corta_queda_lo_que_llevaba_hecho() {
    let _turn = video_util::turn();
    if is_secure() {
        return eprintln!("omitida: el equipo está bloqueado");
    }
    let folder = std::env::temp_dir().join(format!("mirror-corte-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let result = folder.join("prueba.json");
    let mut trial = Command::new(env!("CARGO_BIN_EXE_slipcast-host"))
        .args(arguments(&result))
        .envs(["TEMP", "TMP"].map(|name| (name, folder.join("no-existe"))))
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap();
    let written = || std::fs::read_to_string(&result).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(20);
    // Ya anotó cómo fue la primera cosa y que empieza la segunda.
    while written().matches("\"testing\"").count() < 2 {
        assert!(Instant::now() < deadline && trial.try_wait().unwrap().is_none(), "{}", written());
        std::thread::sleep(Duration::from_millis(50));
    }
    trial.kill().unwrap();
    trial.wait().unwrap();
    let lines = summary(&notes(&written()), Language::Es);
    let _ = std::fs::remove_dir_all(&folder);
    assert!(lines[0].1.contains("se cortó en «"), "{lines:?}");
    assert!(lines[1].0 == "Capturar la pantalla 1" && lines[1].1.starts_with("bien;"), "{lines:?}");
}
