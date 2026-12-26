//! El celular simulado desde la consola. El resultado sale en JSON por la salida
//! estándar; el registro, por la de error.

use anyhow::{bail, Context, Result};
use mirror_core::proto::DeviceId;
use mirror_core::sending::SendEnd;
use mirror_sim::middle::Conditions;
use mirror_sim::{script, Phone, Plan};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "\
mirror-sim --datos <carpeta> [--invitacion <texto> | --cerca <ip:puerto>] [opciones]

  --datos <carpeta>       dónde recuerda su identidad y los PC a los que está unido
  --invitacion <texto>    se une al PC de ese código si aún no lo conoce
  --cable                 la invitación la entregó el PC por el cable
  --cerca <ip:puerto>     se une a ese PC, que tiene que tener abierta la pantalla de unir: enseña
                          seis cifras para escribirlas en él. Con «buscar» y --red, al primero que
                          conteste en la red
  --cifras <n>            usa esas seis cifras en vez de unas al azar
  --unir                  solo se une; no mira nada
  --segundos <n>          cuánto mirar (20)
  --fps <n>               cuadros por segundo que pide (60)
  --guardar <archivo>     guarda el video H.264 tal como llega
  --entrada <guion>       archivo con lo que hace el usuario; ver script.rs
  --detalle               cuenta también cómo fue cada segundo
  --mostrar               al revés: espera a que el PC llame y le manda su pantalla
  --recibir <carpeta>     acepta los archivos que mande el PC, mirándolo o tras --mostrar, y los
                          guarda ahí
  --enviar <archivo>      en vez de mirar, deja ese archivo en el PC. Se puede repetir
  --texto <texto>         lo mismo con un texto, que queda en su portapapeles
  --ayudante              se queda en casa: anota quién le pide encender el PC y contesta que sí,
                          pero no enciende nada
  --encender              pide a los ayudantes que presentó el PC que lo enciendan
  --retardo <ms>          añade ese retardo de ida y vuelta
  --perdida <%>           pierde esa parte de los datagramas
  --tope <Mbps>           limita la velocidad; lo que sobra hace cola
  --red                   usa todas las redes, no solo este equipo";

struct Options {
    data: PathBuf,
    invite: Option<String>,
    cable: bool,
    near: Option<String>,
    digits: Option<String>,
    only_join: bool,
    network: bool,
    detail: bool,
    show: bool,
    helper: bool,
    wake: bool,
    files: Option<PathBuf>,
    /// Lo que deja en el PC.
    gifts: Vec<PathBuf>,
    text: Option<String>,
    conditions: Conditions,
    plan: Plan,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let (mut data, mut invite, mut plan) = (None, None, Plan::seconds(20));
    let (mut near, mut digits, mut cable, mut only_join) = (None, None, false, false);
    let (mut network, mut detail, mut show) = (false, false, false);
    let (mut helper, mut wake, mut files) = (false, false, None);
    let (mut gifts, mut text) = (Vec::new(), None);
    let mut conditions = Conditions::default();
    while let Some(name) = args.next() {
        let flag = match name.as_str() {
            "--cable" => Some(&mut cable),
            "--unir" => Some(&mut only_join),
            "--red" => Some(&mut network),
            "--detalle" => Some(&mut detail),
            "--mostrar" => Some(&mut show),
            "--ayudante" => Some(&mut helper),
            "--encender" => Some(&mut wake),
            _ => None,
        };
        if let Some(flag) = flag {
            *flag = true;
            continue;
        }
        let value = args.next().with_context(|| format!("falta el valor de {name}"))?;
        match name.as_str() {
            "--datos" => data = Some(PathBuf::from(value)),
            "--invitacion" => invite = Some(value),
            "--cerca" => near = Some(value),
            "--cifras" => digits = Some(value),
            "--recibir" => files = Some(PathBuf::from(value)),
            "--enviar" => gifts.push(PathBuf::from(value)),
            "--texto" => text = Some(value),
            "--segundos" => plan.time = Duration::from_secs(value.parse()?),
            "--fps" => plan.view.max_fps = value.parse()?,
            "--guardar" => plan.save = Some(value.into()),
            "--entrada" => plan.script = script::parse(&std::fs::read_to_string(value)?)?,
            "--retardo" => conditions.rtt = Duration::from_millis(value.parse()?),
            "--perdida" => conditions.loss = value.parse::<f64>()? / 100.0,
            "--tope" => conditions.bps = Some((value.parse::<f64>()? * 1e6) as u64),
            _ => bail!("no se conoce la opción {name}"),
        }
    }
    let data = data.context("falta --datos")?;
    if invite.is_some() && near.is_some() {
        bail!("--invitacion y --cerca son dos formas distintas de unirse: elige una");
    }
    Ok(Options {
        data,
        invite,
        cable,
        near,
        digits,
        only_join,
        network,
        detail,
        show,
        helper,
        wake,
        files,
        gifts,
        text,
        conditions,
        plan,
    })
}

