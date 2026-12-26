//! Cambiar de versión sin nadie delante, y volver a la anterior si la nueva no funciona.
//!
//! La versión anterior se queda al lado mientras la nueva está a prueba. Que lo está lo dice solo
//! [`crate::state`], y lo anota quien hace el cambio **antes** de arrancarla por primera vez: así, aunque se
//! vaya la luz en ese momento, lo que venga después sabe a qué atenerse.
//!
//! | Qué pasa | Quién lo arregla |
//! |---|---|
//! | La nueva no arranca, o no dice que está bien | [`update`], que lo deshace todo |
//! | Se va la luz con las carpetas a medias | [`rescue`], que Windows arranca en lugar del servicio |
//! | Al deshacer, algo no suelta una carpeta | [`rescue`] también, en cuanto la suelte |
//! | Se va la luz, o apagan el PC, antes de saber si la nueva está bien | ella misma, en [`tidy`] |
//! | La nueva se cae una y otra vez, o su agente | [`go_back`], que la llama Windows o el servicio |

use super::*;
use crate::state::{Change, Outcome};
use std::time::Duration;
use windows::Win32::Foundation::ERROR_SHUTDOWN_IN_PROGRESS;

#[cfg(test)]
mod tests;

/// Lo que se anota cuando un cambio se quedó a medias.
const CUT: Said = ("se cortó a la mitad", "it was cut short");
pub(super) const NOT_STARTED: Said =
    ("El servicio de Slipcast no arrancó", "The Slipcast service didn't start");
/// Lo que se espera a que la versión recién puesta diga que está bien, sin nadie delante y con la anterior
/// parada.
const PATIENCE: Duration = Duration::from_secs(60);
/// Y cuando lo comprueba ella misma, después de un corte. Aquí no hay prisa, y un PC lento recién encendido
/// puede tardar en tenerlo todo listo.
const PATIENCE_AT_BOOT: Duration = Duration::from_secs(180);

/// Pone la versión del paquete en lugar de la instalada. Vuelve cuando la nueva ya dijo que está bien, o cuando
/// la de antes funciona otra vez. La anterior se queda al lado hasta que termine la prueba.
pub fn update(sys: &dyn System, package: &Package, report: Report) -> Result<(), Failure> {
    let paths = sys.paths();
    let to = package.version();
    let result = attempt(sys, |undo| {
        const WHAT: Said =
            ("No se pudo poner a prueba la versión nueva", "The new version couldn't be put on trial");
        if !sys.exists(&paths.host()) {
            return Err(SetupError::Incomplete(paths.host()));
        }
        let from = match read(sys, VERSION)? {
            Some(Data::Text(version)) => version,
            _ => String::new(),
        };
        put(sys, undo, package, report, |state, trays| {
            // Lo anotó el servicio antes de encargar el cambio. Si se perdió, se sigue sin con qué comparar.
            let noted = state.change.take().filter(|change| change.to == to && !change.trial);
            state.change = noted.or_else(|| Some(Change { from, to: to.into(), ..Change::default() }));
            state.reopen_in(trays);
        })?;
        let mut state = sys.recall();
        let mut change = state.change.take().unwrap_or_default();
        change.trial = true;
        state.change = Some(change.clone());
        let (version, how) = (to.to_owned(), How::Installed);
        state.outcome = Some(Outcome { version, how, detail: None, told: false, detail_en: None });
        sys.remember(&state).during(WHAT)?;
        let mut prove = || {
            // Antes de arrancarla. Si se cae a la primera, Windows espera un momento, y aquí se nota mucho antes.
            protect(sys).during(WHAT)?;
            start(sys, undo, report)?;
            sys.await_life(&change, PATIENCE).during((
                "La versión nueva no dijo que estuviera bien",
                "The new version never said it was working",
            ))
        };
        match prove() {
            // Como si se fuera la luz: la nueva se queda, y al volver se comprueba ella misma.
            Err(error) if is_shutdown(&error) => {
                log::warn!("Windows se está apagando: la versión nueva se comprobará cuando vuelva");
                Ok(())
            }
            proven => proven.and_then(|()| sign(sys, undo, to, Some(package.build()))),
        }
    });
    leave_one_running(sys, result)?;
    report(Progress { step: Step::Starting, percent: 100 });
    Ok(())
}

