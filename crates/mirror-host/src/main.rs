//! El lado Windows de Slipcast. Ver `USAGE`.

use anyhow::{bail, Context};
use crossbeam_channel::{unbounded, Sender};
use mirror_host::agent::process;
use mirror_host::agent::video::{trial, Sabotage, VideoOptions};
use mirror_host::ipc;
use mirror_host::service::consent::{Answer, Consent};
use mirror_host::service::supervisor::Launch;
use mirror_host::service::{erase, run, scm, start_endpoint, Notice, Options};
use mirror_host::{journal, win};
use mirror_proto::ipc::{UiEvent, UiRequest, Via, UI_PIPE};
use mirror_proto::session::Codec;
use mirror_proto::signal::FarewellReason;
use mirror_proto::PC_PORT;
use mirror_setup::commands;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use windows::core::BOOL;
use windows::Win32::System::Console::SetConsoleCtrlHandler;

const USAGE: &str = "\
slipcast-host servicio            lo arranca Windows
slipcast-host agente              lo arranca el servicio
slipcast-host consola --datos <carpeta> [--puerto N] [--local]
                                  lo mismo que el servicio, sin privilegios, para desarrollo. Lo que
                                  envíen los celulares queda en la carpeta «recibidos» de esos datos
    --local                       solo dentro de este equipo (127.0.0.1)
    --interfaz <tubería>          otro nombre para la tubería de la interfaz
    --entrada-real                mueve de verdad el ratón y el teclado; sin esto, solo se anota
    --portapapeles-real           comparte de verdad el portapapeles; sin esto, solo se anota
    --sintetico                   transmite un texto que se desplaza en lugar del escritorio
    --al-unir <si|no|callar|nadie|corriente|preguntar>
                                  qué contestar cuando un celular quiere unirse. Siempre lo mismo, y «no»
                                  si no se dice nada; o «preguntar», con el aviso de Windows de verdad.
                                  «corriente» hace de una cuenta que no es de administrador
    --codificador <nvenc|tarjeta|windows>
                                  codifica solo por ahí
    --grafica warp                como un PC sin tarjeta gráfica útil
    --romper <vía>:<cuadros>[:colgado]
                                  ese codificador falla, o deja de contestar, tras esos cuadros
slipcast-host emparejar [--cable] [--interfaz <tubería>]
                                  abre la pantalla de unir y escribe cada código. El número que enseñe un
                                  celular cercano se escribe aquí
    --cable                       da una invitación para entregarla por adb
slipcast-host prueba ...          prueba los codificadores de este PC. La lanza el servicio
slipcast-host borrar-nube --datos <carpeta>
                                  que el punto de encuentro olvide a este PC. Lo pide el desinstalador
slipcast-host actualizar --paquete <ruta> --huella <sha256>
                                  pone la versión de ese paquete. La lanza el servicio de la anterior
slipcast-host volver              vuelve a poner la versión anterior. La lanza Windows si la nueva se cae
                                  una y otra vez
slipcast-host rescate             termina un cambio de versión que cortó un apagón. Lo arranca Windows
slipcast-host version";

fn main() -> anyhow::Result<ExitCode> {
    let result = obey();
    journal::finish();
    result
}

