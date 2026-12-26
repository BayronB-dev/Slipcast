//! Qué se hace con las versiones nuevas: cuándo se pregunta si las hay, cuál se ofrece, cuándo se puede poner y qué
//! se le cuenta a la persona. Aquí no hay red ni disco, y la hora la trae quien llama. Lo que hay que hacer sale
//! como [`Job`], lo hace [`super::updater`] y vuelve como [`News`].
//!
//! Reglas que lo guían:
//! - Nada se descarga hasta que la persona lo pide. Pedido una vez, se pone en cuanto nadie use Slipcast.
//! - Hay un solo encargo en marcha. Lo que se pida mientras tanto espera a que acabe.
//! - Una versión a prueba vuelve atrás si su agente se cierra solo una y otra vez y con la anterior no pasaba. Que
//!   lo reinicie el servicio no cuenta: quizá solo está apagado el monitor.

use mirror_proto::ipc::{UpdateOrder, UpdateProblem, UpdateState, UpdateStep};
use mirror_proto::{say, Language};
use mirror_setup::life::Life;
use mirror_setup::notice::{Key, Notice, Refused, Release};
use mirror_setup::prepare::Errand;
use mirror_setup::setup::{Failure, SetupError};
use mirror_setup::state::{Change, How, Outcome, State, TRIAL_MINUTES};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lo que se espera para recoger lo que quedara de un cambio, y entre un intento y otro: quien puso esta versión
/// todavía está terminando. La app no vuelve hasta entonces.
const PAUSE: Duration = Duration::from_secs(2);
/// Los intentos, si lo que falla no es que otro esté trabajando.
const MAX_TRIES: u32 = 3;
/// Un PC recién encendido puede tardar en tener red.
const FIRST_ASK: Duration = Duration::from_secs(120);
/// Cada cuánto se mira si ya toca preguntar. No se calcula de una vez: el PC duerme, y le pueden cambiar la hora.
const LOOK_EVERY: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// Si no se pudo, se vuelve a intentar antes, pero cada vez más tarde.
const RETRY: Duration = Duration::from_secs(15 * 60);
/// Con la versión ya bajada, cada cuánto se mira si Slipcast quedó libre, por si nadie lo dice.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// Los minutos de uso que se suman de una vez a la versión que está a prueba.
const TRIAL_STEP: u32 = 10;
/// Un agente que se cierra solo tantas veces en tan poco tiempo no funciona en este PC.
const FALLS: usize = 5;
const FALLS_WITHIN: Duration = Duration::from_secs(10 * 60);
/// Pero Windows también se lleva al agente, y al que lo releva, cuando cierra una sesión o se apaga. Antes de volver
/// atrás se espera a ver si era eso.
const BE_SURE: Duration = Duration::from_secs(60);
/// Quien la pidió hace menos de esto sigue delante: la app vuelve con su ventana abierta.
const STILL_THERE: Duration = Duration::from_secs(120);

/// Con ella se corta una descarga desde fuera.
pub type Stop = Arc<AtomicBool>;

/// Se hacen en orden. Solo hay uno en marcha de los que contestan.
#[derive(Debug)]
pub enum Job {
    /// Guardar `estado.json`.
    Save(Box<State>),
    /// Decirle a quien puso esta versión cómo está.
    Tell(Life),
    /// Pedir el aviso que haya en esa dirección. Contesta [`News::Asked`].
    Ask { base: String },
    /// Bajar esa versión y dejar listo el programa que la pone. Contesta [`News::Brought`].
    Bring { base: String, release: Release, stop: Stop },
    /// Copiar los datos por si hay que volver, guardar eso y lanzar el programa que cambia la versión. Lo primero
    /// que hará es parar este servicio: solo se contesta, con [`News::Ended`], si no llegó a hacerlo.
    Change(Box<State>, Errand),
    /// Guardar eso y lanzar la versión anterior para que vuelva. Contesta igual.
    GoBack(Box<State>),
    /// Terminar lo que quedara de un cambio. Con `proven`, la versión que estaba a prueba se ganó el sitio.
    /// Contesta [`News::Finished`], y hasta entonces `estado.json` lo lleva él.
    Finish { proven: bool },
    /// Volver a abrir la app en las sesiones de Windows donde estaba. `window`: con su ventana, donde esté la
    /// persona.
    Reopen { sessions: Vec<u32>, window: bool },
}

