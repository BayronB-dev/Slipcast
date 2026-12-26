//! De la 0.4.0 a la 0.5.0 con todo lo que puede salir mal. Lo que hace el servicio en marcha lo hace aquí
//! [`Fake`], con las mismas funciones que él.

use super::super::tests::{
    assert_same, each_operation, installed, open_app, package, run_install, snapshot, text, without_desktop,
};
use super::*;
use crate::fake::{Fake, State as World, Trap, BROKEN, SILENT};
use crate::state::Seen;

const OLD: &str = "0.4.0";
const NEW: &str = "0.5.0";

/// La versión nueva: la que funciona, la que se cae al arrancar y la que arranca, pero perdió algo.
fn hosts() -> [(&'static str, Vec<u8>); 3] {
    let host = format!("host {NEW}").into_bytes();
    [
        ("buena", host.clone()),
        ("se cae", [&host[..], b" ", BROKEN].concat()),
        ("muda", [&host[..], b" ", SILENT].concat()),
    ]
}

fn good() -> Vec<u8> {
    hosts()[0].1.clone()
}

fn devices(fake: &Fake) -> PathBuf {
    fake.paths().data.join("dispositivos")
}

/// Con dispositivos unidos y cosas anotadas, que no se pueden perder pase lo que pase.
fn ready() -> Fake {
    let fake = installed(OLD);
    let noted = State { seen: Seen { series: 12, ..Seen::default() }, ..State::default() };
    write_state(&fake, &noted);
    fake.state.borrow_mut().files.insert(devices(&fake), b"moto g60".into());
    fake
}

fn write_state(fake: &Fake, state: &State) {
    let bytes = serde_json::to_vec(state).unwrap();
    fake.state.borrow_mut().files.insert(fake.paths().state(), bytes);
}

/// Lo que deja hecho el servicio antes de encargar el cambio a la versión nueva.
fn prepare(fake: &Fake, version: &str, host: &[u8]) {
    let from = text(fake, entry("DisplayVersion"));
    let change = Change { from, to: version.into(), id: "este-pc".into(), peers: 1, ..Change::default() };
    write_state(fake, &State { change: Some(change), ..fake.recall() });
    let mut s = fake.state.borrow_mut();
    s.files.insert(fake.paths().package(), b"paquete".into());
    s.files.insert(fake.paths().helper(), host.into());
    s.installer = fake.paths().helper();
}

fn run_update(fake: &Fake, version: &str, host: &[u8]) -> Result<(), Failure> {
    prepare(fake, version, host);
    let result = update(fake, &Package::open(&package(version, host)).unwrap(), &mut |_| {});
    // El programa que hizo el cambio termina, y desde entonces se puede borrar.
    fake.state.borrow_mut().installer = r"D:\Descargas\Slipcast-Instalador.exe".into();
    result
}

fn updated(host: &[u8]) -> Fake {
    let fake = ready();
    run_update(&fake, NEW, host).unwrap();
    fake.settle_in();
    fake
}

/// Hay una versión entera y es la que está en marcha, Windows dice lo mismo, no se perdió nada y no sobra nada.
/// Devuelve cuál es.
fn healthy(fake: &Fake, context: &str) -> String {
    let world = snapshot(fake);
    let paths = fake.paths();
    let running = fake.running_version().unwrap_or_else(|| panic!("{context}: sin servicio"));
    let version = String::from_utf8(running).unwrap().split(' ').nth(1).unwrap().to_owned();
    let inside = |dir: &Path| world.files.keys().filter(|file| is_inside(dir, file)).count();
    assert_eq!(inside(&paths.program), 5, "{context}: faltan archivos");
    let app = &world.files[&paths.app()];
    assert!(app.starts_with(format!("app {version}").as_bytes()), "{context}: mezcla de versiones");
    assert_eq!(world.service.unwrap().command, paths.service_command(), "{context}: el servicio");
    assert_eq!(text(fake, entry("DisplayVersion")), version, "{context}: lo que dice Windows");
    assert_eq!(world.rules, [Rule::ours(paths)], "{context}: el firewall");
    assert!(world.shortcuts.contains_key(&paths.shortcut), "{context}");
    assert_eq!(world.files[&devices(fake)], b"moto g60", "{context}: los dispositivos");
    assert_eq!(world.files[&paths.data.join("identidad")], b"clave nueva", "{context}: la identidad");

    let state = fake.recall();
    assert_eq!(state.seen.series, 12, "{context}: lo que se recordaba");
    let trial = state.change.as_ref().is_some_and(|change| change.trial && change.to == version);
    assert_eq!(trial, state.change.is_some(), "{context}: {:?}", state.change);
    assert_eq!(inside(&paths.previous()), if trial { 5 } else { 0 }, "{context}: la anterior");
    let expected = if trial { OnFailure::GoBack } else { OnFailure::Restart };
    assert_eq!(world.on_failure, expected, "{context}: si se cae");
    assert_eq!(world.dirs.len(), if trial { 3 } else { 2 }, "{context}: {:?}", world.dirs);
    assert_eq!(inside(&paths.change()), 0, "{context}: restos del cambio");
    version
}

fn outcome(fake: &Fake) -> (String, How) {
    let outcome = fake.recall().outcome.expect("no quedó dicho cómo acabó");
    (outcome.version, outcome.how)
}

fn put_back(fake: &Fake, world: &World) {
    *fake.state.borrow_mut() = world.clone();
}

#[test]
fn se_pone_y_queda_a_prueba() {
    let fake = ready();
    open_app(&fake);
    run_update(&fake, NEW, &good()).unwrap();
    assert!(snapshot(&fake).processes.is_empty(), "cierra la app en todas las sesiones");
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), NEW);
    assert_eq!(outcome(&fake), (NEW.into(), How::Installed));
    let change = fake.recall().change.unwrap();
    assert_eq!((change.from.as_str(), change.id.as_str(), change.starts.len()), (OLD, "este-pc", 1));
    // Vuelve en las sesiones donde estaba, y solo la app.
    let app = fake.paths().app();
    assert_eq!(snapshot(&fake).processes, [(1, app.clone()), (3, app)]);
    assert!(fake.recall().reopen.is_empty());
}