/// Si algo falló también al deshacer, el servicio pudo quedarse parado, y para Windows no se cayó: si nadie lo arranca
/// ahora, parado se queda.
fn leave_one_running(sys: &dyn System, result: Result<Turn, Failure>) -> Result<(), Failure> {
    if result.is_err() {
        let _ = attempt(sys, |_| resume(sys).during(NOT_STARTED));
    }
    result.map(drop)
}

/// Windows se está apagando y ya no arranca ningún servicio: que el nuevo no esté en marcha no dice nada de él.
fn is_shutdown(error: &SetupError) -> bool {
    let code = Some(ERROR_SHUTDOWN_IN_PROGRESS.0 as i32);
    matches!(error, SetupError::Windows { source, .. } if source.raw_os_error() == code)
}

/// Vuelve a la versión anterior si la que está a prueba falla. La cumple la propia anterior, `version`, desde
/// su carpeta. Windows la llama a la tercera caída, pero su cuenta incluye las de otras versiones: solo vuelve
/// si lo dice también [`crate::state`]. Pase lo que pase, deja una en marcha.
pub fn go_back(sys: &dyn System, version: &str, now_ms: u64, report: Report) -> Result<(), Failure> {
    leave_one_running(sys, try_back(sys, version, now_ms, report))
}

fn try_back(sys: &dyn System, version: &str, now_ms: u64, report: Report) -> Result<Turn, Failure> {
    let paths = sys.paths();
    attempt(sys, |undo| {
        const WHAT: Said =
            ("No se pudo volver a la versión anterior", "Slipcast couldn't go back to the previous version");
        let state = sys.recall();
        let failing = |change: &&Change| change.from == version && change.failing(now_ms);
        let failing = state.change.as_ref().filter(failing).filter(|_| sys.exists(&paths.previous_host()));
        let Some(change) = failing else {
            log::info!("no hay motivos para volver a la versión anterior");
            return resume(sys).during(NOT_STARTED);
        };
        let (es, en) = if change.failed {
            ("su agente se cerraba una y otra vez", "its agent kept closing")
        } else {
            ("se caía una y otra vez", "it kept crashing")
        };
        log::warn!("la {} {es}: vuelve la {version}", change.to);
        let mut after = state.clone();
        after.reopen_in(shut_down(sys, undo, report, 5)?);
        stand_by(sys, undo, &paths.previous_host())?;
        // Si no se puede, la nueva sigue a prueba, pero hacen falta motivos nuevos: con los mismos, el servicio lo
        // intentaría otra vez cada vez que arrancara, y se pararía sin fin.
        let mut again = after.clone();
        again.change.iter_mut().for_each(|change| (change.failed, change.starts) = (false, Vec::new()));
        undo.push("recordar que está a prueba", move |s| s.remember(&again));
        after.give_up(How::Undone, &both(es, en));
        // Sin sitio en el disco también hay que volver: ya lo anotará la que vuelve.
        if let Err(error) = sys.remember(&after) {
            log::error!("no se pudo anotar que vuelve la anterior: {error}");
        }
        sys.remove(&paths.staging()).during(WHAT)?;
        shift(sys, undo, &paths.program, &paths.staging(), "volver a poner la versión nueva").during(WHAT)?;
        shift(sys, undo, &paths.previous(), &paths.program, "apartar la versión anterior").during(WHAT)?;
        configure(sys, undo, report)?;
        start(sys, undo, report)?;
        protect(sys).during(WHAT)?;
        sign(sys, undo, version, None)
    })
}

/// Se fue la luz a mitad de un cambio. La arranca Windows en lugar del servicio, desde fuera de su carpeta. Deja
/// puesta la última versión que se sabe que funciona y devuelve el servicio a su sitio; después, quien la llama
/// tiene que terminar con un fallo, para que Windows arranque el de verdad.
pub fn rescue(sys: &dyn System) -> Result<(), Failure> {
    // Antes incluso de pedir el turno: al detener el servicio dejó de estar activado, y sin esto Windows no
    // arrancaría el de verdad ni lo volvería a intentar si algo de aquí falla.
    let armed = sys.on_failure(OnFailure::Restart);
    let result = attempt(sys, |_| {
        const WHAT: Said =
            ("No se pudo recuperar la versión anterior", "The previous version couldn't be recovered");
        let trays = restore(sys, true).during(WHAT)?;
        let before = sys.recall();
        let mut state = before.clone();
        give_up_cut(&mut state);
        state.reopen_in(trays);
        if state != before {
            // Que vuelva el servicio importa más que anotarlo.
            if let Err(error) = sys.remember(&state) {
                log::error!("no se pudo anotar que el cambio se cortó: {error}");
            }
        }
        sys.put_service(&sys.paths().service_command()).during(WHAT)
    });
    if let Err(error) = armed.or_else(|_| sys.on_failure(OnFailure::Restart)) {
        log::error!("Windows no va a volver a arrancar el servicio hasta que se reinicie el PC: {error}");
    }
    result.map(drop)
}