#[derive(Debug)]
pub enum News {
    Asked(Result<Vec<u8>, UpdateProblem>),
    /// Bytes que ya están en el disco o de camino.
    Progress(u64),
    Brought(Result<Errand, UpdateProblem>),
    /// El programa que iba a cambiar la versión terminó, y este servicio sigue en marcha.
    Ended,
    Finished(Result<Box<State>, Failure>),
}

/// Lo que no cambia mientras el servicio corre.
pub struct Terms {
    pub version: String,
    /// La compilación de Windows.
    pub build: u32,
    /// Las que pueden firmar un aviso.
    pub keys: Vec<Key>,
    /// Dónde se pregunta, mientras ningún aviso diga otra cosa.
    pub base: Option<String>,
    /// Dónde se pregunta diga lo que diga el aviso. Para desarrollo.
    pub forced: Option<String>,
}

/// Lo que pasa alrededor.
#[derive(Clone, Debug)]
pub struct Scene {
    /// Si alguien usa Slipcast, y qué dispositivo.
    pub in_use: Option<Option<String>>,
    /// Cómo está este servicio.
    pub life: Life,
    /// Se puede preguntar sin que nadie lo pida.
    pub may_ask: bool,
}

/// El encargo en marcha.
enum Doing {
    Finishing,
    Asking,
    Bringing {
        release: Release,
        done: u64,
        stop: Stop,
    },
    /// Otro programa está poniendo esa versión. Si le sale bien, este servicio no llega a saberlo. `before`: la que
    /// estuviera a prueba, para seguir donde estaba si no le sale.
    Changing {
        to: String,
        before: Option<Change>,
    },
    GoingBack,
}

pub struct Updates {
    terms: Terms,
    /// Lo de `estado.json`, y lo último que se mandó guardar.
    state: State,
    saved: State,
    /// El último aviso, si todavía vale, y lo que ofrece a este PC. Si es por la fecha por lo que no vale, `stale`.
    notice: Option<Notice>,
    offer: Option<Release>,
    stale: Option<UpdateProblem>,
    doing: Option<Doing>,
    /// Lo que pidió la persona y falta por hacer: buscar, y ponerla, con cuándo lo pidió.
    check: bool,
    install: Option<Instant>,
    /// Lo que ya está listo para ponerse, por la huella de su paquete.
    ready: Option<(String, Errand)>,
    /// Por qué no salió bien lo último que se intentó.
    problem: Option<UpdateProblem>,
    in_use: Option<Option<String>>,

    /// Cuándo recoger lo que quedara de un cambio; `None` si ya está.
    finish_at: Option<Instant>,
    /// Los intentos que fallaron, y si alguno salió bien.
    tries: u32,
    finished: bool,
    /// Lo último que se dijo de cómo está este servicio.
    told: Option<Life>,
    ask_at: Instant,
    /// Las veces seguidas que no se pudo preguntar.
    misses: u32,
    watch_at: Instant,
    /// Cuándo sumar otro rato de prueba.
    trial_at: Instant,
    /// Las últimas veces que el agente se cerró solo, y desde cuándo son demasiadas.
    falls: VecDeque<Instant>,
    failing_since: Option<Instant>,
    /// Llegó algo que todavía no se ha atendido.
    touched: bool,
    jobs: Vec<Job>,
}

impl Updates {
    pub fn new(terms: Terms, state: State, now: Instant, now_ms: u64) -> Self {
        let mut updates = Self {
            terms,
            saved: state.clone(),
            state,
            notice: None,
            offer: None,
            stale: None,
            doing: None,
            check: false,
            install: None,
            ready: None,
            problem: None,
            in_use: None,
            finish_at: Some(now + PAUSE),
            tries: 0,
            finished: false,
            told: None,
            ask_at: now + FIRST_ASK,
            misses: 0,
            watch_at: now,
            trial_at: now + trial_step(),
            falls: VecDeque::new(),
            failing_since: None,
            touched: true,
            jobs: Vec::new(),
        };
        updates.read_notice(now_ms);
        updates
    }

