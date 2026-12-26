//! Preparar el celular por cable, o un televisor por la red: une `mirror-cable`, que hace el trabajo,
//! con la página, que muestra los pasos, la ayuda, lo que falte y la pregunta si la hay.

use crate::contract::{CableStatus, CableStep, StepState};
use crate::journal;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use mirror_cable::{
    Absent, Cable, CableError, Connected, Detection, Door, Help, Item, News, Order, Phone, Report, Role,
    Step, Television,
};
use mirror_proto::ipc::PairingProblem;
use mirror_proto::Language;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Lo que se espera a que el servicio dé la invitación.
const SERVICE_PATIENCE: Duration = Duration::from_secs(10);

/// Qué se prepara.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// El celular que se conecte por USB.
    Phone,
    /// Lo que copió la persona de la pantalla del televisor, tal como lo escribió.
    Television { address: String, code: Option<String> },
}

impl Target {
    pub fn is_television(&self) -> bool {
        *self != Self::Phone
    }
}

/// Lo que el servicio cuenta de un celular que se une con la invitación del cable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Joining {
    /// La invitación. Llega la primera.
    Invited(String),
    /// Falta que la persona acepte en Windows.
    Asking,
    Joined,
    Refused(PairingProblem),
}

/// Lo que la app le ofrece al trabajo mientras dura.
pub struct CableContext {
    pub(crate) target: Target,
    pub(crate) report: Box<dyn Fn(CableStatus) + Send>,
    /// Pide al servicio una invitación para el cable. Por el canal llega todo lo que pase con ella; si se
    /// corta, el servicio se fue.
    pub(crate) join: Box<dyn Fn() -> Receiver<Joining> + Send>,
    /// Se cortó con el celular ya tocado.
    pub(crate) halfway: Box<dyn Fn() + Send>,
    pub(crate) confirmed: Receiver<()>,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl CableContext {
    /// Muestra cómo va. Cada aviso reemplaza al anterior, así que siempre lleva los cuatro pasos.
    pub fn report(&self, status: CableStatus) {
        (self.report)(status);
    }

    /// Muestra `status`, que lleva en `confirm` el texto del botón, y espera. `false` si la
    /// persona se fue sin pulsarlo.
    pub fn confirm(&self, status: CableStatus) -> bool {
        // Una pulsación de más en la pregunta anterior no contesta a esta.
        while self.confirmed.try_recv().is_ok() {}
        self.report(status);
        while !self.cancelled() {
            if self.confirmed.recv_timeout(Duration::from_millis(100)).is_ok() {
                return true;
            }
        }
        false
    }

    /// Se enciende si la persona sale de la pantalla: hay que terminar cuanto antes.
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// La puerta del servicio, vista desde un trabajo.
struct ServiceDoor<'a> {
    context: &'a CableContext,
    news: Option<Receiver<Joining>>,
}

impl Door for ServiceDoor<'_> {
    fn invite(&mut self) -> Result<String, String> {
        let news = (self.context.join)();
        match news.recv_timeout(SERVICE_PATIENCE) {
            Ok(Joining::Invited(text)) => {
                self.news = Some(news);
                Ok(text)
            }
            _ => Err(said(
                "El servicio de Slipcast no contestó. Reinicia el PC y repite.",
                "The Slipcast service didn't respond. Restart the PC and try again.",
            )),
        }
    }

    fn news(&mut self, limit: Duration) -> Option<News> {
        match self.news.as_ref()?.recv_timeout(limit) {
            Ok(Joining::Asking) => Some(News::Asking),
            Ok(Joining::Joined) => Some(News::Joined),
            Ok(Joining::Refused(why)) => {
                use mirror_proto::DeviceKind::{Phone, Watcher};
                let who = if self.context.target.is_television() { Watcher } else { Phone };
                Some(News::Refused(why.text(Language::current(), who).into()))
            }
            // Cambió la red de este PC, y con ella el código: el celular ya tiene el suyo.
            Ok(Joining::Invited(_)) | Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(News::Refused(said(
                "Se perdió la conexión con el servicio de Slipcast. Repite.",
                "The connection to the Slipcast service was lost. Try again.",
            ))),
        }
    }
}