/// La 0.4.0 no lo ponía, y se actualiza sola: nadie va a volver a abrir el instalador.
#[test]
fn el_acceso_directo_del_escritorio_llega_tambien_al_actualizarse_sola() {
    let fake = ready();
    let desktop = fake.paths().desktop.clone();
    let old = without_desktop(&fake, snapshot(&fake));
    put_back(&fake, &old);
    run_update(&fake, NEW, &hosts()[1].1).unwrap_err();
    assert!(!fake.exists(&desktop), "si vuelve la de antes, se va con la nueva");
    put_back(&fake, &old);
    run_update(&fake, NEW, &good()).unwrap();
    assert!(fake.exists(&desktop));
}

#[test]
fn al_terminar_la_prueba_se_borra_la_anterior() {
    let fake = updated(&good());
    fake.state.borrow_mut().files.insert(fake.paths().kept_data(), b"copia".into());
    fake.settle().unwrap();
    assert_eq!(healthy(&fake, ""), NEW);
    assert_eq!(fake.recall().change, None);
    assert!(!fake.exists(&fake.paths().kept_data()));
    for _ in 0..5 {
        fake.crash();
    }
    assert_eq!(fake.running_version().unwrap(), good(), "ya no hay a dónde volver, y Windows insiste");
}

#[test]
fn si_no_funciona_vuelve_la_de_antes_y_no_se_ofrece_otra_vez() {
    for (name, host) in &hosts()[1..] {
        let fake = ready();
        open_app(&fake);
        let failure = run_update(&fake, NEW, host).unwrap_err();
        assert_eq!(failure.aftermath, Aftermath::Kept, "{name}");
        fake.settle_in();
        assert_eq!(healthy(&fake, name), OLD);
        assert_eq!(outcome(&fake), (NEW.into(), How::Undone), "{name}");
        assert_eq!(fake.recall().rejected, [NEW], "{name}");
        assert_eq!(snapshot(&fake).processes.len(), 2, "{name}: la bandeja vuelve igual");
    }
}

