use super::*;
use crate::language_tests::is_spanish;
use ed25519_dalek::{Signer, SigningKey};
use mirror_setup::notice::{hex, seal, Blob};
use mirror_setup::setup::Aftermath;
use UpdateOrder::{Cancel, Check, Install, Later, Told};

const OLD: &str = "0.4.0";
const NEW: &str = "0.5.0";
const NOW_MS: u64 = 1_800_000_000_000;
const DAY_MS: u64 = 24 * 3600 * 1000;
const BASE: &str = "https://descargas.ejemplo.app";

fn secret(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

/// Solo existen en las pruebas.
pub fn keys() -> Vec<Key> {
    [1, 2].map(|n| Key::new(n.into(), &hex(secret(n).verifying_key().as_bytes()))).into()
}

pub fn sign(notice: &Notice, key: u8) -> Vec<u8> {
    let unsigned = notice.unsigned();
    seal(&unsigned, key.into(), &secret(key).sign(&unsigned).to_bytes()).unwrap()
}

pub fn release(version: &str, package: &[u8]) -> Release {
    Release {
        version: version.into(),
        requires: Vec::new(),
        news: vec![format!("Lo que trae la {version}.")],
        news_en: vec![format!("What's new in {version}.")],
        package: Blob::split(package, |_, _| Ok(())).unwrap(),
    }
}

pub fn notice(series: u64, now_ms: u64, releases: Vec<Release>) -> Notice {
    Notice { series, issued_ms: now_ms - DAY_MS, expires_ms: now_ms + 180 * DAY_MS, base: None, releases }
}

/// El aviso de que existe la 0.5.0, con ese número de serie.
fn news_of(series: u64, versions: &[&str]) -> Vec<u8> {
    let releases = versions.iter().map(|version| release(version, version.as_bytes())).collect();
    sign(&notice(series, NOW_MS, releases), 1)
}

fn life() -> Life {
    Life { version: OLD.into(), id: "este-pc".into(), peers: 2, port: true, agent: true }
}

/// Un PC con la 0.4.0 y nadie usándolo. Los encargos los contesta cada prueba.
struct Bench {
    updates: Updates,
    now: Instant,
    ms: u64,
    scene: Scene,
    jobs: Vec<Job>,
}

impl Bench {
    /// Recién arrancado, con eso anotado.
    fn started(version: &str, state: State) -> Self {
        let terms = Terms {
            version: version.into(),
            build: 26_200,
            keys: keys(),
            base: Some(BASE.into()),
            forced: None,
        };
        let now = Instant::now();
        let scene = Scene { in_use: None, life: life(), may_ask: true };
        let updates = Updates::new(terms, state, now, NOW_MS);
        let mut bench = Self { updates, now, ms: NOW_MS, scene, jobs: Vec::new() };
        bench.review();
        bench
    }

    /// Ya recogió lo que quedara del cambio anterior, sin encontrar nada que arreglar.
    fn with(version: &str, state: State) -> Self {
        let mut bench = Self::started(version, state.clone());
        bench.pass(PAUSE);
        assert_eq!(bench.finishing(), Some(false), "lo primero es recoger");
        bench.finished(state);
        bench
    }

    fn new() -> Self {
        Self::with(OLD, State::default())
    }

    /// Ya sabe que existe la 0.5.0.
    fn offered() -> Self {
        let mut bench = Self::new();
        bench.order(Check);
        bench.answer(Ok(news_of(7, &[NEW])));
        assert_eq!(bench.step(), UpdateStep::Available);
        bench.jobs.clear();
        bench
    }

    /// La persona la pidió y ya está bajada y lista.
    fn ready_while(in_use: Option<Option<String>>) -> Self {
        let mut bench = Self::offered();
        bench.scene.in_use = in_use;
        bench.order(Install);
        assert!(bench.bringing().is_some());
        bench.news(News::Brought(Ok(errand())));
        bench
    }

    /// Una versión recién puesta y a prueba. No pregunta sola, para que nada tape lo que mira cada prueba.
    fn on_trial_with(change: Change) -> Self {
        let mut bench = Self::with(NEW, State { change: Some(change), ..State::default() });
        bench.scene.may_ask = false;
        bench
    }

    fn on_trial() -> Self {
        Self::on_trial_with(trial())
    }

    fn review(&mut self) {
        self.updates.review(self.scene.clone(), self.now, self.ms);
        self.jobs.extend(self.updates.take_jobs());
    }

    /// Avanza el tiempo atendiendo los plazos, como el hilo de verdad.
    fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        for _ in 0..100_000 {
            let due = self.updates.deadline().filter(|due| *due <= end);
            let next = due.unwrap_or(end).max(self.now);
            self.ms += (next - self.now).as_millis() as u64;
            self.now = next;
            if due.is_none() {
                return;
            }
            assert!(self.updates.needs_review(self.now), "venció un plazo");
            self.review();
            assert_ne!(self.updates.deadline(), due, "un plazo sin atender haría girar el hilo");
        }
        panic!("no para de despertar");
    }

    fn order(&mut self, order: UpdateOrder) {
        self.updates.order(order, self.now);
        assert!(self.updates.needs_review(self.now));
        self.review();
    }

    fn news(&mut self, news: News) {
        self.updates.news(news, self.now, self.ms);
        assert!(self.updates.needs_review(self.now));
        self.review();
    }

    fn answer(&mut self, answer: Result<Vec<u8>, UpdateProblem>) {
        assert!(self.asked(), "nadie preguntó nada");
        self.news(News::Asked(answer));
    }

    fn finished(&mut self, state: State) {
        self.news(News::Finished(Ok(Box::new(state))));
    }

    fn state(&self) -> UpdateState {
        self.updates.shown()
    }

    fn step(&self) -> UpdateStep {
        self.state().step
    }

    /// Saca de lo encargado lo que interesa y deja lo demás.
    fn pick<T>(&mut self, pick: impl Fn(&Job) -> Option<T>) -> Option<T> {
        let at = self.jobs.iter().position(|job| pick(job).is_some())?;
        pick(&self.jobs.remove(at))
    }

    fn asked(&mut self) -> bool {
        self.pick(|job| matches!(job, Job::Ask { .. }).then_some(())).is_some()
    }

    fn bringing(&mut self) -> Option<(String, Stop)> {
        self.pick(|job| match job {
            Job::Bring { release, stop, .. } => Some((release.version.clone(), stop.clone())),
            _ => None,
        })
    }

    fn changing(&mut self) -> Option<Change> {
        self.pick(|job| match job {
            Job::Change(state, used) => {
                assert_eq!(*used, errand());
                state.change.clone()
            }
            _ => None,
        })
    }

    fn going_back(&mut self) -> Option<Change> {
        self.pick(|job| match job {
            Job::GoBack(state) => state.change.clone(),
            _ => None,
        })
    }

    fn finishing(&mut self) -> Option<bool> {
        self.pick(|job| match job {
            Job::Finish { proven } => Some(*proven),
            _ => None,
        })
    }

    fn told_life(&mut self) -> Option<Life> {
        self.pick(|job| match job {
            Job::Tell(life) => Some(life.clone()),
            _ => None,
        })
    }

    /// Lo último que se mandó guardar, y olvida los demás.
    fn saved(&mut self) -> Option<State> {
        let mut last = None;
        while let Some(state) = self.pick(|job| match job {
            Job::Save(state) => Some((**state).clone()),
            _ => None,
        }) {
            last = Some(state);
        }
        last
    }
}

