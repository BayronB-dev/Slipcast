//! Lo que se le dice a quien usa Slipcast en inglés mientras prepara un celular o un televisor. Va en un programa
//! aparte porque el idioma es de todo el proceso, y las demás pruebas corren a la vez en español.
#![cfg(windows)]

#[path = "mentira/mundo.rs"]
mod mundo;

use mirror_cable::{Cable, CableError, Door, Item, News, Order, Report, Role, Step};
use mirror_proto::pairing::PairInvite;
use mirror_proto::{DeviceId, Language};
use mundo::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

static NEVER: AtomicBool = AtomicBool::new(false);

/// Una carpeta con su adb de mentira, su celular y su APK.
struct Bench(PathBuf);

impl Bench {
    fn new(phone: Phone, rules: Vec<Rule>) -> Self {
        Language::En.speak();
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("idiomas-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_adb-de-mentira"), folder.join("adb.exe")).unwrap();
        fs::write(folder.join("Slipcast.apk"), apk("propia", 1)).unwrap();
        save(&folder.join(WORLD), &World { phones: vec![phone], rules, ..World::default() });
        Self(folder)
    }

    /// Devuelve también lo que se fue pidiendo a la persona.
    fn prepare(&self, role: Role, pc: impl Door) -> (Result<Report, CableError>, Vec<(Step, String)>) {
        let cable = Cable::open(&self.0.join("adb.exe"), &self.0.join("datos"), &NEVER).unwrap();
        let apk = self.0.join("Slipcast.apk");
        let order = Order { serial: "ZY22FAKE01", apk: &apk, replace: false, role, cancel: &NEVER };
        let mut hints = Vec::new();
        let result = cable.prepare(&order, pc, |progress| {
            hints.extend(progress.hint.map(|hint| (progress.step, hint.to_owned())));
        });
        (result, hints)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Este PC, que pregunta en Windows y a quien le dicen que sí.
struct Pc {
    news: Vec<News>,
}

impl Door for Pc {
    fn invite(&mut self) -> Result<String, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let mut secret = [4; 16];
        secret[..4].copy_from_slice(&NEXT.fetch_add(1, Relaxed).to_le_bytes());
        let DeviceId(id) = DeviceId::from_public_key(&PC_KEY);
        let ips = vec!["192.168.1.10".parse().unwrap()];
        let pc = std::array::from_fn(|i| id[i]);
        Ok(PairInvite { cable: true, secret, pc, ips, port: mirror_proto::PC_PORT }.to_text())
    }

    fn news(&mut self, limit: Duration) -> Option<News> {
        std::thread::sleep(limit);
        (!self.news.is_empty()).then(|| self.news.remove(0))
    }
}

fn yes() -> Pc {
    Pc { news: vec![News::Asking, News::Joined] }
}

/// Una frase en inglés: entera y sin nada del español, tampoco una palabra suelta.
fn is_english(text: &str) -> bool {
    let spanish = ["el", "la", "los", "en", "de", "que", "para", "con", "y", "un", "una", "este", "celular"];
    let mut words = text.split(|c: char| !c.is_alphabetic()).map(str::to_lowercase);
    text.ends_with('.')
        && !text.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '«', '»', '¿', '¡'])
        && !words.any(|word| spanish.contains(&word.as_str()))
}

fn problems(report: &Report) -> Vec<(Item, &str)> {
    report.checks.iter().filter_map(|check| Some((check.item, check.problem.as_deref()?))).collect()
}

#[test]
fn los_avisos_mientras_se_prepara() {
    let (report, hints) =
        Bench::new(Phone::new(34).of("Xiaomi", "Redmi"), vec![]).prepare(Role::Phone, yes());
    let report = report.unwrap();
    assert!(report.ready(), "{report:?}");
    let steps: Vec<Step> = hints.iter().map(|(step, _)| *step).collect();
    assert_eq!(steps, [Step::Grant, Step::Pair], "{hints:?}");
    for (_, hint) in &hints {
        assert!(is_english(hint), "{hint}");
    }
    assert!(hints[1].1.contains("Windows"));
}