/// La nueva no funciona y, al deshacerlo, tampoco sale otra cosa: un antivirus no suelta su carpeta, y quizá por eso no
/// arrancaba. No puede quedarse la que no sirve, ni un servicio apuntando a donde ya no hay nada.
#[test]
fn si_ademas_falla_algo_al_deshacer_vuelve_igual_la_de_antes() {
    for (name, host) in &hosts()[1..] {
        for trap in [Trap::Before, Trap::After] {
            for n in each_operation() {
                let fake = ready();
                prepare(&fake, NEW, host);
                fake.set_trap(trap(n));
                let result = update(&fake, &Package::open(&package(NEW, host)).unwrap(), &mut |_| {});
                let context = format!("{name}, {:?}: {result:?}", trap(n));
                if fake.operations() <= n {
                    assert!(n >= 60, "la prueba no recorre el cambio: {n}");
                    break;
                }
                fake.state.borrow_mut().installer = PathBuf::new();
                fake.set_trap(Trap::None);
                // Ve que no está y la abre, justo desde la carpeta que hay que mover.
                open_app(&fake);
                fake.let_the_rescue_work();
                assert!(fake.running_version().is_some(), "{context}: sin servicio");
                fake.settle_in();
                assert_eq!(healthy(&fake, &context), OLD);
                let app = fake.paths().app();
                let trays = snapshot(&fake).processes.into_iter().filter(|(_, exe)| *exe == app).count();
                assert_eq!(trays, 2, "{context}: la bandeja vuelve");
            }
        }
    }
}

#[test]
fn si_falla_cualquier_paso_sigue_la_de_antes_y_queda_dicho() {
    for trap in [Trap::Before, Trap::After] {
        for n in each_operation() {
            let fake = ready();
            prepare(&fake, NEW, &good());
            let bytes = package(NEW, &good());
            fake.set_trap(trap(n));
            let result = update(&fake, &Package::open(&bytes).unwrap(), &mut |_| {});
            let context = format!("{:?}: {result:?}", trap(n));
            if fake.operations() <= n {
                assert!(n >= 50, "la prueba no recorre el cambio: {n}");
                break;
            }
            fake.state.borrow_mut().installer = PathBuf::new();
            fake.set_trap(Trap::None);
            assert!(fake.running_version().is_some(), "{context}");
            fake.settle_in();
            let version = healthy(&fake, &context);
            assert_eq!(version, if result.is_ok() { NEW } else { OLD }, "{context}");
            assert_eq!(outcome(&fake).1 == How::Installed, result.is_ok(), "{context}");
            // Diagnóstico lo lee después, en el idioma de cada ventana.
            let told = fake.recall().outcome.unwrap();
            assert_eq!(told.detail.is_some(), result.is_err(), "{context}");
            assert_eq!(told.detail_en.is_some(), result.is_err(), "{context}");
            assert!(result.is_ok() || told.detail != told.detail_en, "{context}: {:?}", told.detail_en);
            // Un tropiezo antes de probarla no la descarta.
            let tried = outcome(&fake).1 == How::Undone;
            assert_eq!(fake.recall().rejected.is_empty(), !tried, "{context}");
        }
    }
}

/// Recorre el cambio de la 0.4.0 a la 0.5.0 cortando la luz en cada operación.
fn each_cut(host: &[u8], visit: impl FnMut(&Fake, usize)) -> usize {
    each_cut_from(ready, NEW, host, visit)
}

fn each_cut_from(
    ready: impl Fn() -> Fake,
    version: &str,
    host: &[u8],
    mut visit: impl FnMut(&Fake, usize),
) -> usize {
    for n in each_operation() {
        let fake = ready();
        prepare(&fake, version, host);
        let bytes = package(version, host);
        fake.set_trap(Trap::PowerOff(n));
        let result = update(&fake, &Package::open(&bytes).unwrap(), &mut |_| {});
        if fake.operations() <= n {
            return n;
        }
        drop(result);
        fake.state.borrow_mut().installer = PathBuf::new();
        visit(&fake, n);
    }
    unreachable!()
}

#[test]
fn tras_un_corte_de_luz_arranca_sola_una_version_que_funciona() {
    for (name, host) in hosts() {
        let mut seen = std::collections::BTreeMap::<String, u32>::new();
        let cuts = each_cut(&host, |fake, n| {
            fake.reboot();
            let context = format!("{name}, corte en {n}");
            let version = healthy(fake, &context);
            assert!(name == "buena" || version == OLD, "{context}: se quedó la que no funciona");
            let (_, how) = outcome(fake);
            assert_eq!(how == How::Installed, version == NEW, "{context}: {how:?}");
            *seen.entry(version).or_default() += 1;
        });
        assert!(cuts >= 50, "la prueba no recorre el cambio: {cuts}");
        println!("{name}: {seen:?}");
        assert_eq!(seen.contains_key(NEW), name == "buena");
    }
}