/// Lo que se le dice a la persona, en el idioma de este proceso.
fn said(es: &str, en: &str) -> String {
    Language::current().pick(es, en).into()
}

/// Lo que impide unir ninguno desde esta cuenta de Windows, si algo lo impide. Lo sabe el servicio, y se le pregunta
/// como si ya se fuera a unir. La invitación que dé no se usa: vence antes de lo que puede tardar todo lo demás.
fn refusal(context: &CableContext) -> Option<PairingProblem> {
    match (context.join)().recv_timeout(SERVICE_PATIENCE) {
        Ok(Joining::Refused(why @ PairingProblem::NotAdmin)) => Some(why),
        // Cualquier otra cosa se dirá al unirlos, que es cuando importa.
        _ => None,
    }
}

/// Se siguió la guía de una marca, y falta decir qué se puede dejar como estaba. Entre un intento y el siguiente
/// la persona puede incluso salir de la pantalla.
static GUIDED: AtomicBool = AtomicBool::new(false);

/// Corre en su propio hilo hasta terminar. Quien une de verdad a los dos es el servicio, y la app se entera
/// por él.
pub fn run(context: &CableContext) {
    let step = Cell::new(CableStep::Find);
    let television = context.target.is_television();
    let accepted = Cell::new(matches!(context.target, Target::Television { code: None, .. }));
    let tell = |status: CableStatus| {
        remember(&GUIDED, &status);
        context.report(CableStatus { accepted: accepted.get(), ..status });
    };
    let show = |help: Option<Help>| {
        let steps = help.map_or(&[] as &[String], |help| help.steps);
        tell(status(step.get(), StepState::Active, help.map(|help| help.text), steps));
    };
    show(None);
    // Antes de tocar el celular: instalarle la app para no poder unirlo después no le sirve a nadie.
    if let Some(why) = refusal(context) {
        return tell(status(CableStep::Find, StepState::Failed, Some(&why.to_string()), &[]));
    }
    // Sin nada enchufado, lo que hace falta se dice ya: adb tarda unos segundos en ponerse en marcha.
    if !television && !mirror_cable::phone_plugged() {
        show(Some(Absent::NoData.help()));
    }
    match prepare(context, &step, &accepted, &show) {
        Ok(report) => tell(outcome(&report, television, GUIDED.load(Ordering::Relaxed))),
        Err(CableError::Cancelled) if step.get() != CableStep::Find => (context.halfway)(),
        Err(CableError::Cancelled) => {}
        Err(why) => {
            // Con estos hay que empezar por el principio.
            let again = matches!(why, CableError::NotAccepted | CableError::NotTelevision(_));
            accepted.set(accepted.get() && !again);
            let failed = |text: &str, steps| tell(status(step.get(), StepState::Failed, Some(text), steps));
            match why.help() {
                _ if television => failed(&why.on_television(), &[]),
                Some(help) => failed(help.text, help.steps),
                None => failed(&why.to_string(), &[]),
            }
        }
    }
}

/// Anota si se enseñó la guía de una marca, hasta que todo termina bien. Los pasos que se dan antes de conectar nada
/// no son de ninguna.
fn remember(guided: &AtomicBool, status: &CableStatus) {
    let done = status.steps.iter().all(|(_, state)| *state == StepState::Done);
    if done || !status.guide.is_empty() && status.guide != Absent::NoData.help().steps {
        guided.store(!done, Ordering::Relaxed);
    }
}