/// Cada permiso que puede faltar, con el celular que se niega y con el que no hace caso.
#[test]
fn lo_que_falta_en_un_celular() {
    let refused =
        |on: &str| Rule { err: "java.lang.SecurityException: no\n".into(), code: 255, ..Rule::always(on) };
    let orders = ["whitelist +", "pm grant", "appops set", "ime enable", "settings put"];
    for (sdk, maker) in [(31, "motorola"), (34, "Xiaomi"), (34, "HMD Global")] {
        for rules in [orders.map(refused), orders.map(Rule::always)] {
            let phone = Phone { wifi: false, ..Phone::new(sdk).of(maker, maker) };
            let (report, _) = Bench::new(phone, rules.into()).prepare(Role::Phone, Pc { news: vec![] });
            let report = report.unwrap();
            let problems = problems(&report);
            assert!(problems.len() >= 5, "{maker}: {problems:?}");
            for (item, problem) in problems {
                assert!(is_english(problem), "{maker}, {item:?}: {problem}");
            }
            for step in report.blocked() {
                assert!(is_english(step), "{step}");
            }
        }
    }
    // Verlo y manejarlo sí, pero no oírlo.
    let (report, _) =
        Bench::new(Phone::new(34), vec![Rule::always("RECORD_AUDIO")]).prepare(Role::Phone, yes());
    assert!(is_english(report.unwrap().limit.unwrap()));
    let guarded = Phone { protected: true, ..Phone::new(37) };
    let (report, _) = Bench::new(guarded, vec![]).prepare(Role::Phone, yes());
    assert!(is_english(report.unwrap().limit.unwrap()));
}

#[test]
fn lo_que_falta_en_un_televisor() {
    let phone = Phone { offline_standby: true, wifi: false, ..Phone::television(34) };
    let rules = ["appops set --uid", "whitelist +"].map(Rule::always).into();
    let (report, _) = Bench::new(phone, rules).prepare(Role::Helper, Pc { news: vec![] });
    let report = report.unwrap();
    let problems = problems(&report);
    assert!(problems.len() >= 4, "{problems:?}");
    for (item, problem) in problems {
        assert!(is_english(problem) && !problem.contains("cable"), "{item:?}: {problem}");
    }
}

/// Lo que manda una app 0.4 va en español: en una ventana en inglés no se enseña.
#[test]
fn la_frase_de_una_app_anterior_no_se_cuela() {
    let phone = Phone { wifi: false, terse: true, ..Phone::new(31) };
    let (report, _) = Bench::new(phone, vec![]).prepare(Role::Phone, Pc { news: vec![] });
    let report = report.unwrap();
    let [(Item::Pairing, why)] = problems(&report)[..] else { panic!("{report:?}") };
    assert!(is_english(why) && why.contains("same network"), "{why}");
}

/// Los errores y las guías salen por otro lado, y también tienen que mirar el idioma del proceso.
#[test]
fn lo_que_se_lee_fuera_del_informe() {
    use mirror_cable::{Absent, Brand, Detection};
    Language::En.speak();
    let samsung = Brand::named("samsung").unwrap();
    let blocked = CableError::InstallBlocked(samsung);
    assert!(is_english(&blocked.to_string()) && is_english(&blocked.on_television()));
    assert!(is_english(samsung.after().unwrap()));
    let guides = [
        blocked.help().unwrap(),
        Absent::NoData.help(),
        Detection::None(Absent::DebuggingOff(samsung)).help().unwrap(),
    ];
    for help in guides {
        assert!(
            help.text.ends_with(':')
                && help.steps.len() >= 2
                && help.steps.iter().all(|step| is_english(step))
        );
    }
}