fn errand() -> Errand {
    Errand { exe: r"C:\datos\cambio\slipcast-host.exe".into(), arguments: vec!["actualizar".into()] }
}

fn trial() -> Change {
    Change {
        from: OLD.into(),
        to: NEW.into(),
        id: "este-pc".into(),
        peers: 2,
        agent: true,
        trial: true,
        ..Change::default()
    }
}

fn outcome(version: &str, how: How) -> Option<Outcome> {
    Some(Outcome { version: version.into(), how, detail: None, told: false, detail_en: None })
}

fn failed(error: SetupError) -> News {
    News::Finished(Err(Failure { error, aftermath: Aftermath::Kept }))
}

fn moto() -> Option<Option<String>> {
    Some(Some("moto g(60)".into()))
}

fn hours(n: u64) -> Duration {
    Duration::from_secs(n * 3600)
}

fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

/// Lo que se le promete a la persona, o decide el diseño.
#[test]
fn los_plazos_son_los_acordados() {
    assert_eq!((DAY, TRIAL_MINUTES), (hours(24), 24 * 60));
    assert_eq!((FALLS, FALLS_WITHIN), (5, minutes(10)));
}

// ---------------------------------------------------------------- Preguntar

#[test]
fn pregunta_una_vez_al_dia_y_no_descarga_nada() {
    let mut bench = Bench::new();
    assert_eq!(bench.state(), UpdateState::default(), "todavía no se sabe nada");
    bench.pass(FIRST_ASK - PAUSE - Duration::from_secs(1));
    assert!(!bench.asked(), "recién encendido puede no haber red");
    bench.pass(Duration::from_secs(1));
    bench.answer(Ok(news_of(7, &[NEW])));
    let state = bench.state();
    assert_eq!((&state.step, state.version.as_deref()), (&UpdateStep::Available, Some(NEW)));
    assert_eq!(state.news, ["Lo que trae la 0.5.0."]);
    assert_eq!(state.news_en, ["What's new in 0.5.0."]);
    assert_eq!((state.checked_at_ms, state.problem), (Some(bench.ms), None));
    assert!(!state.told && !state.later);
    assert_eq!(bench.saved().unwrap().asked_ms, Some(bench.ms), "también tras reiniciar");

    let mut asked = 0;
    for _ in 0..24 * 7 {
        bench.pass(hours(1));
        if bench.asked() {
            asked += 1;
            bench.news(News::Asked(Ok(news_of(7, &[NEW]))));
        }
    }
    assert!((6..=7).contains(&asked), "{asked} veces en una semana");
    assert!(bench.bringing().is_none(), "nadie la pidió");
}