/// Mientras dure, ningún otro programa puede usar el celular por adb: al volver lo suelta.
fn prepare(
    context: &CableContext,
    step: &Cell<CableStep>,
    accepted: &Cell<bool>,
    show: &dyn Fn(Option<Help>),
) -> Result<Report, CableError> {
    // El instalador deja adb y la app del celular junto a este programa.
    let exe = std::env::current_exe().unwrap_or_default();
    let folder = exe.parent().map(PathBuf::from).unwrap_or_default();
    let (cable, phone, role) = find(context, &folder.join("adb.exe"), accepted, show)?;

    let apk = folder.join("Slipcast.apk");
    let cancel = &*context.cancelled;
    let mut order = Order { serial: &phone.serial, apk: &apk, replace: false, role, cancel };
    loop {
        let door = ServiceDoor { context, news: None };
        let prepared = cable.prepare(&order, door, |progress| {
            step.set(match progress.step {
                Step::Find => CableStep::Find,
                Step::Install => CableStep::Install,
                Step::Grant => CableStep::Grant,
                Step::Pair => CableStep::Pair,
            });
            show(progress.hint.map(Help::from));
        });
        match prepared {
            // Borra los ajustes de la otra copia: solo si la persona lo acepta.
            Err(why @ CableError::SignatureMismatch) if !order.replace => {
                let why = if role == Role::Helper { why.on_television() } else { why.to_string() };
                let question = CableStatus {
                    confirm: Some(said("Borrar la otra copia", "Delete the other copy")),
                    accepted: accepted.get(),
                    ..status(CableStep::Install, StepState::Active, Some(&why), &[])
                };
                if !context.confirm(question) {
                    // La otra copia sigue como estaba.
                    step.set(CableStep::Find);
                    return Err(CableError::Cancelled);
                }
                order.replace = true;
            }
            prepared => return prepared,
        }
    }
}

/// Espera al celular que se conecte, o llega al televisor.
fn find(
    context: &CableContext,
    adb: &Path,
    accepted: &Cell<bool>,
    show: &dyn Fn(Option<Help>),
) -> Result<(Cable, Phone, Role), CableError> {
    let (data, cancel) = (journal::folder(), &*context.cancelled);
    let Target::Television { address, code } = &context.target else {
        let cable = Cable::open(adb, &data, cancel)?;
        let mut guide = None;
        loop {
            match cable.detect(cancel)? {
                Detection::One(Connected::Ready(phone)) => return Ok((cable, phone, Role::Phone)),
                other => show(waiting(&other, &mut guide)),
            }
            thread::sleep(Duration::from_secs(1));
        }
    };
    let tv = Television::parse(address, code.as_deref())?;
    let cable = Cable::open_by_network(adb, &data, cancel)?;
    let name = cable.accept(&tv, cancel)?;
    accepted.set(true);
    let phone = cable.reach(&tv, name.as_deref(), cancel)?;
    Ok((cable, phone, Role::Helper))
}

/// Qué hacer mientras no hay un celular listo. `guide`: lo que se le dice a quien acaba de desconectarlo. Hay quien lo
/// hace para seguir los pasos con comodidad, y no se le quitan de delante; al que ya los hizo no se le piden otra vez.
fn waiting(found: &Detection, guide: &mut Option<Help>) -> Option<Help> {
    let help = found.help();
    match found {
        Detection::None(Absent::NoData) => guide.or(help),
        Detection::None(Absent::DebuggingOff(_)) => {
            let steps = help.map_or(&[] as &[String], |help| help.steps);
            let text = Language::current().pick(
                "Haz esto en el celular y vuelve a conectarlo. Si algo no aparece, búscalo con la lupa de Ajustes:",
                "Do this on the phone and connect it again. If you can't find something, use the search in Settings:",
            );
            *guide = (!steps.is_empty()).then_some(Help { text, steps });
            help
        }
        _ => {
            let text = Language::current().pick(
                "Vuelve a conectar el celular con el cable USB y desbloquéalo.",
                "Connect the phone again with the USB cable and unlock it.",
            );
            *guide = Some(text.into());
            help
        }
    }
}

/// Los pasos anteriores a `current` ya están hechos y los siguientes esperan. `guide`: lo que hay que hacer en el
/// celular, si no cabe en `help`.
fn status(current: CableStep, state: StepState, help: Option<&str>, guide: &[String]) -> CableStatus {
    let all = [CableStep::Find, CableStep::Install, CableStep::Grant, CableStep::Pair];
    let mut reached = false;
    let steps = all.map(|step| {
        let before = !reached;
        reached |= step == current;
        let state = if step == current {
            state
        } else if before {
            StepState::Done
        } else {
            StepState::Pending
        };
        (step, state)
    });
    CableStatus {
        steps: steps.into(),
        help: help.map(Into::into),
        guide: guide.into(),
        finished: state != StepState::Active,
        ..Default::default()
    }
}