/// Aquí solo se reparte: cada orden la cumple su parte. `version`, `actualizar`, `volver` y `rescate` no
/// pueden cambiar de nombre, de argumentos ni de cómo terminan, porque las usa otra versión de Slipcast.
fn obey() -> anyhow::Result<ExitCode> {
    let mut args = Args(std::env::args().skip(1).collect());
    let order = if args.0.is_empty() { String::new() } else { args.0.remove(0) };
    match order.as_str() {
        "servicio" => {
            args.finish()?;
            scm::start().context("el servicio solo lo puede arrancar Windows; para probar, usa «consola»")?;
        }
        "agente" => agent(args)?,
        "consola" => console(args)?,
        "emparejar" => pair(args)?,
        "prueba" => trial::run(args.0)?,
        "borrar-nube" => {
            let data = PathBuf::from(args.value("--datos")?.context("falta --datos <carpeta>")?);
            args.finish()?;
            erase::run(&data)?;
        }
        "actualizar" => {
            let package = PathBuf::from(args.value("--paquete")?.context("falta --paquete <ruta>")?);
            let digest = args.value("--huella")?.context("falta --huella <sha256>")?;
            let digest = digest_from(&digest).context("--huella son 64 cifras hexadecimales")?;
            args.finish()?;
            return Ok(change(|| commands::update(&package, digest)));
        }
        "volver" => {
            args.finish()?;
            return Ok(change(commands::go_back));
        }
        "rescate" => {
            args.finish()?;
            return Ok(change(commands::rescue));
        }
        "version" => println!("{}", env!("CARGO_PKG_VERSION")),
        "" | "ayuda" | "--ayuda" | "--help" => println!("{USAGE}"),
        other => bail!("no existe la orden «{other}»\n\n{USAGE}"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Cambiar la versión instalada. Nadie lo está mirando, así que se anota junto al registro del servicio.
fn change(work: impl FnOnce() -> ExitCode) -> ExitCode {
    journal::start(Some(&scm::data_folder().join("registro")), "version", true);
    work()
}

fn digest_from(text: &str) -> Option<[u8; 32]> {
    let digits: Vec<u32> = text.chars().map(|digit| digit.to_digit(16)).collect::<Option<_>>()?;
    let (pairs, rest) = digits.as_chunks();
    let bytes: Vec<u8> = pairs.iter().map(|[high, low]| (high << 4 | low) as u8).collect();
    bytes.try_into().ok().filter(|_| rest.is_empty())
}

/// Los argumentos que quedan por leer.
struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let at = self.0.iter().position(|arg| arg == name);
        at.map(|at| self.0.remove(at)).is_some()
    }

    fn value(&mut self, name: &str) -> anyhow::Result<Option<String>> {
        let Some(at) = self.0.iter().position(|arg| arg == name) else { return Ok(None) };
        self.0.remove(at);
        if at == self.0.len() {
            bail!("falta el valor de {name}");
        }
        Ok(Some(self.0.remove(at)))
    }

    fn finish(self) -> anyhow::Result<()> {
        match self.0.first() {
            Some(extra) => bail!("no se entiende «{extra}»\n\n{USAGE}"),
            None => Ok(()),
        }
    }
}

fn agent(mut args: Args) -> anyhow::Result<()> {
    let logs = args.value("--registro")?.map(PathBuf::from);
    let options = process::Options {
        pipe: args.value("--tuberia")?.context("falta --tuberia")?,
        real_input: args.flag("--entrada-real"),
        real_clipboard: args.flag("--portapapeles-real"),
        real_power: args.flag("--energia-real"),
        synthetic: args.flag("--sintetico"),
        video: video_options(&mut args)?,
    };
    args.finish()?;
    journal::start(logs.as_deref(), "agente", false);
    process::run(&options).inspect_err(|error| log::error!("el agente terminó: {error:#}"))
}

fn video_options(args: &mut Args) -> anyhow::Result<VideoOptions> {
    let avoid = args.value("--evitar")?;
    let avoid = avoid.iter().flat_map(|steps| steps.split(',')).map(step_from).collect::<Option<_>>();
    let only = args.value("--codificador")?.map(|via| via.parse()).transpose();
    let warp = match args.value("--grafica")?.as_deref() {
        None => false,
        Some("warp") => true,
        Some(other) => bail!("--grafica solo admite «warp», no «{other}»"),
    };
    let sabotage = args.value("--romper")?;
    let sabotage =
        sabotage.map(|text| sabotage_from(&text).context("--romper quiere <vía>:<cuadros>[:colgado]"));
    Ok(VideoOptions {
        avoid: avoid.context("--evitar quiere pasos como «nvenc:hevc,vendor:h264»")?,
        only: only.context("--codificador quiere «nvenc», «tarjeta» o «windows»")?,
        warp,
        sabotage: sabotage.transpose()?,
    })
}

/// Un peldaño, como lo escribe [`mirror_proto::ipc::VideoStep::name`].
fn step_from(text: &str) -> Option<(Via, Codec)> {
    let (via, codec) = text.split_once(':')?;
    Some((via.parse().ok()?, codec.parse().ok()?))
}

fn sabotage_from(text: &str) -> Option<Sabotage> {
    let mut parts = text.split(':');
    let (via, after) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let hangs = match (parts.next(), parts.next()) {
        (None, _) => false,
        (Some("colgado"), None) => true,
        _ => return None,
    };
    Some(Sabotage { via, after, hangs })
}

fn console(mut args: Args) -> anyhow::Result<()> {
    let data = PathBuf::from(args.value("--datos")?.context("falta --datos <carpeta>")?);
    let port = match args.value("--puerto")? {
        Some(port) => port.parse().context("el puerto debe ser un número de 0 a 65535")?,
        None => PC_PORT,
    };
    let logs = data.join("registro");
    // Lo que toca el equipo solo se le pasa al agente si se pidió. La energía, nunca.
    let mut agent_args = vec!["agente".to_owned(), "--registro".into(), logs.to_string_lossy().into_owned()];
    for flag in ["--entrada-real", "--portapapeles-real", "--sintetico"] {
        if args.flag(flag) {
            agent_args.push(flag.into());
        }
    }
    for name in ["--codificador", "--grafica", "--romper"] {
        if let Some(value) = args.value(name)? {
            agent_args.extend([name.into(), value]);
        }
    }
    // Si el agente no las fuera a entender, mejor saberlo aquí que en su registro.
    video_options(&mut Args(agent_args.clone()))?;
    let agent = Launch { exe: std::env::current_exe()?, args: agent_args, privileged: false };
    let options = Options {
        port,
        loopback_only: args.flag("--local"),
        ui_pipe: args.value("--interfaz")?.unwrap_or(UI_PIPE.into()),
        consent: consent_for(args.value("--al-unir")?.as_deref())?,
        ..Options::console(data, agent)
    };
    args.finish()?;
    std::fs::create_dir_all(&options.data).context("no se pudo crear la carpeta de datos")?;
    journal::start(Some(&logs), "servicio", true);
    win::raise_process_priority();
    let (notify, notices) = unbounded();
    stop_with_ctrl_c(notify)?;
    run(options, &notices, start_endpoint)
}

/// Sin decir nada es que no: así un descuido no une a nadie, y ninguna prueba abre un aviso.
fn consent_for(option: Option<&str>) -> anyhow::Result<Consent> {
    Ok(match option.unwrap_or("no") {
        "si" => Consent::Always(Answer::Yes),
        "no" => Consent::Always(Answer::No),
        "callar" => Consent::Always(Answer::Silence),
        "nadie" => Consent::Always(Answer::Nobody),
        "corriente" => Consent::Always(Answer::NotAdmin),
        "preguntar" => Consent::Windows,
        other => bail!("--al-unir no entiende «{other}»"),
    })
}

fn stop_with_ctrl_c(notify: Sender<Notice>) -> anyhow::Result<()> {
    static NOTIFY: OnceLock<Sender<Notice>> = OnceLock::new();
    unsafe extern "system" fn on_signal(_kind: u32) -> BOOL {
        let sent = NOTIFY.get().map(|notify| notify.send(Notice::Stop(FarewellReason::ServiceStop)));
        matches!(sent, Some(Ok(()))).into()
    }
    let _ = NOTIFY.set(notify);
    unsafe { SetConsoleCtrlHandler(Some(on_signal), true) }.context("no se podrá parar con Ctrl+C")
}

fn pair(mut args: Args) -> anyhow::Result<()> {
    let name = args.value("--interfaz")?.unwrap_or(UI_PIPE.into());
    let cable = args.flag("--cable");
    args.finish()?;
    let pipe = Arc::new(ipc::connect(&name).context("el servicio no está en marcha")?);
    let service = ipc::Sender::<UiRequest>::spawn(pipe.clone(), "servicio")?;
    service.send(&UiRequest::BeginPairing { cable });
    let typing = service.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            typing.send(&UiRequest::PairingNumber { digits: line.trim().into() });
        }
    });
    let mut last = (None, None);
    let ended = ipc::read_all(&pipe, |event| {
        match event {
            // Sola en la salida, para poder pasársela a otro programa.
            UiEvent::Invite { text, ttl_secs, ended } => {
                ended.iter().for_each(|why| eprintln!("{why}"));
                println!("{text}");
                eprintln!("Vale {ttl_secs} segundos.");
            }
            UiEvent::PairingAsk { name, left } => {
                eprintln!("«{name}» quiere unirse. Escribe el número que enseña (intentos: {left}):");
            }
            UiEvent::PairingConfirm { name } => eprintln!("«{name}» espera a que aceptes en Windows."),
            UiEvent::PairingEnded { paired, reason } => {
                last = (paired, reason);
                return false;
            }
            UiEvent::Error { text } => eprintln!("{text}"),
            _ => {}
        }
        true
    });
    match (last, ended) {
        ((Some(name), _), _) => {
            eprintln!("Unido con «{name}».");
            Ok(())
        }
        ((None, Some(why)), _) => bail!("{why}"),
        ((None, None), None) => bail!("la pantalla de unir se abrió en otra ventana"),
        ((None, None), Some(error)) => Err(error).context("se cortó la conexión con el servicio"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_host::service::consent::Newcomer;
    use mirror_proto::ipc::{RateMode, VideoStep};
    use mirror_proto::{DeviceKind, Language};

    fn args(line: &str) -> Args {
        Args(line.split_whitespace().map(str::to_owned).collect())
    }

    #[test]
    fn los_argumentos_van_en_cualquier_orden() {
        let mut args = args("--local --puerto 0 --datos D:/x");
        assert_eq!(args.value("--datos").unwrap().as_deref(), Some("D:/x"));
        assert_eq!(args.value("--puerto").unwrap().as_deref(), Some("0"));
        assert!(args.flag("--local") && !args.flag("--local"));
        assert_eq!(args.value("--interfaz").unwrap(), None);
        args.finish().unwrap();
    }

    /// Un error al escribir no puede acabar moviendo el ratón de verdad.
    #[test]
    fn lo_que_no_se_entiende_se_rechaza() {
        assert!(args("--entrada-rael").finish().is_err());
        assert!(args("--datos").value("--datos").is_err());
    }

    /// Los escribe el servicio al lanzar un agente, y una persona al probar.
    #[test]
    fn el_agente_entiende_por_donde_codificar() {
        let read = |line: &str| {
            let mut args = args(line);
            let options = video_options(&mut args)?;
            args.finish()?;
            anyhow::Ok(options)
        };
        assert_eq!(read("").unwrap(), VideoOptions::default());
        let steps = [(Via::Nvenc, Codec::Hevc), (Via::Vendor, Codec::H264)];
        let names = steps.map(|(via, codec)| VideoStep { via, codec, rate: RateMode::Own }.name()).join(",");
        assert_eq!(names, "nvenc:hevc,vendor:h264");
        let options =
            read(&format!("--evitar {names} --codificador tarjeta --grafica warp --romper windows:30"));
        let expected = VideoOptions {
            avoid: steps.into(),
            only: Some(Via::Vendor),
            warp: true,
            sabotage: Some(Sabotage { via: Via::Windows, after: 30, hangs: false }),
        };
        assert_eq!(options.unwrap(), expected);
        let hung = read("--romper tarjeta:0:colgado").unwrap().sabotage;
        assert_eq!(hung, Some(Sabotage { via: Via::Vendor, after: 0, hangs: true }));
        for wrong in [
            "--evitar nvenc",
            "--evitar nvenc:av1",
            "--evitar ,",
            "--codificador amd",
            "--grafica nvidia",
            "--romper nvenc",
            "--romper nvenc:x",
            "--romper nvenc:3:roto",
            "--romper nvenc:3:colgado:x",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn la_huella_son_64_cifras() {
        assert_eq!(digest_from(&"0aF1".repeat(16)), Some([0x0A, 0xF1].repeat(16).try_into().unwrap()));
        for wrong in [
            "",
            "0a",
            &"0a".repeat(31),
            &"0a".repeat(33),
            &("0a".repeat(32) + "0"),
            &"0g".repeat(32),
            &"+a".repeat(32),
            &"ñ".repeat(32),
        ] {
            assert_eq!(digest_from(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn en_la_consola_nadie_se_une_si_no_se_pide() {
        let language = Language::Es;
        let phone = Newcomer { name: "x".into(), kind: DeviceKind::Phone, by_cable: false, language };
        let answer = |option| consent_for(option).unwrap().ask(&phone);
        assert_eq!(answer(None), Answer::No);
        assert_eq!(answer(Some("si")), Answer::Yes);
        assert_eq!(answer(Some("nadie")), Answer::Nobody);
        assert_eq!(answer(Some("corriente")), Answer::NotAdmin);
        assert!(matches!(consent_for(Some("preguntar")), Ok(Consent::Windows)));
        assert!(consent_for(Some("sí")).is_err() && consent_for(Some("")).is_err());
    }
}