/// Lo que sabe sobrevive al reinicio, y no vuelve a preguntar hasta que toque.
#[test]
fn al_arrancar_sigue_donde_estaba() {
    let mut bench = Bench::offered();
    let known = bench.updates.state.clone();
    bench = Bench::with(OLD, known.clone());
    assert_eq!((bench.step(), bench.state().version.as_deref()), (UpdateStep::Available, Some(NEW)));
    bench.pass(hours(23));
    assert!(!bench.asked());
    bench.pass(hours(2));
    assert!(bench.asked());

    // Le cambiaron la hora: que se vea lejana no quiere decir que haya que callarse para siempre.
    let mut bench = Bench::with(OLD, State { asked_ms: Some(NOW_MS + 90 * DAY_MS), ..known });
    bench.pass(FIRST_ASK);
    assert!(bench.asked());
}

#[test]
fn solo_pregunta_sola_a_quien_quiere() {
    let mut bench = Bench::new();
    bench.scene.may_ask = false;
    bench.pass(hours(100));
    assert!(!bench.asked());
    // «Buscar ahora» funciona siempre.
    bench.order(Check);
    assert_eq!(bench.step(), UpdateStep::Checking);
    bench.answer(Ok(news_of(7, &[OLD])));
    assert_eq!(bench.step(), UpdateStep::UpToDate);
    assert_eq!(bench.state().version, None);
}

/// A quien no preguntó nada no hay que contarle que hoy no había internet.
#[test]
fn sin_internet_insiste_cada_vez_menos_y_sin_molestar() {
    let mut bench = Bench::offered();
    let checked = bench.state().checked_at_ms;
    bench.pass(hours(26));
    let mut waits = Vec::new();
    for _ in 0..9 {
        bench.answer(Err(UpdateProblem::Offline));
        assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, None));
        let since = bench.now;
        while !bench.jobs.iter().any(|job| matches!(job, Job::Ask { .. })) {
            bench.pass(minutes(15));
        }
        waits.push((bench.now - since).as_secs() / 60);
    }
    assert_eq!(waits, [15, 30, 60, 120, 240, 480, 960, 1440, 1440]);
    // Si lo pidió ella, sí.
    bench.order(Check);
    bench.answer(Err(UpdateProblem::Offline));
    assert_eq!(bench.state().problem, Some(UpdateProblem::Offline));
    assert_eq!(bench.state().checked_at_ms, checked, "la última vez que se pudo");
    // Y vuelve a la calma en cuanto hay respuesta.
    bench.order(Check);
    assert_eq!(bench.state().problem, None);
    bench.answer(Ok(news_of(7, &[NEW])));
    assert_eq!(bench.state().problem, None);
    // La próxima vez que falte, empieza otra vez por poco.
    bench.pass(hours(26));
    bench.answer(Err(UpdateProblem::Offline));
    bench.pass(minutes(15));
    assert!(bench.asked());
}

#[test]
fn un_aviso_falso_no_cambia_nada() {
    let real = notice(8, NOW_MS, vec![release("6.6.6", b"malo")]);
    let mut altered = sign(&real, 1);
    *altered.last_mut().unwrap() ^= 1;
    let mut stolen = sign(&real, 2);
    stolen["MIRROR-AVISO-".len() + 2] = b'1';
    for (name, forged) in [
        ("alterado", altered),
        ("con la firma de otra clave", stolen),
        ("más viejo que el último", news_of(6, &["6.6.6"])),
        ("con el mismo número y otro contenido", news_of(7, &["6.6.6"])),
        ("la página de una red de hotel", b"<html>Acepta las condiciones".to_vec()),
        ("vacío", Vec::new()),
    ] {
        let mut bench = Bench::offered();
        let before = bench.updates.state.clone();
        bench.order(Check);
        bench.answer(Ok(forged));
        assert_eq!(bench.state().problem, Some(UpdateProblem::Damaged), "{name}");
        assert_eq!((bench.step(), bench.state().version.as_deref()), (UpdateStep::Available, Some(NEW)));
        assert_eq!(bench.updates.state, before, "{name}");
        assert_eq!(bench.saved(), None, "{name}");
    }
}

/// Al caducar no se bloquea nada, pero hay que contarlo: alguien puede estar reteniendo las novedades.
#[test]
fn un_aviso_caducado_o_del_futuro_se_cuenta_aunque_nadie_pregunte() {
    let expired = Notice { expires_ms: NOW_MS, ..notice(7, NOW_MS, Vec::new()) };
    let future = Notice { issued_ms: NOW_MS + 9 * DAY_MS, ..notice(7, NOW_MS, Vec::new()) };
    for (notice, problem) in [(expired, UpdateProblem::Expired), (future, UpdateProblem::Clock)] {
        let mut bench = Bench::new();
        bench.pass(FIRST_ASK);
        bench.answer(Ok(sign(&notice, 1)));
        let state = bench.state();
        assert_eq!((state.step, state.problem), (UpdateStep::Unknown, Some(problem)));
        assert_eq!(state.checked_at_ms, None);
    }

    // El que se guardó también caduca, con el servicio en marcha.
    let mut bench = Bench::offered();
    let checked = bench.state().checked_at_ms;
    bench.scene.may_ask = false;
    bench.pass(hours(24 * 181));
    let state = bench.state();
    assert_eq!((state.step, state.problem), (UpdateStep::UpToDate, Some(UpdateProblem::Expired)));
    assert_eq!(state.checked_at_ms, checked, "desde cuándo no se puede comprobar");
    bench.order(Install);
    assert!(bench.bringing().is_none());

    // Tras un corte arrancó con la fecha mal, y después Windows la corrigió. No hay que preguntar para saberlo.
    let mut bench = Bench::offered();
    bench.scene.may_ask = false;
    bench.ms -= 60 * DAY_MS;
    bench.pass(LOOK_EVERY);
    assert_eq!(bench.state().problem, Some(UpdateProblem::Clock));
    bench.ms += 60 * DAY_MS;
    bench.pass(LOOK_EVERY);
    assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, None));
}