/// Cómo quedó un equipo que se pudo preparar, aunque le falte algo. `guided`: para llegar aquí se siguió la guía
/// de su marca.
fn outcome(report: &Report, television: bool, guided: bool) -> CableStatus {
    let checks = || report.checks.iter();
    let good = |pairing: bool| {
        checks().filter(|c| (c.item == Item::Pairing) == pairing).all(|c| c.problem.is_none())
    };
    let state = |good: bool| if good { StepState::Done } else { StepState::Failed };
    let (granted, paired) = (good(false), good(true));
    // Las guías son de los menús de un celular.
    let guide = if television { &[] } else { report.blocked() };
    let help = match (granted, paired) {
        (true, true) => farewell(report, guided && !television),
        _ if !guide.is_empty() && paired => Some(said(
            "Ya está unido a este PC, pero el celular no dejó dar los permisos. Haz esto en él:",
            "It's paired with this PC, but the phone didn't allow granting the permissions. Do this on it:",
        )),
        _ if !guide.is_empty() => Some(said(
            "El celular no dejó dar los permisos por cable. Haz esto en él:",
            "The phone didn't allow granting the permissions over the cable. Do this on it:",
        )),
        (_, true) if television => Some(said(
            "Ya está unido a este PC, pero falta algo que hay que hacer a mano en el televisor.",
            "It's paired with this PC, but something still has to be done by hand on the TV.",
        )),
        (_, true) => Some(said(
            "Ya está unido a este PC, pero falta algo que hay que hacer a mano en el celular.",
            "It's paired with this PC, but something still has to be done by hand on the phone.",
        )),
        _ => Some(said(
            "Esto es lo que falta. Arréglalo y repite.",
            "This is what's missing. Fix it and try again.",
        )),
    };
    // Lo que negó el celular ya lo explica su guía.
    let apart = checks().filter(|check| guide.is_empty() || !check.refused);
    let mut problems: Vec<String> = apart.filter_map(|check| check.problem.clone()).collect();
    if !(granted && paired) {
        problems.extend(report.limit.map(Into::into));
    }
    CableStatus {
        steps: vec![
            (CableStep::Find, StepState::Done),
            (CableStep::Install, StepState::Done),
            (CableStep::Grant, state(granted)),
            (CableStep::Pair, state(paired)),
        ],
        help,
        guide: guide.into(),
        problems,
        finished: true,
        ..Default::default()
    }
}