    /// Lo que decide la persona.
    pub fn order(&mut self, order: UpdateOrder, now: Instant) {
        self.touched = true;
        let offered = self.offer.as_ref().map(|release| release.version.clone());
        match order {
            UpdateOrder::Check => {
                self.close_last();
                self.check = true;
            }
            UpdateOrder::Install if offered.is_some() => {
                self.close_last();
                self.install = Some(now);
            }
            UpdateOrder::Later if offered.is_some() => {
                self.close_last();
                self.state.later = offered;
            }
            UpdateOrder::Told => match self.untold(&[How::Installed, How::Undone]) {
                Some(outcome) => outcome.told = true,
                None => self.state.told = offered.or(self.state.told.take()),
            },
            UpdateOrder::Cancel => {
                self.install = None;
                if let Some(Doing::Bringing { stop, .. }) = &self.doing {
                    stop.store(true, Ordering::Relaxed);
                }
            }
            UpdateOrder::Install | UpdateOrder::Later => {}
        }
    }

    /// Quien pide algo ya vio cómo acabó lo anterior.
    fn close_last(&mut self) {
        self.problem = None;
        self.state.outcome.iter_mut().for_each(|outcome| outcome.told = true);
    }

    fn untold(&mut self, which: &[How]) -> Option<&mut Outcome> {
        self.state.outcome.as_mut().filter(|outcome| !outcome.told && which.contains(&outcome.how))
    }

    /// Cómo fue lo que se encargó.
    pub fn news(&mut self, news: News, now: Instant, now_ms: u64) {
        self.touched = true;
        match news {
            News::Progress(bytes) => {
                if let Some(Doing::Bringing { done, .. }) = &mut self.doing {
                    *done = bytes;
                }
            }
            News::Asked(answer) => {
                self.doing = None;
                self.answered(answer, now, now_ms);
            }
            News::Brought(result) => {
                let Some(Doing::Bringing { release, stop, .. }) = self.doing.take() else { return };
                match result {
                    Ok(errand) => self.ready = Some((release.package.sha256, errand)),
                    // La cortó la persona. Si después se arrepintió, se empieza otra vez.
                    Err(_) if stop.load(Ordering::Relaxed) => {}
                    Err(problem) => (self.install, self.problem) = (None, Some(problem)),
                }
            }
            News::Ended => {
                self.finish_at = Some(now);
                match self.doing.take() {
                    Some(Doing::Changing { before, .. }) => {
                        (self.install, self.problem) = (None, Some(UpdateProblem::Failed));
                        self.state.change = before;
                    }
                    // No pudo volver. Con los mismos motivos se intentaría sin fin: hacen falta otros.
                    Some(Doing::GoingBack) => {
                        self.agent_moved();
                        if let Some(change) = &mut self.state.change {
                            (change.failed, change.starts) = (false, Vec::new());
                        }
                    }
                    _ => self.finish_at = Some(now + PAUSE),
                }
            }
            News::Finished(result) => {
                self.doing = None;
                self.recovered(result, now, now_ms);
            }
        }
    }

    fn answered(&mut self, answer: Result<Vec<u8>, UpdateProblem>, now: Instant, now_ms: u64) {
        let wanted = std::mem::take(&mut self.check);
        let taken = answer.and_then(|bytes| {
            self.state.take_notice(&bytes, &self.terms.keys, now_ms).map_err(|why| {
                log::warn!("el aviso de versiones no vale: {why}");
                problem_with(why)
            })
        });
        match taken {
            Ok(_) => {
                self.state.asked_ms = Some(now_ms);
                (self.problem, self.misses, self.ask_at) = (None, 0, now + LOOK_EVERY);
                self.read_notice(now_ms);
            }
            Err(problem) => {
                self.ask_at = now + (RETRY * 2u32.pow(self.misses.min(10))).min(DAY);
                self.misses += 1;
                // A quien no preguntó no hay que contarle que hoy no había internet.
                if wanted || matches!(problem, UpdateProblem::Expired | UpdateProblem::Clock) {
                    self.problem = Some(problem);
                }
            }
        }
    }