/// Quien pulsa Actualizar y enseguida apaga el PC no puede quedarse sin esa versión para siempre: el servicio nuevo se
/// detuvo porque se lo pidió Windows.
#[test]
fn apagar_el_pc_a_mitad_no_es_culpa_de_la_version_nueva() {
    for (name, host) in hosts() {
        let mut seen = std::collections::BTreeMap::<String, u32>::new();
        // Windows puede tardar más o menos en llevarse por delante a quien hace el cambio.
        for more in [1, 2, 4, 8, 1000] {
            for n in each_operation() {
                let fake = ready();
                prepare(&fake, NEW, &host);
                fake.set_trap(Trap::ShutDown(n, n + more));
                drop(update(&fake, &Package::open(&package(NEW, &host)).unwrap(), &mut |_| {}));
                if fake.operations() <= n {
                    assert!(n >= 50, "la prueba no recorre el cambio: {n}");
                    break;
                }
                fake.state.borrow_mut().installer = PathBuf::new();
                fake.reboot();
                let context = format!("{name}, se apaga en {n} y se acaba {more} después");
                let version = healthy(&fake, &context);
                assert!(name == "buena" || version == OLD, "{context}: se quedó la que no funciona");
                if name == "buena" {
                    assert!(fake.recall().rejected.is_empty(), "{context}: se descarta sin haber fallado");
                }
                *seen.entry(version).or_default() += 1;
            }
        }
        println!("{name}: {seen:?}");
        assert_eq!(seen.contains_key(NEW), name == "buena");
    }
}

/// Corta la luz otra vez en cada operación del arranque que sigue al primer corte. La segunda puede dejar una
/// carpeta a medio borrar, con su programa o sin él.
fn each_second_cut(fake: &Fake, mut visit: impl FnMut(&Fake, usize)) {
    let halfway = snapshot(fake);
    for host_goes_first in [true, false] {
        fake.host_goes_first.set(host_goes_first);
        for m in each_operation() {
            put_back(fake, &halfway);
            fake.set_trap(Trap::PowerOff(m));
            fake.boot();
            let over = fake.operations() <= m;
            fake.reboot();
            visit(fake, m);
            if over {
                break;
            }
        }
    }
}

/// La luz puede volver a irse mientras se arregla el primer corte.
#[test]
fn dos_cortes_seguidos_tampoco_la_dejan_sin_slipcast() {
    for (name, host) in hosts() {
        let mut pairs = 0;
        each_cut(&host, |fake, n| {
            each_second_cut(fake, |fake, m| {
                let context = format!("{name}, cortes en {n} y {m}");
                let version = healthy(fake, &context);
                assert!(name == "buena" || version == OLD, "{context}: se quedó la que no funciona");
                pairs += 1;
            });
        });
        println!("{name}: {pairs} parejas de cortes");
    }
}

/// Lo mismo si la que se cambia estaba todavía a prueba: se vuelve a ella, no a la de antes.
#[test]
fn dos_cortes_al_cambiar_una_que_estaba_a_prueba_tampoco() {
    let mut seen = std::collections::BTreeMap::<String, u32>::new();
    let cuts = each_cut_from(
        || updated(&good()),
        "0.5.1",
        b"host 0.5.1",
        |fake, n| {
            each_second_cut(fake, |fake, m| {
                let version = healthy(fake, &format!("cortes en {n} y {m}"));
                *seen.entry(version).or_default() += 1;
            });
        },
    );
    println!("{cuts} cortes: {seen:?}");
    assert_eq!(seen.into_keys().collect::<Vec<_>>(), [NEW, "0.5.1"]);
}

/// Y además puede fallar cualquier cosa mientras se arregla, por ejemplo porque un antivirus retiene un archivo.
#[test]
fn si_algo_falla_al_arreglar_un_corte_se_vuelve_a_intentar() {
    for (name, host) in hosts() {
        each_cut(&host, |fake, n| {
            let halfway = snapshot(fake);
            for trap in [Trap::Before, Trap::After] {
                for m in each_operation() {
                    put_back(fake, &halfway);
                    fake.set_trap(trap(m));
                    fake.boot();
                    let over = fake.operations() <= m;
                    let context = format!("{name}, corte en {n}, {:?}", trap(m));
                    assert!(fake.running_version().is_some(), "{context}: sin servicio");
                    fake.set_trap(Trap::None);
                    fake.settle_in();
                    let version = healthy(fake, &context);
                    assert!(name == "buena" || version == OLD, "{context}: se quedó la que no funciona");
                    if over {
                        break;
                    }
                }
            }
        });
    }
}

