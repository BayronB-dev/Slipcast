//! El servicio de Windows: quien lo arranca, lo para y le avisa de que el equipo se
//! duerme, se apaga o cambia de usuario.
//!
//! Qué hace Windows si se cae depende de si esta versión está a prueba: lo dice `mirror-setup` cuando el servicio
//! recoge lo que quedara de un cambio, a los pocos segundos de arrancar ([`super::updates`]).

use super::consent::Consent;
use super::landing::Landing;
use super::updater::Kit;
use super::{development, run, start_endpoint, store::Store, supervisor::Launch, ui::Trust};
use super::{Notice, Options, APK, LOGS, VERSION};
use crate::journal;
use crate::win::{raise_process_priority, restrict_dll_search};
use anyhow::Context;
use crossbeam_channel::{bounded, unbounded, Sender};
use mirror_proto::ipc::UI_PIPE;
use mirror_proto::signal::FarewellReason;
use mirror_proto::PC_PORT;
use mirror_setup::names::{APP_EXE, SERVICE as NAME};
use mirror_setup::system::System;
use mirror_setup::Windows;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_service::service::*;
use windows_service::service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle};
use windows_service::{define_windows_service, service_dispatcher};

/// Windows da unos dos segundos antes de dormir.
const SUSPEND_WAIT: Duration = Duration::from_millis(1700);
/// Cerrar el agente y la conexión, con margen.
const STOP_WAIT: Duration = Duration::from_secs(8);

define_windows_service!(ffi_main, service_main);

/// Solo funciona si lo arranca Windows.
pub fn start() -> windows_service::Result<()> {
    service_dispatcher::start(NAME, ffi_main)
}

/// `C:\ProgramData\Slipcast`
pub fn data_folder() -> PathBuf {
    let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(base).join(NAME)
}

fn service_main(_args: Vec<OsString>) {
    restrict_dll_search();
    raise_process_priority();
    let data = data_folder();
    // Quien pueda escribir ahí manda en el PC, y abrirla es fácil: al Explorador le basta con que un administrador
    // pulse Continuar para dejar entrar a todos sus programas. Se cierra antes de creer nada de lo que tiene dentro.
    let closed = Windows::new().and_then(|windows| windows.prepare_data_dir());
    // Antes que el registro, que está dentro.
    let opened =
        closed.and_then(|()| Store::open(&data, true)).context("no se pudo abrir la carpeta de datos");
    let logs = data.join(LOGS);
    journal::start(Some(&logs), "servicio", false);
    // Antes de mirar si algo falló: que arrancó hay que contarlo también si se va a cerrar ahora mismo.
    let updates = Kit::installed(VERSION)
        .inspect_err(|error| log::error!("este servicio no podrá cambiar de versión: {error}"))
        .ok();
    if let Err(error) = opened.and_then(|_| serve(data, logs, updates)) {
        log::error!("el servicio terminó: {error:#}");
        journal::finish();
        // Sin decir que se detuvo: así Windows lo cuenta como un fallo y lo reinicia.
        std::process::exit(1);
    }
}

fn serve(data: PathBuf, logs: PathBuf, updates: Option<Kit>) -> anyhow::Result<()> {
    let (notify, notices) = unbounded();
    let status = service_control_handler::register(NAME, move |control| heed(control, &notify))?;
    let accepted = ServiceControlAccept::STOP
        | ServiceControlAccept::PRESHUTDOWN
        | ServiceControlAccept::POWER_EVENT
        | ServiceControlAccept::SESSION_CHANGE;
    tell(status, ServiceState::Running, accepted, Duration::ZERO)?;

    let options = installed(std::env::current_exe()?, data, &logs, updates);
    // Mientras se despide y cierra, Windows tiene que saber que no está colgado.
    let (relay, relayed) = unbounded();
    std::thread::Builder::new().name("avisos".into()).spawn(move || {
        for notice in notices {
            if let Notice::Stop(_) = notice {
                let _ = tell(status, ServiceState::StopPending, ServiceControlAccept::empty(), STOP_WAIT);
            }
            if relay.send(notice).is_err() {
                return;
            }
        }
    })?;
    run(options, &relayed, start_endpoint)?;
    tell(status, ServiceState::Stopped, ServiceControlAccept::empty(), Duration::ZERO)?;
    Ok(())
}