/// Tras una versión que jubila la clave que lo firmó, lo guardado ya no vale: se pregunta otra vez.
#[test]
fn lo_guardado_que_ya_no_vale_es_como_no_haber_preguntado() {
    let known = Bench::offered().updates.state.clone();
    for notice in [known.notice.clone().map(|text| text + "x"), Some("esto no es base64".into())] {
        let mut bench = Bench::with(OLD, State { notice, ..known.clone() });
        assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Unknown, None));
        bench.pass(FIRST_ASK);
        assert!(bench.asked());
    }
}

#[test]
fn se_pregunta_donde_diga_el_ultimo_aviso() {
    let mut bench = Bench::new();
    let ask = |bench: &mut Bench| {
        bench.order(Check);
        bench.pick(|job| match job {
            Job::Ask { base, .. } => Some(base.clone()),
            _ => None,
        })
    };
    assert_eq!(ask(&mut bench).as_deref(), Some(BASE));
    let moved = Notice { base: Some("https://otra.ejemplo.app".into()), ..notice(7, NOW_MS, Vec::new()) };
    bench.news(News::Asked(Ok(sign(&moved, 1))));
    assert_eq!(ask(&mut bench).as_deref(), Some("https://otra.ejemplo.app"));
    bench.news(News::Asked(Err(UpdateProblem::Offline)));
    // `desarrollo.json` va por delante.
    bench.updates.terms.forced = Some("http://127.0.0.1:8797".into());
    assert_eq!(ask(&mut bench).as_deref(), Some("http://127.0.0.1:8797"));

    // Compilado sin ninguna dirección: ni pregunta ni se queda buscando.
    let mut bench = Bench::new();
    bench.updates.terms.base = None;
    bench.pass(hours(30));
    bench.order(Check);
    assert!(!bench.asked());
    assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Unknown, Some(UpdateProblem::Offline)));
}

// ---------------------------------------------------------------- Ponerla

#[test]
fn una_sola_pulsacion_la_baja_y_la_pone() {
    let mut bench = Bench::offered();
    bench.pass(hours(5));
    bench.order(Install);
    let total = NEW.len() as u64;
    assert_eq!(bench.step(), UpdateStep::Downloading { done: 0, total });
    assert_eq!(bench.bringing().unwrap().0, NEW);
    bench.news(News::Progress(3));
    assert_eq!(bench.step(), UpdateStep::Downloading { done: 3, total });
    assert_eq!(bench.state().version.as_deref(), Some(NEW));
    assert!(bench.changing().is_none());

    bench.pass(Duration::from_secs(20));
    bench.news(News::Brought(Ok(errand())));
    let change = bench.changing().expect("nadie usa Slipcast");
    let expected = Change { window: true, trial: false, at_ms: bench.ms, ..trial() };
    assert_eq!(change, expected, "con qué comparar la nueva, y sin estar a prueba todavía");
    assert_eq!((bench.step(), bench.state().version.as_deref()), (UpdateStep::Installing, Some(NEW)));
    // Desde aquí manda el otro programa.
    bench.order(Cancel);
    bench.pass(hours(1));
    assert_eq!(bench.step(), UpdateStep::Installing);
    assert!(bench.jobs.iter().all(|job| !matches!(job, Job::Change(..) | Job::Bring { .. })));
}

#[test]
fn espera_a_que_nadie_use_slipcast() {
    let mut bench = Bench::ready_while(moto());
    assert_eq!(bench.step(), UpdateStep::Waiting { by: Some("moto g(60)".into()) });
    bench.pass(hours(3));
    assert!(bench.changing().is_none());
    // Quien lo usa cambia: también hay que esperar a que acabe de unirse otro.
    bench.scene.in_use = Some(None);
    bench.review();
    assert_eq!(bench.step(), UpdateStep::Waiting { by: None });
    bench.scene.in_use = None;
    // Aunque nadie avise de que quedó libre.
    bench.pass(WATCH_EVERY);
    let change = bench.changing().expect("al quedar libre se pone sola");
    assert!(!change.window, "quien lo pidió hace horas ya no está delante");
}

#[test]
fn cancelar_lo_anula_y_no_obliga_a_bajarla_otra_vez() {
    // Esperando.
    let mut bench = Bench::ready_while(moto());
    bench.order(Cancel);
    assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, None));
    bench.scene.in_use = None;
    bench.pass(hours(2));
    assert!(bench.changing().is_none(), "ya no la quiere");
    bench.order(Install);
    assert!(bench.bringing().is_none(), "sigue lista");
    assert!(bench.changing().is_some());

    // Bajándola.
    let mut bench = Bench::offered();
    bench.order(Install);
    let (_, stop) = bench.bringing().unwrap();
    bench.order(Cancel);
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(bench.step(), UpdateStep::Available, "en el acto, aunque la red tarde en soltarse");
    // Se arrepiente antes de que se haya cortado del todo.
    bench.order(Install);
    assert_eq!(bench.step(), UpdateStep::Downloading { done: 0, total: 5 });
    assert!(bench.bringing().is_none(), "de una en una");
    bench.news(News::Brought(Err(UpdateProblem::Offline)));
    assert_eq!(bench.state().problem, None, "la cortó ella");
    let (_, stop) = bench.bringing().expect("ahora sí");
    assert!(!stop.load(Ordering::Relaxed));
}