/// A los pocos segundos de una caída Windows vuelve a arrancar lo que tenga apuntado, aunque alguien lo esté
/// cambiando: la versión que falla, la que vuelve o el rescate.
#[test]
fn que_windows_insista_mientras_se_deshace_no_estorba() {
    let [_, (_, broken), _] = hosts();
    for n in each_operation() {
        let fake = ready();
        prepare(&fake, NEW, &broken);
        fake.set_trap(Trap::None);
        fake.late_restart.set(Some(n));
        let result = update(&fake, &Package::open(&package(NEW, &broken)).unwrap(), &mut |_| {});
        assert!(result.is_err());
        if fake.operations() <= n {
            assert!(n >= 60, "la prueba no recorre el cambio: {n}");
            break;
        }
        fake.state.borrow_mut().installer = PathBuf::new();
        fake.let_the_rescue_work();
        assert!(fake.running_version().is_some(), "en {n}: sin servicio");
        fake.settle_in();
        assert_eq!(healthy(&fake, &format!("en {n}")), OLD);
    }
}

/// Un resto que no se deja borrar no puede impedir lo demás: ya se irá otro día.
#[test]
fn un_resto_retenido_no_estorba() {
    let fake = ready();
    open_app(&fake);
    run_update(&fake, NEW, &good()).unwrap();
    fake.state.borrow_mut().held = Some(fake.paths().package());
    fake.settle_in();
    assert_eq!(snapshot(&fake).processes.len(), 2, "la bandeja vuelve");
    assert_eq!(snapshot(&fake).on_failure, OnFailure::GoBack);
    fake.state.borrow_mut().held = None;
    fake.reboot();
    assert_eq!(healthy(&fake, ""), NEW);
}

#[test]
fn si_se_cae_una_y_otra_vez_vuelve_la_anterior() {
    let fake = updated(&good());
    fake.wait_minutes(300);
    open_app(&fake);
    let falls = (1..10).find(|_| {
        fake.crash();
        fake.running_version().unwrap() != good()
    });
    assert_eq!(falls, Some(4), "tres arranques seguidos y una caída más: el primero de todos fue hace horas");
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), OLD);
    assert_eq!(outcome(&fake), (NEW.into(), How::Undone));
    assert_eq!(fake.recall().rejected, [NEW]);
    assert_eq!(snapshot(&fake).processes.len(), 2, "la bandeja vuelve en cada sesión");
}

/// Una caída de vez en cuando le pasa a cualquiera.
#[test]
fn si_se_cae_de_tarde_en_tarde_se_queda() {
    let fake = updated(&good());
    for _ in 0..20 {
        fake.crash();
        fake.crash();
        fake.settle_in();
        fake.wait_minutes(15);
    }
    assert_eq!(healthy(&fake, ""), NEW);
}

/// Windows cuenta juntas las caídas de las dos versiones, y el rescate también termina con un fallo.
#[test]
fn una_version_buena_no_se_quita_por_las_caidas_de_la_anterior() {
    for before in 0..10 {
        let fake = ready();
        run_update(&fake, NEW, &good()).unwrap();
        fake.state.borrow_mut().failures = before;
        fake.crash();
        fake.settle_in();
        assert_eq!(healthy(&fake, &format!("con {before} caídas ya contadas")), NEW);
    }
}

/// Llamado sin motivo, por ejemplo a mano, solo se asegura de que haya servicio.
#[test]
fn volver_sin_motivo_no_cambia_nada() {
    let call = |fake: &Fake, version: &str| {
        let now_ms = fake.state.borrow().now_ms;
        go_back(fake, version, now_ms, &mut |_| {}).unwrap();
    };
    let fake = updated(&good());
    let before = snapshot(&fake);
    call(&fake, OLD);
    assert_eq!(snapshot(&fake), before, "el servicio está en marcha y nadie dijo que fallara");
    fake.state.borrow_mut().service.as_mut().unwrap().running = false;
    call(&fake, OLD);
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), NEW);

    // Ni aunque falle de verdad, si quien vuelve no es la que se guardó.
    let mut state = fake.recall();
    state.change.as_mut().unwrap().failed = true;
    write_state(&fake, &state);
    call(&fake, "0.3.0");
    assert_eq!(fake.running_version().unwrap(), good());
}