    /// Alguien terminó lo que quedara de un cambio, o no pudo.
    fn recovered(&mut self, result: Result<Box<State>, Failure>, now: Instant, now_ms: u64) {
        match result {
            Ok(state) => {
                (self.finished, self.tries) = (true, 0);
                // Lo que la persona dijo mientras tanto solo se sabe aquí.
                self.saved = (*state).clone();
                let State { change, rejected, reopen, outcome, .. } = *state;
                self.state = State { change, rejected, reopen, outcome, ..std::mem::take(&mut self.state) };
            }
            Err(failure) => {
                self.tries += u32::from(!matches!(failure.error, SetupError::Busy));
                if self.tries < MAX_TRIES {
                    self.finish_at = Some(now + PAUSE);
                    return;
                }
                self.tries = 0;
                let cause = failure.detail().unwrap_or_default();
                log::error!("no se pudo recoger lo que quedara de un cambio de versión: {failure} {cause}");
            }
        }
        // Lo que hubiera listo para ponerse se fue con lo demás.
        self.ready = None;
        self.read_notice(now_ms);
        // Si esta no funciona, la app la devuelve la que vuelve.
        if !self.state.reopen.is_empty() && !self.failed() {
            let window = self.state.change.as_ref().is_some_and(|change| change.window);
            let sessions = std::mem::take(&mut self.state.reopen);
            self.jobs.push(Job::Reopen { sessions, window });
        }
    }

    /// Lo que ofrece el último aviso que se guardó, comprobado otra vez.
    fn read_notice(&mut self, now_ms: u64) {
        (self.notice, self.offer, self.stale) = (None, None, None);
        match self.state.last_notice(&self.terms.keys, now_ms) {
            Some(Ok(notice)) => {
                let Terms { version, build, .. } = &self.terms;
                self.offer = notice.best(version, &self.state.rejected, *build).cloned();
                self.notice = Some(notice);
            }
            Some(Err(why @ (Refused::Expired | Refused::FromTheFuture))) => {
                self.stale = Some(problem_with(why))
            }
            // Esta versión ya no se fía de quien lo firmó: como si nunca se hubiera preguntado.
            Some(Err(why)) => {
                log::warn!("el último aviso de versiones ya no vale: {why}");
                (self.state.notice, self.state.asked_ms) = (None, None);
            }
            None => {}
        }
    }

    /// El agente se cerró solo.
    pub fn agent_fell(&mut self, now: Instant) {
        self.touched = true;
        self.falls.push_back(now);
        if self.falls.len() > FALLS {
            self.falls.pop_front();
        }
        if self.keeps_falling(now) {
            self.failing_since.get_or_insert(now);
        }
    }

    /// El agente está ahora en otra sesión de Windows: lo que pasara en la de antes no dice nada de él.
    pub fn agent_moved(&mut self) {
        self.falls.clear();
        self.failing_since = None;
    }

    fn keeps_falling(&self, now: Instant) -> bool {
        self.falls.len() == FALLS && self.falls.iter().all(|at| now < *at + FALLS_WITHIN)
    }

    /// Cuándo se da por perdida a la versión a prueba si nada cambia. Lo que ya le pasaba a la anterior no se le
    /// puede reprochar.
    fn condemned_at(&self) -> Option<Instant> {
        let since = self.failing_since.filter(|_| self.on_trial().is_some_and(|change| change.agent));
        since.map(|since| since + BE_SURE)
    }

    /// Esta versión está a prueba.
    fn on_trial(&self) -> Option<&Change> {
        self.state.change.as_ref().filter(|change| change.trial && change.to == self.terms.version)
    }