/// Lo primero que hace el servicio al arrancar, antes de nada que pueda fallar: si es la versión que está a
/// prueba, lo cuenta. Devuelve lo que se recuerda, que desde aquí lleva él.
pub fn started(sys: &dyn System, version: &str, now_ms: u64) -> State {
    let mut state = sys.recall();
    if let Some(change) = state.change.as_mut().filter(|change| change.trial && change.to == version) {
        change.started(now_ms);
        if let Err(error) = sys.remember(&state) {
            log::error!("no se pudo anotar que arrancó la versión a prueba: {error}");
        }
    }
    state
}

/// Termina lo que haya quedado de un cambio de versión, borra lo que sobra y le dice a Windows qué hacer si el
/// servicio se cae. La llama el servicio cuando lleva unos segundos en marcha, y otra vez cuando termina un
/// programa que él lanzó para cambiarlo; falla con [`SetupError::Busy`] mientras alguien siga cambiando algo.
///
/// Si nadie llegó a comprobar esta versión, la comprueba aquí, y eso puede tardar tres minutos: va en su propio
/// hilo, sin depender de que lo demás funcione. Mientras tanto, el servicio no guarda nada por su cuenta. Devuelve
/// lo que se recuerda; si vuelve con `change.failed`, hay que lanzar a la anterior con `volver`.
pub fn tidy(sys: &dyn System, version: &str) -> Result<State, Failure> {
    finish(sys, version, false)
}

/// La versión que estaba a prueba se ganó el sitio: se borra la anterior.
pub fn settle(sys: &dyn System, version: &str) -> Result<State, Failure> {
    finish(sys, version, true)
}

fn finish(sys: &dyn System, version: &str, proven: bool) -> Result<State, Failure> {
    const WHAT: Said =
        ("No se pudo terminar el cambio de versión", "The version change couldn't be finished");
    let paths = sys.paths();
    let mut state = State::default();
    let _turn = attempt(sys, |undo| {
        state = sys.recall();
        let before = state.clone();
        let mine = state.change.as_ref().is_some_and(|change| change.trial && change.to == version);
        if !mine {
            // No llegó a ponerse, o ya volvió la de antes, y no quedó anotado.
            give_up_cut(&mut state);
        } else if proven || !sys.exists(&paths.previous_host()) {
            state.change = None;
        }
        let command = sys.service().during(WHAT)?.map(|service| service.command);
        let right = command.is_none_or(|command| command == paths.service_command());
        if !right || read(sys, VERSION)? != Some(Data::Text(version.into())) {
            if let Some(change) = &mut state.change {
                if let Err(why) = sys.await_life(change, PATIENCE_AT_BOOT) {
                    log::error!("la versión que está a prueba no dice que esté bien: {why}");
                    change.failed = true;
                    return sys.remember(&state).during(WHAT);
                }
            }
            if !right {
                sys.put_service(&paths.service_command()).during(WHAT)?;
            }
            sign(sys, undo, version, None)?;
        }
        if state != before {
            sys.remember(&state).during(WHAT)?;
        }
        protect(sys).during(WHAT)?;
        // Lo que algo retenga se irá otro día: no puede impedir lo demás.
        if let Err(error) = clear(sys, state.change.is_some()) {
            log::warn!("quedan restos de otra versión: {error}");
        }
        Ok(())
    })?;
    Ok(state)
}

/// Da por perdido un cambio que se quedó a medias, si lo hay. La culpa no es de la versión, salvo que ya se
/// estuviera volviendo atrás.
fn give_up_cut(state: &mut State) {
    let Some(change) = &state.change else { return };
    let how = if change.was_failing() { How::Undone } else { How::NotStarted };
    let (es, en) = CUT;
    state.give_up(how, &both(es, en));
}