#[test]
fn si_no_se_puede_bajar_se_dice_y_se_puede_volver_a_intentar() {
    for problem in
        [UpdateProblem::Offline, UpdateProblem::Damaged, UpdateProblem::NoSpace { missing_mb: 120 }]
    {
        let mut bench = Bench::offered();
        bench.order(Install);
        assert!(bench.bringing().is_some());
        bench.news(News::Brought(Err(problem)));
        assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, Some(problem)));
        bench.pass(hours(1));
        assert!(bench.bringing().is_none(), "no insiste sola");
        assert_eq!(bench.state().problem, Some(problem), "hasta que lo vea");
        bench.order(Install);
        assert!(bench.bringing().is_some() && bench.state().problem.is_none());
    }
}

/// El programa que la pone terminó sin haber parado este servicio: no tocó nada.
#[test]
fn si_no_llega_a_ponerse_sigue_la_de_siempre() {
    let mut bench = Bench::ready_while(None);
    assert!(bench.changing().is_some());
    bench.jobs.clear();
    bench.news(News::Ended);
    assert_eq!(bench.saved().unwrap().change, None, "no hay ningún cambio en marcha");
    assert_eq!(bench.finishing(), Some(false), "hay restos que recoger");
    bench.finished(State { ..bench.updates.state.clone() });
    assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, Some(UpdateProblem::Failed)));
    bench.pass(hours(1));
    assert!(bench.changing().is_none() && bench.bringing().is_none(), "no insiste sola");
    bench.order(Install);
    assert!(bench.bringing().is_some(), "se recogió lo que estaba listo");
}

/// Se iba a cambiar una que todavía estaba a prueba. Si no sale, la prueba sigue donde estaba.
#[test]
fn si_no_llega_a_ponerse_la_que_estaba_a_prueba_lo_sigue_estando() {
    let mut bench = Bench::on_trial();
    bench.order(Check);
    bench.answer(Ok(news_of(8, &["0.5.1", NEW])));
    bench.order(Install);
    bench.news(News::Brought(Ok(errand())));
    let change = bench.changing().unwrap();
    assert_eq!((change.from.as_str(), change.to.as_str(), change.trial), (NEW, "0.5.1", false));
    bench.news(News::Ended);
    assert_eq!(bench.updates.state.change, Some(trial()));
}

/// Quien la pide mientras se recoge lo del cambio anterior no tiene que repetirlo.
#[test]
fn lo_que_se_pida_mientras_recoge_espera() {
    let known = Bench::offered().updates.state.clone();
    let mut bench = Bench::started(OLD, known.clone());
    bench.pass(PAUSE);
    bench.order(Later);
    bench.order(Install);
    assert!(bench.bringing().is_none() && bench.saved().is_none(), "lo guardado lo lleva quien recoge");
    bench.finished(known);
    assert!(bench.bringing().is_some());
    assert_eq!(bench.saved().unwrap().later.as_deref(), Some(NEW));
}

#[test]
fn ahora_no_la_guarda_en_ajustes_hasta_que_haya_otra() {
    let mut bench = Bench::offered();
    bench.order(Told);
    assert!(bench.state().told && !bench.state().later);
    bench.order(Later);
    assert!(bench.state().later);
    let known = bench.saved().unwrap();
    assert_eq!((known.told.as_deref(), known.later.as_deref()), (Some(NEW), Some(NEW)));
    let mut bench = Bench::with(OLD, known);
    assert!(bench.state().told && bench.state().later, "también tras reiniciar");
    assert_eq!(bench.step(), UpdateStep::Available, "en Ajustes se puede poner");
    bench.order(Check);
    bench.answer(Ok(news_of(8, &["0.6.0", NEW])));
    let state = bench.state();
    assert_eq!(state.version.as_deref(), Some("0.6.0"));
    assert!(!state.told && !state.later, "de esta no se ha dicho nada");
}

// ---------------------------------------------------------------- Después del cambio

