//! Lo que dice la app a quien la usa en inglés. Va en un programa aparte porque el idioma es de todo el proceso, y las
//! demás pruebas corren a la vez en español.
#![cfg(windows)]

use mirror_desktop::language::Choice;
use mirror_desktop::state::Model;
use mirror_proto::ipc::{DeviceView, Settings, UiState, WakeStatus};
use mirror_proto::{DeviceId, DeviceKind, Language};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Aquí también comparten el proceso: de una en una.
static TURN: Mutex<()> = Mutex::new(());

fn device(n: u8, name: &str, viewing_pc: bool) -> DeviceView {
    DeviceView {
        id: DeviceId([n; 16]),
        name: name.into(),
        kind: DeviceKind::Phone,
        online: true,
        last_seen_ms: 0,
        viewing_pc,
        viewed_from_pc: false,
        path: None,
        rtt_us: None,
        phone: None,
        outdated: None,
        version: None,
    }
}

fn state(devices: Vec<DeviceView>) -> UiState {
    UiState {
        id: DeviceId([0; 16]),
        name: "PC".into(),
        version: "0.5.0".into(),
        devices,
        settings: Settings::default(),
        cloud_online: true,
        port_open: None,
        wake: WakeStatus::default(),
        cloud_refused: None,
        port_problem: None,
        no_picture: None,
    }
}

#[test]
fn la_bandeja_habla_en_ingles() {
    let _turn = TURN.lock().unwrap();
    Language::En.speak();
    let mut model = Model::default();
    let start = Instant::now();
    assert_eq!(model.tray().status, "Connecting to the service");
    model.down(start);
    model.down(start + Duration::from_secs(5));
    assert_eq!(model.tray().status, "Slipcast isn't running on this PC");
    for (devices, status) in [
        (vec![], "No devices paired yet"),
        (vec![device(1, "moto g60", false)], "This PC is available"),
        (vec![device(1, "moto g60", true)], "moto g60 is using this PC"),
        (vec![device(1, "a", true), device(2, "b", true)], "2 devices are using this PC"),
    ] {
        model.update(state(devices), start);
        assert_eq!(model.tray().status, status);
    }
}

/// Lo que se elige vale para todo lo que diga la app desde ese momento, y también la próxima vez que se abra.
#[test]
fn lo_elegido_vale_para_todo_el_programa() {
    let _turn = TURN.lock().unwrap();
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("idioma-{}", std::process::id()));
    let windows = Language::of_user();
    let mut choice = Choice::load(&folder);
    assert_eq!((choice.chosen(), Language::current()), (None, windows), "sin elegir, el de Windows");
    for language in Language::ALL {
        choice.choose(Some(language)).unwrap();
        assert_eq!(Language::current(), language);
        language.pick(Language::En, Language::Es).speak();
        assert_eq!(Choice::load(&folder).chosen(), Some(language));
        assert_eq!(Language::current(), language, "al abrirla ya habla así");
    }
    choice.choose(None).unwrap();
    assert_eq!(Language::current(), windows);
    std::fs::remove_dir_all(folder).unwrap();
}