/// Todo de verdad: al contrario que en la consola, aquí nada se anota ni se contesta solo.
fn installed(exe: PathBuf, data: PathBuf, logs: &Path, updates: Option<Kit>) -> Options {
    let development = development::read(&data);
    let updates = updates.map(|kit| Kit { forced: development.downloads.clone(), ..kit });
    let args = ["agente", "--entrada-real", "--portapapeles-real", "--energia-real", "--registro"];
    let args = args.map(String::from).into_iter().chain([logs.to_string_lossy().into_owned()]);
    let args = args.chain(development.agent_args.iter().cloned()).collect();
    Options {
        data,
        closed_data: true,
        port: PC_PORT,
        loopback_only: false,
        ui_pipe: UI_PIPE.into(),
        trust: Trust::App(exe.with_file_name(APP_EXE)),
        app: exe.with_file_name(APK),
        agent: Launch { exe, args, privileged: true },
        real_power: true,
        consent: Consent::Windows,
        development,
        version: VERSION.into(),
        landing: Landing::Person,
        updates,
    }
}

fn tell(
    status: ServiceStatusHandle,
    state: ServiceState,
    accepted: ServiceControlAccept,
    wait: Duration,
) -> windows_service::Result<()> {
    status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepted,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: wait,
        process_id: None,
    })
}

/// Corre en un hilo de Windows, que espera la respuesta.
fn heed(control: ServiceControl, notify: &Sender<Notice>) -> ServiceControlHandlerResult {
    match control {
        ServiceControl::Interrogate => {}
        ServiceControl::Stop => _ = notify.send(Notice::Stop(FarewellReason::ServiceStop)),
        // Llega antes que a los demás servicios: la red todavía funciona.
        ServiceControl::Preshutdown => _ = notify.send(Notice::Stop(FarewellReason::Shutdown)),
        ServiceControl::PowerEvent(PowerEventParam::Suspend) => {
            let (done, gone) = bounded::<()>(0);
            if notify.send(Notice::Suspending(done)).is_ok() {
                // Se desconecta cuando la despedida salió. Después, el equipo se duerme.
                let _ = gone.recv_timeout(SUSPEND_WAIT);
            }
        }
        ServiceControl::PowerEvent(PowerEventParam::ResumeAutomatic) => _ = notify.send(Notice::Awake),
        ServiceControl::PowerEvent(PowerEventParam::PowerStatusChange) => _ = notify.send(Notice::Mains),
        ServiceControl::PowerEvent(_) => {}
        // El supervisor mira la sesión cada segundo; aquí basta con aceptarlo.
        ServiceControl::SessionChange(_) => {}
        _ => return ServiceControlHandlerResult::NotImplemented,
    }
    ServiceControlHandlerResult::NoError
}

#[cfg(test)]
mod tests {
    use super::super::store::tests::Folder;
    use super::super::updater::Machine;
    use super::*;
    use mirror_setup::names::Paths;
    use mirror_setup::state::State;
    use std::io;
    use std::sync::Arc;
    use std::time::Instant;

    fn heard(control: ServiceControl) -> Option<Notice> {
        let (notify, notices) = unbounded();
        assert!(matches!(heed(control, &notify), ServiceControlHandlerResult::NoError));
        notices.try_recv().ok()
    }