#[test]
fn se_cuenta_como_acabo_hasta_que_la_persona_lo_sabe() {
    let known = Bench::offered().updates.state.clone();
    let installed = State { outcome: outcome(NEW, How::Installed), ..known.clone() };
    let mut bench = Bench::with(NEW, installed);
    let state = bench.state();
    assert_eq!((state.step, state.version.as_deref()), (UpdateStep::Updated, Some(NEW)));
    assert_eq!((state.told, state.problem), (false, None));
    bench.order(Told);
    assert!(bench.saved().unwrap().outcome.unwrap().told);
    assert_eq!(bench.step(), UpdateStep::UpToDate);

    let undone = State { outcome: outcome(NEW, How::Undone), rejected: vec![NEW.into()], ..known.clone() };
    let mut bench = Bench::with(OLD, undone);
    let state = bench.state();
    assert_eq!((state.step, state.version.as_deref()), (UpdateStep::RolledBack, Some(NEW)));
    assert_eq!((state.told, state.problem), (false, Some(UpdateProblem::Failed)));
    bench.order(Told);
    // Decir que es la última que hay sería falso.
    assert!(matches!(bench.state(), UpdateState { step: UpdateStep::RolledBack, told: true, .. }));
    bench.order(Install);
    assert!(bench.bringing().is_none(), "la que falló aquí no se vuelve a ofrecer");
    bench.order(Check);
    bench.answer(Ok(news_of(8, &["0.5.1", NEW])));
    assert_eq!((bench.step(), bench.state().version.as_deref()), (UpdateStep::Available, Some("0.5.1")));

    // Se fue la luz antes de tocar nada: se puede volver a intentar.
    let cut = State { outcome: outcome(NEW, How::NotStarted), ..known };
    let mut bench = Bench::with(OLD, cut);
    assert_eq!((bench.step(), bench.state().problem), (UpdateStep::Available, Some(UpdateProblem::Failed)));
    bench.order(Later);
    assert_eq!(bench.state().problem, None);
}

/// Quien busca otra vez, o pide la siguiente, ya vio cómo acabó la anterior.
#[test]
fn pedir_algo_es_haberlo_visto() {
    let known = Bench::offered().updates.state.clone();
    for order in [Check, Install] {
        let state = State { outcome: outcome("0.4.0", How::Installed), ..known.clone() };
        let mut bench = Bench::with(OLD, state);
        assert_eq!(bench.step(), UpdateStep::Updated);
        bench.order(order);
        assert!(bench.updates.state.outcome.as_ref().unwrap().told);
        assert!(!matches!(bench.step(), UpdateStep::Updated));
    }
}

/// Mientras quien la puso espera, cada cambio cuenta: con el primero todavía no había agente.
#[test]
fn la_version_recien_puesta_dice_como_esta_hasta_que_se_recoge() {
    let state = State { change: Some(trial()), ..State::default() };
    let mut bench = Bench::started(NEW, state.clone());
    bench.scene.life.agent = false;
    bench.review();
    bench.jobs.clear();
    let changes: [fn(&mut Life); 2] = [|life| life.port = false, |life| life.agent = true];
    for change in changes {
        change(&mut bench.scene.life);
        bench.review();
        assert_eq!(bench.told_life().as_ref(), Some(&bench.scene.life));
        bench.review();
        assert_eq!(bench.told_life(), None, "no cambió nada");
    }
    // Recoger puede esperar justo a que lo diga: hay que seguir contándolo.
    bench.pass(PAUSE);
    assert_eq!(bench.finishing(), Some(false));
    bench.scene.life.port = true;
    bench.review();
    assert!(bench.told_life().is_some());
    bench.finished(state);
    bench.scene.life.peers = 5;
    bench.review();
    assert_eq!(bench.told_life(), None, "ya nadie escucha");

    // Y quien no está a prueba no tiene a quién decírselo.
    let mut bench = Bench::started(OLD, State::default());
    assert_eq!(bench.told_life(), None);
}

#[test]
fn insiste_en_recoger_mientras_otro_trabaja() {
    let mut bench = Bench::started(OLD, State::default());
    for _ in 0..20 {
        assert_eq!(bench.finishing(), None);
        bench.pass(PAUSE);
        assert_eq!(bench.finishing(), Some(false));
        bench.news(failed(SetupError::Busy));
    }
    // Si lo que falla es otra cosa, no puede dejar el PC sin versiones nuevas.
    bench.pass(PAUSE);
    for _ in 0..MAX_TRIES {
        assert_eq!(bench.finishing(), Some(false));
        bench.news(failed(SetupError::NeedsAdmin));
        bench.pass(PAUSE);
    }
    assert_eq!(bench.finishing(), None);
    bench.order(Check);
    assert!(bench.asked());
}

#[test]
fn la_app_vuelve_donde_estaba_y_una_sola_vez() {
    let reopened = |bench: &mut Bench| {
        bench.pick(|job| match job {
            Job::Reopen { sessions, window } => Some((sessions.clone(), *window)),
            _ => None,
        })
    };
    for window in [false, true] {
        let change = Change { window, ..trial() };
        let state = State { change: Some(change), reopen: vec![1, 3], ..State::default() };
        let mut bench = Bench::started(NEW, state.clone());
        bench.pass(PAUSE);
        assert_eq!(reopened(&mut bench), None, "quien la puso aún puede quitarla");
        bench.finished(state);
        assert_eq!(reopened(&mut bench), Some((vec![1, 3], window)));
        assert!(bench.saved().unwrap().reopen.is_empty());
        bench.pass(hours(1));
        assert_eq!(reopened(&mut bench), None);
    }
    // Volvió la de antes: también.
    let state = State { outcome: outcome(NEW, How::Undone), reopen: vec![2], ..State::default() };
    assert_eq!(reopened(&mut Bench::with(OLD, state)), Some((vec![2], false)));
}

// ---------------------------------------------------------------- A prueba