/// Lo que se dice al terminar bien, si hay algo más que lo de siempre.
fn farewell(report: &Report, guided: bool) -> Option<String> {
    let after = report.phone.brand.after().filter(|_| guided);
    let more: Vec<&str> = after.into_iter().chain(report.limit).collect();
    (!more.is_empty()).then(|| {
        let done = said("Ya puedes desconectar el cable.", "You can unplug the cable now.");
        format!("{done} {}", more.join(" "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;
    use mirror_cable::{Brand, Check};
    use std::thread;

    #[test]
    fn cada_paso_deja_hechos_los_anteriores() {
        use StepState::*;
        let states = |status: CableStatus| status.steps.iter().map(|(_, state)| *state).collect::<Vec<_>>();
        let grant = status(CableStep::Grant, Active, Some("Mira el celular."), &[]);
        assert_eq!((grant.help.as_deref(), grant.finished), (Some("Mira el celular."), false));
        assert_eq!(states(grant), [Done, Done, Active, Pending]);
        assert_eq!(states(status(CableStep::Find, Failed, None, &[])), [Failed, Pending, Pending, Pending]);
        assert!(status(CableStep::Pair, Failed, None, &[]).finished);
    }

    /// Cómo quedó un celular de esa marca. Los permisos que faltan, con «!» delante si los negó el celular.
    fn report<const N: usize>(brand: &str, missing: [&str; N], pairing: Option<&str>) -> Report {
        let grant = |text: &str| Check {
            item: Item::Capture,
            problem: Some(text.trim_start_matches('!').into()),
            refused: text.starts_with('!'),
        };
        let fine = Check { item: Item::Battery, problem: None, refused: false };
        let paired = Check { item: Item::Pairing, problem: pairing.map(Into::into), refused: false };
        let phone = Phone {
            serial: "ZY22".into(),
            model: "uno".into(),
            android: "14".into(),
            sdk: 34,
            brand: Brand::named(brand).unwrap_or_default(),
        };
        let checks = missing.map(grant).into_iter().chain([fine, paired]).collect();
        Report { phone, app_version: "0.4.0".into(), checks, limit: None }
    }

    #[test]
    fn el_final_distingue_lo_que_falta() {
        let all = |report: Report| {
            let done = outcome(&report, false, false);
            assert!(done.finished && done.guide.is_empty());
            (done.steps[2].1, done.steps[3].1, done.help.is_some(), done.problems)
        };
        use StepState::*;
        assert_eq!(all(report("motorola", [], None)), (Done, Done, false, vec![]));
        assert_eq!(all(report("samsung", ["batería"], None)), (Failed, Done, true, vec!["batería".into()]));
        assert_eq!(all(report("vivo", [], Some("sin red"))), (Done, Failed, true, vec!["sin red".into()]));
        // En un Motorola, cada cosa que negó se sigue contando por separado.
        assert_eq!(all(report("motorola", ["!uno", "!dos"], None)).3, ["uno", "dos"]);
    }

    #[test]
    fn lo_que_nego_el_celular_se_explica_una_sola_vez() {
        let xiaomi = report("xiaomi", ["!captura", "!manejar", "batería"], None);
        let done = outcome(&xiaomi, false, false);
        assert_eq!(done.guide, xiaomi.blocked());
        assert_eq!(done.guide.len(), 2);
        assert_eq!(done.problems, ["batería"], "lo que falta por otra causa sigue ahí");
        assert_eq!(
            done.help.as_deref(),
            Some("Ya está unido a este PC, pero el celular no dejó dar los permisos. Haz esto en él:")
        );
        let apart = outcome(&report("oppo", ["!captura"], Some("sin red")), false, false);
        assert_eq!(
            apart.help.as_deref(),
            Some("El celular no dejó dar los permisos por cable. Haz esto en él:")
        );
        assert_eq!(apart.problems, ["sin red"]);
    }

    /// A quien tuvo que apagar una protección se le dice que ya puede encenderla. A los demás no les suena de nada.
    #[test]
    fn al_terminar_se_dice_que_dejar_como_estaba() {
        let help = |report: &Report, guided| outcome(report, false, guided).help;
        let samsung = report("samsung", [], None);
        assert_eq!(help(&samsung, false), None);
        assert_eq!(
            help(&samsung, true).as_deref(),
            Some("Ya puedes desconectar el cable. Si apagaste el Bloqueador automático, ya puedes encenderlo otra vez. Para actualizar Slipcast habrá que volver a apagarlo.")
        );
        // Si su marca no dice nada, o todavía falta algo, vale lo de siempre.
        assert_eq!(help(&report("vivo", [], None), true), None);
        assert!(!help(&report("samsung", ["batería"], None), true).unwrap().contains("Bloqueador"));
    }

    /// No es un fallo: lo encendió la persona. Se le dice y no se le pide nada.
    #[test]
    fn con_la_proteccion_avanzada_queda_listo_y_se_dice_lo_que_no_hara() {
        let limited = |missing: Option<&str>| {
            let report = match missing {
                Some(text) => report("google", [text], None),
                None => report("google", [], None),
            };
            outcome(&Report { limit: Some("No podrás manejarlo."), ..report }, false, false)
        };
        let done = limited(None);
        assert_eq!(done.help.as_deref(), Some("Ya puedes desconectar el cable. No podrás manejarlo."));
        assert!(done.problems.is_empty() && done.steps.iter().all(|(_, state)| *state == StepState::Done));
        assert_eq!(limited(Some("batería")).problems, ["batería", "No podrás manejarlo."]);
    }

    /// La guía sale en un intento, y muchas veces se termina en otro.
    #[test]
    fn se_acuerda_de_la_guia_de_un_intento_al_siguiente() {
        let guided = AtomicBool::new(false);
        let step = |guide: &[String]| status(CableStep::Find, StepState::Active, Some("…"), guide);
        remember(&guided, &step(&[]));
        remember(&guided, &step(Absent::NoData.help().steps));
        assert!(!guided.load(Ordering::Relaxed), "lo que se dice a todos no es de su marca");
        remember(&guided, &step(&["Abre Ajustes.".into()]));
        remember(&guided, &step(&[]));
        assert!(guided.load(Ordering::Relaxed), "ver otra cosa después no la borra");
        // Mientras falte algo, sigue pendiente.
        remember(&guided, &outcome(&report("samsung", ["batería"], None), false, true));
        assert!(guided.load(Ordering::Relaxed));
        remember(&guided, &outcome(&report("samsung", [], None), false, true));
        assert!(!guided.load(Ordering::Relaxed), "ya se dijo");
    }

    /// Hay quien lo desconecta para seguir los pasos con comodidad: no se le quitan de delante.
    #[test]
    fn la_guia_sigue_a_la_vista_aunque_se_desconecte_el_celular() {
        let brand = |name| Brand::named(name).unwrap();
        let off = |name| Detection::None(Absent::DebuggingOff(brand(name)));
        let gone = Detection::None(Absent::NoData);
        let mut guide = None;
        let usual = waiting(&gone, &mut guide).unwrap();
        assert_eq!(Some(usual), gone.help(), "todavía no se ha visto ninguno");
        let steps = waiting(&off("samsung"), &mut guide).unwrap().steps;
        for _ in 0..3 {
            let help = waiting(&gone, &mut guide).unwrap();
            assert_eq!(help.steps, steps);
            assert_ne!(help.steps, usual.steps);
            assert!(help.text.contains("vuelve a conectarlo"), "ya no está conectado: {}", help.text);
        }
        // Lo que venga después manda, también si es otro celular.
        let asks = Detection::One(Connected::Unauthorized { serial: "ZY22".into() });
        assert!(waiting(&asks, &mut guide).unwrap().text.contains("«Permitir»"));
        let again = waiting(&gone, &mut guide).unwrap();
        assert!(
            again.text.starts_with("Vuelve a conectar") && again.steps.is_empty(),
            "la depuración ya la activó"
        );
        // Un Motorola, como siempre.
        waiting(&off("samsung"), &mut guide);
        waiting(&off("motorola"), &mut guide);
        assert_eq!(waiting(&gone, &mut guide), Some(usual));
    }

    /// Un televisor de esas marcas no lleva sus menús.
    #[test]
    fn a_un_televisor_no_se_le_dan_guias_de_celular() {
        let done = outcome(&report("xiaomi", ["!red"], None), true, true);
        assert!(done.guide.is_empty() && done.help.unwrap().contains("televisor"));
        assert_eq!(done.problems, ["red"]);
        assert_eq!(outcome(&report("samsung", [], None), true, true).help, None);
    }

    /// La página ya lo comprueba, pero aquí es donde se usa.
    #[test]
    fn lo_mal_copiado_del_televisor_no_llega_a_adb() {
        let told = |address: &str, code: Option<&str>| {
            let (reports, shown) = unbounded();
            let context = CableContext {
                target: Target::Television { address: address.into(), code: code.map(Into::into) },
                report: Box::new(move |status| drop(reports.send(status))),
                join: Box::new(|| unbounded().1),
                halfway: Box::new(|| {}),
                confirmed: unbounded().1,
                cancelled: Arc::default(),
            };
            run(&context);
            let last = shown.try_iter().last().unwrap();
            assert_eq!(last.steps[0], (CableStep::Find, StepState::Failed));
            assert!(last.finished);
            (last.help.unwrap(), last.accepted)
        };
        let (help, accepted) = told("8.8.8.8:37205", Some("482924"));
        assert!(help.contains("dirección completa") && !accepted, "{help}");
        assert_eq!(told("192.168.1.86:37205", Some("48292")).0, "El código tiene seis números.");
        assert!(told("192.168.1.86", None).1, "sin código es porque ya lo aceptó: basta con corregirla");
    }

    /// Solo eso impide empezar. Lo demás puede cambiar mientras se prepara, y se dirá al final.
    #[test]
    fn en_una_cuenta_corriente_no_se_toca_el_celular() {
        let last = |heard: Option<Joining>| {
            let (reports, shown) = unbounded();
            let join = move || {
                let (service, news) = unbounded();
                heard.iter().for_each(|what| service.send(what.clone()).unwrap());
                news
            };
            // Con una dirección mal copiada, lo que viene después se nota sin llegar a adb.
            let target = Target::Television { address: "8.8.8.8:37205".into(), code: Some("482924".into()) };
            let report = Box::new(move |status| drop(reports.send(status)));
            run(&CableContext { target, report, ..context(join) });
            let last = shown.try_iter().last().unwrap();
            assert_eq!(last.steps[0], (CableStep::Find, StepState::Failed));
            assert!(last.finished && last.problems.is_empty());
            last.help.unwrap()
        };
        let why = PairingProblem::NotAdmin;
        assert_eq!(last(Some(Joining::Refused(why))), why.to_string());
        let invited = Joining::Invited("SLIPCAST1:X".into());
        for other in [None, Some(invited), Some(Joining::Refused(PairingProblem::Expired))] {
            assert!(last(other.clone()).contains("dirección completa"), "{other:?}");
        }
    }

    fn context(join: impl Fn() -> Receiver<Joining> + Send + 'static) -> CableContext {
        CableContext {
            target: Target::Phone,
            report: Box::new(|_| {}),
            join: Box::new(join),
            halfway: Box::new(|| {}),
            confirmed: unbounded().1,
            cancelled: Arc::default(),
        }
    }

    #[test]
    fn el_trabajo_oye_como_acaba_la_union() {
        let (service, news) = unbounded();
        let context = context(move || news.clone());
        let mut door = ServiceDoor { context: &context, news: None };
        service.send(Joining::Invited("SLIPCAST1:X".into())).unwrap();
        assert_eq!(door.invite().as_deref(), Ok("SLIPCAST1:X"));
        let short = Duration::from_millis(20);
        assert_eq!(door.news(short), None);
        service.send(Joining::Asking).unwrap();
        service.send(Joining::Invited("SLIPCAST1:Y".into())).unwrap();
        assert_eq!(door.news(short), Some(News::Asking));
        assert_eq!(door.news(short), None);
        service.send(Joining::Refused(PairingProblem::Declined)).unwrap();
        assert_eq!(door.news(short), Some(News::Refused(PairingProblem::Declined.to_string())));
        service.send(Joining::Joined).unwrap();
        assert_eq!(door.news(short), Some(News::Joined));
    }

    #[test]
    fn si_el_servicio_se_va_no_se_le_espera() {
        let context = context(|| unbounded().1);
        let start = std::time::Instant::now();
        assert!(ServiceDoor { context: &context, news: None }.invite().is_err());
        let mut door = ServiceDoor { context: &context, news: Some(unbounded().1) };
        let Some(News::Refused(why)) = door.news(Duration::from_secs(5)) else { panic!() };
        assert!(why.contains("servicio de Slipcast"), "{why}");
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    }

    #[test]
    fn la_pregunta_espera_su_propia_respuesta() {
        let (reports, shown) = unbounded();
        let (answer, confirmed) = unbounded();
        let cancelled = Arc::new(AtomicBool::new(false));
        let context = CableContext {
            target: Target::Phone,
            report: Box::new(move |status| drop(reports.send(status))),
            join: Box::new(|| unbounded().1),
            halfway: Box::new(|| {}),
            confirmed,
            cancelled: cancelled.clone(),
        };
        let question = CableStatus { confirm: Some("Borrar la otra copia".into()), ..Default::default() };
        // De una pregunta anterior: no vale para esta.
        answer.send(()).unwrap();
        let asking = thread::spawn(move || {
            let first = context.confirm(question.clone());
            (first, context.confirm(question))
        });
        assert!(shown.recv_timeout(Duration::from_secs(5)).unwrap().confirm.is_some());
        assert!(shown.recv_timeout(Duration::from_millis(250)).is_err(), "contestó sola");
        answer.send(()).unwrap();
        shown.recv_timeout(Duration::from_secs(5)).unwrap();
        cancelled.store(true, Ordering::Relaxed);
        assert_eq!(asking.join().unwrap(), (true, false), "irse es decir que no");
    }
}