    #[test]
    fn cada_aviso_de_windows_se_traduce() {
        let stop = heard(ServiceControl::Stop);
        assert!(matches!(stop, Some(Notice::Stop(FarewellReason::ServiceStop))));
        let shutdown = heard(ServiceControl::Preshutdown);
        assert!(matches!(shutdown, Some(Notice::Stop(FarewellReason::Shutdown))));
        let awake = heard(ServiceControl::PowerEvent(PowerEventParam::ResumeAutomatic));
        assert!(matches!(awake, Some(Notice::Awake)));
        let mains = heard(ServiceControl::PowerEvent(PowerEventParam::PowerStatusChange));
        assert!(matches!(mains, Some(Notice::Mains)));
        assert!(heard(ServiceControl::Interrogate).is_none());
    }

    /// Windows duerme el equipo en cuanto se le contesta.
    #[test]
    fn al_suspender_se_espera_a_la_despedida_pero_no_para_siempre() {
        let (notify, notices) = unbounded();
        let suspend = || ServiceControl::PowerEvent(PowerEventParam::Suspend);
        let worker = std::thread::spawn(move || {
            let Ok(Notice::Suspending(done)) = notices.recv() else { panic!() };
            std::thread::sleep(Duration::from_millis(150));
            drop(done);
            // La segunda vez nadie contesta.
            notices.recv()
        });
        let start = Instant::now();
        heed(suspend(), &notify);
        assert!((150..1000).contains(&start.elapsed().as_millis()), "{:?}", start.elapsed());
        let start = Instant::now();
        heed(suspend(), &notify);
        assert!((1000..2000).contains(&start.elapsed().as_millis()), "{:?}", start.elapsed());
        drop(worker);
    }

    /// Con una respuesta puesta de antemano, como en la consola, cualquiera con el código entraría sin que
    /// nadie lo supiera; y con otra confianza, cualquier programa del usuario abriría la puerta.
    #[test]
    fn el_servicio_instalado_pregunta_a_la_persona_y_solo_atiende_a_la_app() {
        let folder = Path::new(r"C:\Program Files\Slipcast");
        let exe = folder.join("slipcast-host.exe");
        let options = installed(exe, data_folder(), Path::new("registro"), None);
        assert!(matches!(options.consent, Consent::Windows));
        assert!(matches!(options.trust, Trust::App(app) if app == folder.join("Slipcast.exe")));
        assert!(options.closed_data && options.real_power && !options.loopback_only);
        assert!(options.agent.privileged && options.port == PC_PORT && options.ui_pipe == UI_PIPE);
        assert_eq!(options.app, folder.join("Slipcast.apk"), "la que se instaló con él");
        assert!(matches!(options.landing, Landing::Person));
    }

    /// Así se ensaya un cambio de versión en este PC, sin publicar nada.
    #[test]
    fn desarrollo_json_dice_de_donde_se_bajan_las_versiones() {
        struct Nobody;
        impl Machine for Nobody {
            fn system(&self) -> io::Result<Box<dyn System>> {
                unreachable!()
            }
            fn run(&self, _: &Path, _: &[String]) -> io::Result<u32> {
                unreachable!()
            }
            fn open(&self, _: u32, _: &Path, _: &[String]) -> io::Result<()> {
                unreachable!()
            }
        }
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        let forced = || {
            let paths = Paths {
                program: PathBuf::new(),
                data: folder.0.clone(),
                shortcut: PathBuf::new(),
                desktop: PathBuf::new(),
            };
            let kit = Kit {
                machine: Arc::new(Nobody),
                paths,
                keys: Vec::new(),
                base: Some("https://descargas.ejemplo.app".into()),
                forced: None,
                state: State::default(),
            };
            let options = installed("x.exe".into(), folder.0.clone(), Path::new("registro"), Some(kit));
            options.updates.unwrap().forced
        };
        assert_eq!(forced(), None);
        std::fs::write(folder.0.join("desarrollo.json"), r#"{"descargas":"http://127.0.0.1:8797"}"#).unwrap();
        assert_eq!(forced().as_deref(), Some("http://127.0.0.1:8797"));
    }

    #[test]
    fn los_datos_van_donde_los_prepara_el_instalador() {
        assert!(data_folder().ends_with(r"ProgramData\Slipcast"));
    }
}