/// Cuenta el tiempo encendido. El que pasa dormido, no.
#[test]
fn a_las_24_horas_de_uso_se_da_por_buena() {
    let mut bench = Bench::on_trial();
    let mut saves = 0;
    for _ in 0..23 {
        bench.pass(hours(1));
        saves += u32::from(bench.saved().is_some());
        assert_eq!(bench.finishing(), None);
    }
    assert!(saves >= 23, "si se reinicia no empieza de cero");
    // Una noche dormido: el reloj salta de golpe.
    bench.now += hours(9);
    bench.review();
    bench.pass(minutes(30));
    assert_eq!(bench.finishing(), None, "llevaba 23 horas y media");
    bench.pass(minutes(30));
    assert_eq!(bench.finishing(), Some(true));
    bench.news(failed(SetupError::Busy));
    bench.pass(PAUSE);
    assert_eq!(bench.finishing(), Some(true), "sigue siendo para darla por buena");
    bench.finished(State::default());
    bench.pass(hours(48));
    assert_eq!(bench.finishing(), None);

    let mut bench = Bench::on_trial_with(Change { minutes: TRIAL_MINUTES - 5, ..trial() });
    bench.pass(minutes(10));
    assert_eq!(bench.finishing(), Some(true), "suma ratos de otros días");
}

/// Darla por buena borra lo que hay preparado para la siguiente.
#[test]
fn no_se_da_por_buena_mientras_se_pone_la_siguiente() {
    let mut bench = Bench::on_trial();
    bench.order(Check);
    bench.answer(Ok(news_of(8, &["0.5.1", NEW])));
    bench.scene.in_use = moto();
    bench.order(Install);
    bench.news(News::Brought(Ok(errand())));
    bench.pass(hours(30));
    assert_eq!(bench.finishing(), None);
    bench.order(Cancel);
    bench.pass(minutes(10));
    assert_eq!(bench.finishing(), Some(true));
    // Y lo que estaba listo se fue con lo demás.
    bench.scene.in_use = None;
    bench.finished(State { change: None, ..bench.updates.state.clone() });
    bench.order(Install);
    assert!(bench.bringing().is_some() && bench.changing().is_none());
}

fn falls(bench: &mut Bench, times: usize, every: Duration) {
    for _ in 0..times {
        bench.updates.agent_fell(bench.now);
        bench.review();
        bench.pass(every);
    }
}

#[test]
fn si_su_agente_se_cierra_solo_una_y_otra_vez_vuelve_la_anterior() {
    let mut bench = Bench::on_trial();
    // Las de hace horas ni suman ni esconden las de ahora.
    falls(&mut bench, FALLS, hours(1));
    falls(&mut bench, FALLS - 1, minutes(2));
    bench.pass(BE_SURE);
    assert!(bench.going_back().is_none());
    falls(&mut bench, 1, Duration::ZERO);
    assert!(bench.going_back().is_none(), "quizá Windows se está apagando");
    bench.pass(BE_SURE);
    let change = bench.going_back().expect("cinco veces en nueve minutos");
    assert!(change.failed && change.trial && change.to == NEW, "sin eso anotado, quien vuelve no haría nada");
    assert_eq!(bench.step(), UpdateStep::Installing);
    bench.pass(hours(1));
    assert!(bench.going_back().is_none(), "ya está en ello");

    // No pudo, y este servicio sigue en marcha. Con los mismos motivos lo intentaría sin fin.
    bench.jobs.clear();
    bench.news(News::Ended);
    let known = bench.saved().unwrap();
    assert!(known.change.as_ref().is_some_and(|change| change.trial && !change.failed));
    assert_eq!(bench.finishing(), Some(false));
    bench.finished(known);
    falls(&mut bench, FALLS - 1, minutes(1));
    bench.pass(BE_SURE);
    assert!(bench.going_back().is_none(), "hacen falta motivos nuevos");
    falls(&mut bench, 1, BE_SURE);
    assert!(bench.going_back().is_some());
}

/// Al cerrarse una sesión, o al apagarse el PC, Windows se lleva al agente y al que lo releva. No es culpa suya.
#[test]
fn lo_que_cierra_windows_al_irse_no_cuenta() {
    let mut bench = Bench::on_trial();
    falls(&mut bench, 2 * FALLS, Duration::from_secs(1));
    bench.updates.agent_moved();
    bench.pass(BE_SURE);
    assert!(bench.going_back().is_none(), "el siguiente está en otra sesión");
    // Y en la nueva empieza la cuenta.
    falls(&mut bench, FALLS - 1, Duration::from_secs(1));
    bench.pass(BE_SURE);
    assert!(bench.going_back().is_none());
    falls(&mut bench, 1, BE_SURE);
    assert!(bench.going_back().is_some());
}

#[test]
fn unas_caidas_no_quitan_una_version_buena() {
    // De tarde en tarde le pasa a cualquiera.
    let mut bench = Bench::on_trial();
    falls(&mut bench, 40, minutes(3));
    bench.pass(BE_SURE);
    assert!(bench.going_back().is_none());
    // Con la anterior tampoco funcionaba.
    let mut bench = Bench::on_trial_with(Change { agent: false, ..trial() });
    falls(&mut bench, 40, minutes(1));
    assert!(bench.going_back().is_none());
    // No está a prueba: no hay a dónde volver.
    let mut bench = Bench::new();
    bench.scene.may_ask = false;
    falls(&mut bench, 40, minutes(1));
    assert!(bench.going_back().is_none());
}