#[test]
fn si_su_agente_falla_lo_dice_el_servicio_y_vuelve_la_anterior() {
    let fake = updated(&good());
    let mut state = fake.recall();
    state.change.as_mut().unwrap().failed = true;
    write_state(&fake, &state);
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), OLD);
    let outcome = fake.recall().outcome.unwrap();
    let told = (outcome.detail.as_deref(), outcome.detail_en.as_deref());
    assert_eq!(told, (Some("su agente se cerraba una y otra vez"), Some("its agent kept closing")));
}

/// Un PC con la nueva a prueba, justo antes de que alguien llame a la anterior: Windows, porque se cayó tres
/// veces, o el propio servicio, que sigue en marcha, porque su agente falla.
fn about_to_go_back(agent: bool) -> (Fake, World) {
    let fake = updated(&good());
    let mut state = fake.recall();
    let now_ms = fake.state.borrow().now_ms;
    let change = state.change.as_mut().unwrap();
    if agent {
        change.failed = true;
    } else {
        change.starts = vec![now_ms; 3];
    }
    write_state(&fake, &state);
    {
        let mut s = fake.state.borrow_mut();
        s.service.as_mut().unwrap().running = agent;
        s.failures = if agent { 0 } else { 3 };
        s.installer = fake.paths().previous_host();
    }
    let world = snapshot(&fake);
    (fake, world)
}

fn go_back_now(fake: &Fake) -> Result<(), Failure> {
    let now_ms = fake.state.borrow().now_ms;
    let result = go_back(fake, OLD, now_ms, &mut |_| {});
    fake.state.borrow_mut().installer = PathBuf::new();
    result
}

/// Corta la luz en cada operación de `work`, y otra vez en cada una de las del arranque siguiente.
fn each_two_cuts(
    fake: &Fake,
    before: &World,
    work: impl Fn(&Fake),
    visit: impl Fn(&Fake, &str),
) -> (usize, usize) {
    let mut pairs = 0;
    for n in each_operation() {
        put_back(fake, before);
        fake.set_trap(Trap::PowerOff(n));
        work(fake);
        if fake.operations() <= n {
            return (n, pairs);
        }
        each_second_cut(fake, |fake, m| {
            visit(fake, &format!("cortes en {n} y {m}"));
            pairs += 1;
        });
    }
    unreachable!()
}

#[test]
fn dos_cortes_mientras_vuelve_atras_tampoco_la_dejan_sin_slipcast() {
    for agent in [false, true] {
        let (fake, before) = about_to_go_back(agent);
        let work = |fake: &Fake| drop(go_back_now(fake));
        let (cuts, pairs) = each_two_cuts(&fake, &before, work, |fake, context| {
            if healthy(fake, context) == OLD {
                assert_eq!(outcome(fake), (NEW.into(), How::Undone), "{context}");
                assert_eq!(fake.recall().rejected, [NEW], "{context}");
            } else {
                assert!(!agent, "{context}: el servicio sabe que su agente falla y tiene que insistir");
            }
        });
        assert!(cuts >= 30, "la prueba no recorre la vuelta atrás: {cuts}");
        println!("al volver atrás, {cuts} cortes y {pairs} parejas");
    }
}

/// También mientras el servicio recoge, o da por buena la versión.
#[test]
fn dos_cortes_mientras_el_servicio_recoge_no_estropean_nada() {
    let fake = ready();
    run_update(&fake, NEW, &good()).unwrap();
    let before = snapshot(&fake);
    let on_trial = |fake: &Fake, context: &str| {
        assert_eq!(healthy(fake, context), NEW);
        assert!(fake.recall().change.is_some(), "{context}: sigue a prueba");
    };
    let (cuts, pairs) = each_two_cuts(&fake, &before, Fake::settle_in, on_trial);
    println!("al recoger, {cuts} cortes y {pairs} parejas");
    fake.set_trap(Trap::None);
    put_back(&fake, &before);
    fake.settle_in();
    let before = snapshot(&fake);
    let kept = |fake: &Fake, context: &str| assert_eq!(healthy(fake, context), NEW);
    let (cuts, pairs) = each_two_cuts(&fake, &before, |fake| drop(fake.settle()), kept);
    println!("al darla por buena, {cuts} cortes y {pairs} parejas");
}