    /// Está a prueba y hay que volver a la anterior.
    fn failed(&self) -> bool {
        self.on_trial().is_some_and(|change| change.failed)
    }

    /// Si ahora mismo hay algo que decidir. Pasan muchas cosas por segundo que aquí no importan.
    pub fn needs_review(&self, now: Instant) -> bool {
        let watching = self.install.is_some() || self.is_telling();
        self.touched || watching || self.deadline().is_some_and(|at| at <= now)
    }

    /// Quien puso esta versión espera a que diga que está bien.
    fn is_telling(&self) -> bool {
        !self.finished && self.on_trial().is_some()
    }

    /// Hay que llamarla cuando lo pida [`Self::needs_review`]. Después, recoger lo decidido con [`Self::take_jobs`].
    pub fn review(&mut self, scene: Scene, now: Instant, now_ms: u64) {
        self.touched = false;
        self.in_use.clone_from(&scene.in_use);
        self.watch_at = now + WATCH_EVERY;
        if self.is_telling() && self.told.as_ref() != Some(&scene.life) {
            self.told = Some(scene.life.clone());
            self.jobs.push(Job::Tell(scene.life.clone()));
        }
        self.count_trial(now);
        if self.doing.is_none() {
            self.next(&scene, now, now_ms);
        }
        self.save();
    }

    /// Mientras alguien recoge, lo guardado lo lleva él.
    fn save(&mut self) {
        if self.state != self.saved && !matches!(self.doing, Some(Doing::Finishing)) {
            self.saved = self.state.clone();
            self.jobs.push(Job::Save(Box::new(self.state.clone())));
        }
    }

    /// Tras dormir, el reloj salta de golpe y solo cuenta como un rato.
    fn count_trial(&mut self, now: Instant) {
        if now < self.trial_at {
            return;
        }
        self.trial_at = now + trial_step();
        if !self.finished || self.on_trial().is_none() {
            return;
        }
        let change = self.state.change.iter_mut();
        change.for_each(|change| change.minutes = change.minutes.saturating_add(TRIAL_STEP));
        // Darla por buena borraría la que se está poniendo.
        if self.is_proven() && self.install.is_none() {
            self.finish_at.get_or_insert(now);
        }
    }

    fn is_proven(&self) -> bool {
        self.on_trial().is_some_and(|change| change.minutes >= TRIAL_MINUTES)
    }

    /// Lo siguiente que hay que encargar, si toca algo.
    fn next(&mut self, scene: &Scene, now: Instant, now_ms: u64) {
        if let Some(at) = self.finish_at {
            if now >= at {
                self.finish_at = None;
                self.save();
                self.doing = Some(Doing::Finishing);
                self.jobs.push(Job::Finish { proven: self.is_proven() });
            }
            return;
        }
        if self.condemned_at().is_some_and(|at| now >= at) {
            self.state.change.iter_mut().for_each(|change| change.failed = true);
        }
        if self.failed() {
            log::error!("esta versión no funciona en este PC: vuelve la anterior");
            self.doing = Some(Doing::GoingBack);
            self.saved = self.state.clone();
            return self.jobs.push(Job::GoBack(Box::new(self.state.clone())));
        }
        if let Some(asked) = self.install {
            return self.advance(scene, asked, now, now_ms);
        }
        let due = now >= self.ask_at && self.look(now, now_ms) && scene.may_ask;
        if due || self.check {
            self.ask();
        }
    }

    /// Si ya pasó un día desde que se pudo preguntar.
    fn look(&mut self, now: Instant, now_ms: u64) -> bool {
        self.ask_at = now + LOOK_EVERY;
        // El aviso que se guardó también caduca.
        self.read_notice(now_ms);
        let long_ago = |asked: u64| u128::from(now_ms.abs_diff(asked)) >= DAY.as_millis();
        self.state.asked_ms.is_none_or(long_ago)
    }