/// Lo que ya le pasaba a esta no se le puede reprochar a la siguiente.
#[test]
fn se_anota_si_el_agente_ya_se_caia_antes_del_cambio() {
    for (times, works) in [(FALLS - 1, true), (FALLS, false)] {
        let mut bench = Bench::offered();
        falls(&mut bench, times, Duration::from_secs(20));
        bench.order(Install);
        bench.news(News::Brought(Ok(errand())));
        assert_eq!(bench.changing().unwrap().agent, works, "{times} caídas");
    }
}

/// Lo dijo quien recogía: esta versión nunca llegó a decir que estuviera bien.
#[test]
fn si_al_recoger_se_ve_que_no_funciona_vuelve_la_anterior() {
    let state = State { change: Some(trial()), reopen: vec![1], ..State::default() };
    let mut bench = Bench::started(NEW, state.clone());
    falls(&mut bench, FALLS, Duration::ZERO);
    assert!(bench.going_back().is_none(), "mientras otro la comprueba no se decide nada");
    bench.pass(PAUSE);
    assert_eq!(bench.finishing(), Some(false));
    let failing = Change { failed: true, ..trial() };
    bench.finished(State { change: Some(failing), ..state });
    let state = bench.pick(|job| match job {
        Job::GoBack(state) => Some(state.clone()),
        _ => None,
    });
    assert_eq!(state.unwrap().reopen, [1], "la app la devuelve la que vuelve");
    assert!(!bench.jobs.iter().any(|job| matches!(job, Job::Reopen { .. })));
}

/// La fila que se llama así, en ese idioma.
fn row(bench: &Bench, language: Language, name: &str) -> Option<String> {
    let lines = bench.updates.lines(language);
    lines.into_iter().find(|(found, _)| found == name).map(|(_, value)| value)
}

#[test]
fn el_informe_dice_como_acabo_el_ultimo_cambio() {
    use Language::{En, Es};
    assert!(Bench::new().updates.lines(Es).is_empty());
    let bench = Bench::on_trial_with(Change { minutes: 90, ..trial() });
    let told = row(&bench, Es, "Versión a prueba").unwrap();
    assert!(told.contains("90 de 1440 minutos") && told.contains(OLD), "{told}");
    let told = row(&bench, En, "Version on trial").unwrap();
    assert!(told.contains("90 of 1440 minutes") && told.contains(OLD), "{told}");

    let detail = Some("no abrió su puerto".to_owned());
    let detail_en = Some("it didn't open its port".to_owned());
    let why = Outcome { detail, detail_en, ..outcome(NEW, How::Undone).unwrap() };
    let state = State { outcome: Some(why.clone()), rejected: vec![NEW.into()], ..State::default() };
    let bench = Bench::with(OLD, state.clone());
    let told = row(&bench, Es, "Último cambio de versión").unwrap();
    assert_eq!(told, format!("{NEW}, se quitó y volvió la de antes: no abrió su puerto"));
    let told = row(&bench, En, "Last version change").unwrap();
    assert_eq!(told, format!("{NEW}, removed, and the previous one came back: it didn't open its port"));
    assert_eq!(row(&bench, Es, "Versiones descartadas").as_deref(), Some(NEW));
    assert_eq!(row(&bench, En, "Rejected versions").as_deref(), Some(NEW));

    // Lo anotó una versión que solo sabía español: en inglés se dice lo demás.
    let bench = Bench::with(OLD, State { outcome: Some(Outcome { detail_en: None, ..why }), ..state });
    assert!(row(&bench, Es, "Último cambio de versión").unwrap().ends_with("no abrió su puerto"));
    let told = row(&bench, En, "Last version change").unwrap();
    assert_eq!(told, format!("{NEW}, removed, and the previous one came back"));

    // Compilada sin dirección, por ejemplo para un ensayo.
    let mut bench = Bench::new();
    bench.updates.terms.base = None;
    assert!(row(&bench, Es, "Versiones nuevas").is_some() && row(&bench, En, "New versions").is_some());
}

/// Sea cual sea la fila, ninguna palabra del otro idioma.
#[test]
fn lo_de_las_versiones_sale_entero_en_ingles() {
    let (detail, detail_en) = (Some("se caía".to_owned()), Some("it crashed".to_owned()));
    for how in [How::Installed, How::NotStarted, How::Undone] {
        let told =
            Outcome { detail: detail.clone(), detail_en: detail_en.clone(), ..outcome(NEW, how).unwrap() };
        let state = State {
            change: Some(trial()),
            outcome: Some(told),
            rejected: vec!["0.1.0".into()],
            ..State::default()
        };
        let mut bench = Bench::started(NEW, state);
        bench.updates.terms.base = None;
        let (spanish, english) = (bench.updates.lines(Language::Es), bench.updates.lines(Language::En));
        assert_eq!((spanish.len(), english.len()), (4, 4));
        for (name, value) in &english {
            assert!(!is_spanish(name) && !is_spanish(value), "{name}: {value}");
        }
    }
}