#[test]
fn si_falla_cualquier_paso_al_volver_atras_queda_una_en_marcha() {
    for agent in [false, true] {
        let (fake, before) = about_to_go_back(agent);
        for trap in [Trap::Before, Trap::After] {
            for n in each_operation() {
                put_back(&fake, &before);
                fake.set_trap(trap(n));
                let result = go_back_now(&fake);
                if fake.operations() <= n {
                    break;
                }
                fake.set_trap(Trap::None);
                let context = format!("{:?}: {result:?}", trap(n));
                // Windows ya gastó la caída en llamar a `volver`: si se quedara parado, nadie lo arrancaría.
                assert!(fake.running_version().is_some(), "{context}: sin servicio");
                fake.settle_in();
                let version = healthy(&fake, &context);
                assert!(result.is_err() || version == OLD, "{context}");
            }
        }
    }
}

/// Algo retiene una carpeta y no hay forma de volver. Con el mismo motivo anotado, el servicio lo intentaría otra
/// vez cada vez que arrancara: se pararía y arrancaría sin fin.
#[test]
fn si_no_se_puede_volver_hacen_falta_motivos_nuevos() {
    let fake = updated(&good());
    let blame_agent = || {
        let mut state = fake.recall();
        state.change.as_mut().unwrap().failed = true;
        write_state(&fake, &state);
    };
    let stuck = fake.paths().staging().join("retenido");
    fake.state.borrow_mut().files.insert(stuck.clone(), b"x".into());
    fake.state.borrow_mut().held = Some(stuck);
    open_app(&fake);
    blame_agent();
    fake.settle_in();
    assert_eq!(fake.running_version().unwrap(), good(), "no pudo, y sigue la que había");
    let change = fake.recall().change.unwrap();
    assert!(change.trial && !change.failed && change.starts.len() == 1, "{change:?}");
    assert!(fake.recall().rejected.is_empty());
    fake.settle_in();
    assert_eq!(snapshot(&fake).processes.len(), 2, "la bandeja vuelve igual");

    fake.state.borrow_mut().held = None;
    blame_agent();
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), OLD);
}

/// Lo que decía `estado.json` se perdió. Sin él no hay versión a prueba: se queda la que haya puesta.
#[test]
fn sin_estado_no_se_vuelve_atras_ni_se_queda_esperando() {
    let broken: [fn(&Fake); 4] = [
        |fake| drop(fake.state.borrow_mut().files.remove(&fake.paths().state())),
        |fake| drop(fake.state.borrow_mut().files.insert(fake.paths().state(), b"{\"change\":".into())),
        |fake| drop(fake.state.borrow_mut().files.insert(fake.paths().state(), vec![0; 300])),
        // De otro cambio, ya viejo.
        |fake| {
            let change =
                Change { from: "0.2.0".into(), to: "0.3.0".into(), trial: true, ..Change::default() };
            write_state(fake, &State { change: Some(change), ..fake.recall() });
        },
    ];
    for (n, spoil) in broken.into_iter().enumerate() {
        let fake = updated(&good());
        spoil(&fake);
        for _ in 0..4 {
            fake.crash();
            assert_eq!(fake.running_version().unwrap(), good(), "{n}");
        }
        fake.settle_in();
        write_state(&fake, &State { seen: Seen { series: 12, ..Seen::default() }, ..fake.recall() });
        assert_eq!(healthy(&fake, &format!("daño {n}")), NEW, "se da por buena y no quedan restos");
    }
}

/// Se perdió a mitad del cambio, además de la luz: las carpetas bastan para saber qué hacer.
#[test]
fn un_corte_sin_estado_tambien_se_arregla() {
    for (name, host) in hosts() {
        for damage in [None, Some(b"basura".to_vec())] {
            each_cut(&host, |fake, n| {
                let state = fake.paths().state();
                match &damage {
                    Some(bytes) => drop(fake.state.borrow_mut().files.insert(state, bytes.clone())),
                    None => drop(fake.state.borrow_mut().files.remove(&state)),
                }
                fake.reboot();
                let context = format!("{name}, corte en {n}, sin estado");
                write_state(fake, &State { seen: Seen { series: 12, ..Seen::default() }, ..fake.recall() });
                // Si además la nueva no funciona y ya estaba puesta, no hay quien lo sepa: tres fallos a la vez.
                if name == "buena" || fake.running_version().is_some() {
                    healthy(fake, &context);
                }
            });
        }
    }
}