    fn ask(&mut self) {
        match self.base() {
            Some(base) => {
                self.doing = Some(Doing::Asking);
                self.jobs.push(Job::Ask { base });
            }
            None if std::mem::take(&mut self.check) => self.problem = Some(UpdateProblem::Offline),
            None => {}
        }
    }

    fn base(&self) -> Option<String> {
        let Terms { forced, base, .. } = &self.terms;
        forced.as_ref().or(self.state.base.as_ref()).or(base.as_ref()).cloned()
    }

    /// La persona la pidió: bajarla y, cuando nadie use Slipcast, ponerla.
    fn advance(&mut self, scene: &Scene, asked: Instant, now: Instant, now_ms: u64) {
        let (Some(release), Some(base)) = (self.offer.clone(), self.base()) else {
            self.install = None;
            return;
        };
        if !self.is_ready() {
            let stop = Stop::default();
            self.jobs.push(Job::Bring { base, release: release.clone(), stop: stop.clone() });
            self.doing = Some(Doing::Bringing { release, done: 0, stop });
            return;
        }
        if scene.in_use.is_some() {
            return;
        }
        let Some((_, errand)) = self.ready.take() else { return };
        let Life { id, peers, agent, .. } = &scene.life;
        let change = Change {
            from: self.terms.version.clone(),
            to: release.version.clone(),
            id: id.clone(),
            peers: *peers,
            agent: *agent && !self.keeps_falling(now),
            window: now < asked + STILL_THERE,
            at_ms: now_ms,
            ..Change::default()
        };
        log::info!("nadie usa Slipcast: se pone la {}", release.version);
        let before = self.state.change.replace(change);
        self.doing = Some(Doing::Changing { to: release.version, before });
        self.saved = self.state.clone();
        self.jobs.push(Job::Change(Box::new(self.state.clone()), errand));
    }

    fn is_ready(&self) -> bool {
        let offered = self.offer.as_ref().map(|release| &release.package.sha256);
        offered.is_some() && offered == self.ready.as_ref().map(|(digest, _)| digest)
    }