/// Se une por la vía que se pidió, o sigue con el último PC al que se unió.
fn join(phone: &mut Phone, options: &Options) -> Result<DeviceId> {
    if let Some(invite) = &options.invite {
        return if options.cable { phone.pair_by_cable(invite) } else { phone.pair(invite) };
    }
    let Some(near) = &options.near else {
        let last = phone.pcs().last().copied();
        return last.context("aún no está unido a ningún PC: falta --invitacion o --cerca");
    };
    let addr = if near == "buscar" {
        let found = phone.search(Duration::from_secs(3))?;
        found.iter().for_each(|pc| log::info!("cerca está «{}», en {}", pc.name, pc.addr));
        found.first().context("ningún PC de la red tiene abierta la pantalla de unir")?.addr
    } else {
        near.parse().context("--cerca espera ip:puerto, o «buscar»")?
    };
    if let Some(digits) = &options.digits {
        phone.use_digits(digits)?;
    }
    phone.pair_near(addr, |digits, left| eprintln!("Escribe en el PC: {digits} (intentos: {left})"))
}

/// El resultado y si salió bien.
fn run(options: Options) -> Result<(serde_json::Value, bool)> {
    let open = if options.helper { Phone::open_helper } else { Phone::open };
    let mut phone = open(Some(&options.data), !options.network)?;
    options.files.iter().for_each(|folder| phone.save_files_in(folder));
    let pc = join(&mut phone, &options)?;
    if options.only_join {
        return Ok((serde_json::json!({ "paired": pc }), true));
    }
    if options.conditions != Conditions::default() {
        phone.through(pc, options.conditions)?;
    }
    if options.helper {
        let orders = phone.help(options.plan.time)?;
        return Ok((serde_json::json!({ "orders": orders }), !orders.is_empty()));
    }
    if options.wake {
        let helpers = phone.wake(pc)?;
        return Ok((serde_json::json!({ "helpers": helpers }), !helpers.is_empty()));
    }
    if !options.gifts.is_empty() || options.text.is_some() {
        phone.visit(pc)?;
        let mut sent = Vec::new();
        for file in &options.gifts {
            sent.push(phone.send_file(pc, file)?);
        }
        if let Some(text) = &options.text {
            sent.push(phone.send_text(pc, text)?);
        }
        phone.leave(pc);
        return Ok((serde_json::json!({ "sent": sent }), sent.iter().all(|one| *one == SendEnd::Sent)));
    }
    if options.show {
        let shown = phone.show(options.plan.time)?;
        return Ok((serde_json::to_value(&shown)?, shown.frames > 0 || !shown.files.is_empty()));
    }
    let mut report = phone.watch(pc, &options.plan)?;
    if report.pictures == 0 {
        log::error!("no llegó ninguna imagen");
    }
    if !options.detail {
        (report.by_second, report.formats) = Default::default();
    }
    Ok((serde_json::to_value(&report)?, report.pictures > 0 && report.decode_errors == 0))
}

fn main() -> ExitCode {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("{e:#}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let failed = |e| (serde_json::json!({ "error": format!("{e:#}") }), false);
    let (json, ok) = run(options).unwrap_or_else(failed);
    println!("{json:#}");
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // Las bibliotecas cuentan demasiado, y alguna escribe datos firmados.
        metadata.target().starts_with("mirror") || metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}