/// El programa que hace el cambio puede no encontrar lo que anotó el servicio.
#[test]
fn sin_nada_anotado_se_puede_cambiar_igual() {
    let fake = ready();
    prepare(&fake, NEW, &good());
    write_state(&fake, &State { seen: Seen { series: 12, ..Seen::default() }, ..State::default() });
    update(&fake, &Package::open(&package(NEW, &good())).unwrap(), &mut |_| {}).unwrap();
    fake.state.borrow_mut().installer = PathBuf::new();
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), NEW);
    let change = fake.recall().change.unwrap();
    assert_eq!((change.from.as_str(), change.to.as_str()), (OLD, NEW), "sabe a cuál volver");
}

/// Un antivirus puede llevarse solo su programa.
#[test]
fn una_carpeta_a_medio_borrar_no_es_una_version_guardada() {
    let fake = updated(&good());
    fake.state.borrow_mut().files.remove(&fake.paths().previous_host());
    fake.reboot();
    assert_eq!(healthy(&fake, ""), NEW, "la prueba termina: no hay a dónde volver");
    for _ in 0..4 {
        fake.crash();
        assert!(fake.running_version().is_some(), "Windows no llama a quien no está");
    }

    // Y a mitad de un cambio, si algo se la llevó, más vale la nueva que media versión.
    each_cut(&good(), |fake, n| {
        let previous = fake.paths().previous_host();
        let taken = fake.state.borrow_mut().files.remove(&previous).is_some();
        fake.reboot();
        assert!(healthy(fake, &format!("corte en {n}")) == NEW || !taken, "corte en {n}");
    });
}

#[test]
fn se_puede_poner_otra_mientras_una_esta_a_prueba() {
    let fake = updated(&good());
    run_update(&fake, "0.5.1", b"host 0.5.1").unwrap();
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), "0.5.1");
    assert_eq!(fake.recall().change.unwrap().from, NEW, "se vuelve a la que había, no a la de antes");
    for _ in 0..4 {
        fake.crash();
    }
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), NEW);
}

/// La persona está delante: no hay nada que probar.
#[test]
fn instalar_a_mano_termina_la_prueba() {
    let fake = updated(&good());
    run_install(&fake, "0.6.0", b"host 0.6.0").unwrap();
    fake.settle_in();
    assert_eq!(healthy(&fake, ""), "0.6.0");
    assert_eq!((fake.recall().change, fake.recall().outcome), (None, None));

    let clean = snapshot(&Fake::default());
    let fake = updated(&good());
    uninstall(&fake, false, &mut |_| {}).unwrap();
    assert_same(&snapshot(&fake), &clean, "quitarla a mitad de la prueba no deja nada");
}

#[test]
fn saltarse_varias_versiones_es_lo_mismo_que_ir_una_a_una() {
    let end = |versions: &[&str]| {
        let fake = ready();
        for version in versions {
            run_update(&fake, version, format!("host {version}").as_bytes()).unwrap();
            fake.settle().unwrap();
        }
        assert_eq!(healthy(&fake, ""), "0.9.0");
        snapshot(&fake)
    };
    assert_same(&end(&["0.9.0"]), &end(&["0.5.0", "0.6.0", "0.9.0"]), "");
}

#[test]
fn no_se_actualiza_lo_que_no_esta_ni_hacia_atras() {
    let fake = Fake::default();
    let bytes = package(NEW, &good());
    let failure = update(&fake, &Package::open(&bytes).unwrap(), &mut |_| {}).unwrap_err();
    assert!(matches!(failure.error, SetupError::Incomplete(_)), "{failure:?}");
    assert_eq!(snapshot(&fake), snapshot(&Fake::default()));
    let fake = installed("0.6.0");
    let failure = update(&fake, &Package::open(&bytes).unwrap(), &mut |_| {}).unwrap_err();
    assert!(matches!(failure.error, SetupError::Newer(_)), "{failure:?}");
    assert_eq!(fake.running_version().unwrap(), b"host 0.6.0");
}