    /// Cuándo hay que volver a llamar a [`Self::review`] aunque no pase nada.
    pub fn deadline(&self) -> Option<Instant> {
        let next = match (&self.doing, self.finish_at) {
            (Some(_), _) => None,
            (None, Some(at)) => Some(at),
            (None, None) => {
                let work = if self.install.is_some() { self.watch_at } else { self.ask_at };
                self.condemned_at().into_iter().chain([work]).min()
            }
        };
        let trial = self.on_trial().map(|_| self.trial_at);
        trial.into_iter().chain(next).min()
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    /// Lo que se le cuenta a la ventana.
    pub fn shown(&self) -> UpdateState {
        let (step, version) = self.step();
        let outcome = self.state.outcome.as_ref();
        let is = |other: &Option<String>| version.is_some() && version == *other;
        let told = match step {
            UpdateStep::Updated | UpdateStep::RolledBack => outcome.is_some_and(|outcome| outcome.told),
            _ => is(&self.state.told),
        };
        let untried = outcome.is_some_and(|outcome| !outcome.told && outcome.how == How::NotStarted);
        let problem = match step {
            UpdateStep::RolledBack => self.problem.or(Some(UpdateProblem::Failed)),
            UpdateStep::Unknown | UpdateStep::UpToDate | UpdateStep::Available => {
                self.problem.or(self.stale).or(untried.then_some(UpdateProblem::Failed))
            }
            _ => None,
        };
        let mut releases = self.notice.iter().flat_map(|notice| &notice.releases);
        let (news, news_en) = releases
            .find(|release| version.as_ref() == Some(&release.version))
            .map(|release| (release.news.clone(), release.news_en.clone()))
            .unwrap_or_default();
        UpdateState {
            news,
            checked_at_ms: self.state.asked_ms,
            problem,
            told,
            later: step == UpdateStep::Available && is(&self.state.later),
            version,
            step,
            news_en,
        }
    }

    fn step(&self) -> (UpdateStep, Option<String>) {
        let offered = self.offer.as_ref().map(|release| release.version.clone());
        match (&self.doing, &self.offer) {
            (Some(Doing::Changing { to, .. }), _) => return (UpdateStep::Installing, Some(to.clone())),
            (Some(Doing::GoingBack), _) => {
                let from = self.on_trial().map(|change| change.from.clone());
                return (UpdateStep::Installing, from);
            }
            (_, Some(_)) if self.install.is_some() && self.is_ready() => {
                return (UpdateStep::Waiting { by: self.in_use.clone().flatten() }, offered);
            }
            (doing, Some(release)) if self.install.is_some() => {
                let done = if let Some(Doing::Bringing { done, .. }) = doing { *done } else { 0 };
                return (UpdateStep::Downloading { done, total: release.package.size }, offered);
            }
            _ => {}
        }
        if self.check {
            return (UpdateStep::Checking, None);
        }
        let last = self.state.outcome.as_ref().map(|outcome| (outcome.how, outcome.told, &outcome.version));
        match last {
            Some((How::Installed, false, version)) => (UpdateStep::Updated, Some(version.clone())),
            Some((How::Undone, false, version)) => (UpdateStep::RolledBack, Some(version.clone())),
            _ if offered.is_some() => (UpdateStep::Available, offered),
            // Decir que no hay otra sería falso.
            Some((How::Undone, true, version)) => (UpdateStep::RolledBack, Some(version.clone())),
            _ if self.state.asked_ms.is_some() => (UpdateStep::UpToDate, None),
            _ => (UpdateStep::Unknown, None),
        }
    }

    /// Para Diagnóstico y el informe.
    pub fn lines(&self, language: Language) -> Vec<(String, String)> {
        let mut lines = Vec::new();
        let mut tell = |name: &str, text: String| lines.push((name.to_owned(), text));
        if self.base().is_none() {
            let nowhere = language
                .pick("esta copia no sabe dónde buscarlas", "this copy doesn't know where to look for them");
            tell(language.pick("Versiones nuevas", "New versions"), nowhere.into());
        }
        if let Some(Change { minutes, from, .. }) = self.on_trial() {
            let text = say!(
                language,
                "lleva {minutes} de {TRIAL_MINUTES} minutos; si falla, vuelve la {from}",
                "{minutes} of {TRIAL_MINUTES} minutes so far; if it fails, {from} comes back"
            );
            tell(language.pick("Versión a prueba", "Version on trial"), text);
        }
        if let Some(Outcome { version, how, detail, detail_en, .. }) = &self.state.outcome {
            let how = match how {
                How::Installed => language.pick("se puso", "installed"),
                How::NotStarted => language.pick("no se llegó a tocar nada", "nothing was changed"),
                How::Undone => {
                    language.pick("se quitó y volvió la de antes", "removed, and the previous one came back")
                }
            };
            // Lo que anotó una versión anterior a la 0.5.0 solo está en español: en inglés se calla, y sigue en el
            // registro.
            let detail = language.pick(detail, detail_en).as_ref();
            let detail = detail.map(|detail| format!(": {detail}")).unwrap_or_default();
            let name = language.pick("Último cambio de versión", "Last version change");
            tell(name, format!("{version}, {how}{detail}"));
        }
        if !self.state.rejected.is_empty() {
            let name = language.pick("Versiones descartadas", "Rejected versions");
            tell(name, self.state.rejected.join(", "));
        }
        lines
    }
}

impl Drop for Updates {
    /// Que el servicio termine no puede esperar a la red.
    fn drop(&mut self) {
        if let Some(Doing::Bringing { stop, .. }) = &self.doing {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

fn trial_step() -> Duration {
    Duration::from_secs(u64::from(TRIAL_STEP) * 60)
}

/// Lo que se le cuenta a la persona de un aviso que no vale.
fn problem_with(why: Refused) -> UpdateProblem {
    match why {
        Refused::Expired => UpdateProblem::Expired,
        Refused::FromTheFuture => UpdateProblem::Clock,
        _ => UpdateProblem::Damaged,
    }
}

#[cfg(test)]
#[path = "updates_tests.rs"]
pub(crate) mod tests;
