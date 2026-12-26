//! Un adb de mentira. Contesta como adb 37.0.3 y como las órdenes de Android 11 a 16, cuyos
//! textos se tomaron del código de AOSP de cada versión, sobre el celular de `mundo.json`.

mod mundo;

use mirror_proto::pairing::PairInvite;
use mirror_proto::DeviceId;
use mundo::*;
use serde_json::json;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::Duration;

const UNUSED: &str = "AUTO_REVOKE_PERMISSIONS_IF_UNUSED";
/// Los permisos propios de este Xiaomi. El 10053 llegó con HyperOS 2.
const MIUI: [u32; 3] = [10021, 10020, 10008];

#[derive(Default)]
struct Reply {
    out: String,
    err: String,
    code: i32,
}

fn main() {
    let folder = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let args: Vec<String> = std::env::args().skip(1).collect();
    record(&folder, &started(&args));

    let mut words = args.iter().map(String::as_str);
    let (mut port, mut serial, mut host) = (5037, None, None);
    let mut command = Vec::new();
    while let Some(word) = words.next() {
        match word {
            "-P" => port = words.next().unwrap().parse().unwrap(),
            "-H" => host = words.next(),
            "-s" => serial = words.next(),
            _ => {
                command.push(word);
                command.extend(words.by_ref());
            }
        }
    }
    let reply = match command[..] {
        ["server", "nodaemon"] => serve(port, load::<World>(&folder.join(WORLD)).deaf),
        _ => match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut server) if command == ["kill-server"] => {
                server.write_all(b"0009host:kill").unwrap();
                let _ = server.read(&mut [0; 4]);
                Reply::default()
            }
            Ok(_) => client(&folder, serial, &command, &args.join(" ")),
            Err(e) => no_server(host, port, &e.to_string()),
        },
    };
    // El adb de Windows escribe los saltos de línea de Windows, también en lo que dice el celular.
    print!("{}", reply.out.replace('\n', "\r\n"));
    eprint!("{}", reply.err.replace('\n', "\r\n"));
    record(&folder, &Call::Ended { pid: std::process::id(), code: reply.code });
    exit(reply.code)
}

fn started(args: &[String]) -> Call {
    use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    let relevant = |name: &str| name.starts_with("ADB_") || name.starts_with("ANDROID_");
    // Con CREATE_NO_WINDOW cada proceso tiene una consola propia e invisible. Sin él comparte la de
    // quien lo inició o, si no la hay, Windows le abre una ventana.
    let shared = unsafe { GetConsoleProcessList(&mut [0; 4]) } > 1;
    Call::Started {
        pid: std::process::id(),
        args: args.to_vec(),
        console: shared || !unsafe { GetConsoleWindow() }.is_invalid(),
        env: std::env::vars().filter(|(name, _)| relevant(name)).collect(),
    }
}

fn record(folder: &Path, call: &Call) {
    let mut line = serde_json::to_string(call).unwrap();
    line.push('\n');
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(folder.join(CALLS))
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
}

/// Atiende hasta que alguien pida cerrarlo por su puerto, como el de verdad.
fn serve(port: u16, deaf: bool) -> Reply {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) else {
        return fail(1, "could not install *smartsocket* listener: cannot bind to 127.0.0.1\n");
    };
    for client in listener.incoming() {
        let mut request = Vec::new();
        let mut client = client.unwrap();
        client.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let _ = Read::by_ref(&mut client).take(13).read_to_end(&mut request);
        if request == b"0009host:kill" && !deaf {
            let _ = client.write_all(b"OKAY");
            break;
        }
    }
    Reply::default()
}

fn no_server(host: Option<&str>, port: u16, why: &str) -> Reply {
    assert_eq!(host, Some("127.0.0.1"), "sin -H 127.0.0.1 el adb de verdad arrancaría otro servidor");
    fail(
        1,
        &format!(
            "* cannot start server on remote host\nadb.exe: failed to check server version: \
             cannot connect to daemon at tcp:127.0.0.1:{port}: {why}\n"
        ),
    )
}

fn client(folder: &Path, serial: Option<&str>, command: &[&str], whole: &str) -> Reply {
    let path: PathBuf = folder.join(WORLD);
    let mut world: World = load(&path);

    let rule = world.rules.iter_mut().find(|r| r.times > 0 && whole.contains(&r.on)).map(|rule| {
        rule.times -= 1;
        rule.clone()
    });
    if let Some(rule) = rule {
        if rule.done {
            execute(&mut world, serial, command);
        }
        save(&path, &world);
        std::thread::sleep(Duration::from_millis(rule.delay_ms));
        return Reply { out: rule.out, err: rule.err, code: rule.code };
    }
    let reply = execute(&mut world, serial, command);
    save(&path, &world);
    reply
}

fn execute(world: &mut World, serial: Option<&str>, command: &[&str]) -> Reply {
    if command == ["devices"] {
        let mut out = String::from("List of devices attached\n");
        let by_cable = std::env::var("ADB_USB").as_deref() != Ok("0");
        for phone in world.phones.iter().filter(|phone| by_cable || phone.serial.contains(':')) {
            let _ = writeln!(out, "{}\t{}", phone.serial, phone.state);
        }
        return ok(&(out + "\n"));
    }

    match *command {
        ["pair", address, code] => return accept(world, address, code),
        ["connect", address] => return connect(world, address),
        _ => {}
    }

    if command == ["reconnect", "offline"] {
        for phone in world.phones.iter_mut().filter(|p| p.state == "offline") {
            phone.state = "unauthorized".into();
        }
        return ok("");
    }

    let serial = serial.expect("toda orden para el celular debe decir para cuál");
    let Some(phone) = world.phones.iter_mut().find(|p| p.serial == serial) else {
        return fail(1, &format!("adb.exe: device '{serial}' not found\n"));
    };
    match phone.state.as_str() {
        "device" => {}
        "unauthorized" => {
            return fail(
                1,
                "adb.exe: device unauthorized.\nThis adb server's $ADB_VENDOR_KEYS is not set\n\
                 Try 'adb kill-server' if that seems wrong.\n\
                 Otherwise check for a confirmation dialog on your device.\n",
            )
        }
        other => return fail(1, &format!("adb.exe: device {other}\n")),
    }
    match command {
        ["install", options @ .., apk] => install(phone, options, apk),
        ["uninstall", PACKAGE] if phone.app.take().is_some() => {
            phone.battery = false;
            ok("Success\n")
        }
        ["uninstall", _] => {
            Reply { out: "Failure [DELETE_FAILED_INTERNAL_ERROR]\n".into(), code: 1, ..Reply::default() }
        }
        ["shell", line] => shell(phone, line),
        _ => fail(1, &format!("adb.exe: unknown command {command:?}\n")),
    }
}

/// Como el de verdad, sale con cero aunque no pueda: lo cuenta en el texto.
fn accept(world: &mut World, address: &str, code: &str) -> Reply {
    match &mut world.wireless {
        Some(found) if found.pairing == address && found.code == code => {
            // La pantalla del código se cierra sola.
            (found.trusted, found.pairing) = (true, String::new());
            ok(&format!("Successfully paired to {address} [guid={}]\n", found.name))
        }
        Some(found) if found.pairing == address => ok("Failed: Wrong password or connection was dropped.\n"),
        _ => ok("Failed: Unable to start pairing client.\n"),
    }
}

fn connect(world: &mut World, address: &str) -> Reply {
    if world.phones.iter().any(|phone| phone.serial == address) {
        return ok(&format!("already connected to {address}\n"));
    }
    match &world.wireless {
        Some(found) if found.address == address && !found.trusted => {
            ok(&format!("failed to authenticate to {address}\n"))
        }
        Some(found) if found.address == address => {
            world.phones.push(Phone { serial: address.into(), ..found.phone.clone() });
            ok(&format!("connected to {address}\n"))
        }
        _ => ok(&format!(
            "cannot connect to {address}: No connection could be made because the target machine actively \
             refused it. (10061)\n"
        )),
    }
}

fn install(phone: &mut Phone, options: &[&str], apk: &str) -> Reply {
    assert!(options.contains(&"-r") && options.contains(&"-g"));
    // Sin esto, adb 37 instala de forma incremental y sigue enviando el APK después de decir «Success».
    assert!(options.contains(&"--no-streaming"));
    // Sin decir para quién, la instala también en la Carpeta segura y en los demás perfiles.
    assert!(options.windows(2).any(|pair| pair == ["--user", "current"]));
    let Ok(content) = std::fs::read_to_string(apk) else {
        return fail(1, &format!("adb: error: cannot stat '{apk}': No such file or directory\n"));
    };
    let (signer, version) = content.split_once(' ').unwrap();
    let version: u32 = version.parse().unwrap();
    let pushed = format!(
        "Performing Push Install\n{apk}: 1 file pushed, 0 skipped. 38.4 MB/s (31234567 bytes in 0.776s)\n"
    );
    let failure =
        |why: &str| Reply { out: format!("{pushed}Failure [{why}]\n"), err: String::new(), code: 1 };

    if phone.sdk < 30 {
        return failure(&format!(
            "INSTALL_FAILED_OLDER_SDK: Requires newer sdk version #30 (current version is #{})",
            phone.sdk
        ));
    }
    if let Some(old) = &phone.app {
        if old.signer != signer {
            return failure(&match phone.sdk {
                ..=32 => format!(
                    "INSTALL_FAILED_UPDATE_INCOMPATIBLE: Package {PACKAGE} signatures do not match \
                     previously installed version; ignoring!"
                ),
                _ => format!(
                    "INSTALL_FAILED_UPDATE_INCOMPATIBLE: Existing package {PACKAGE} signatures do not \
                     match newer version; ignoring!"
                ),
            });
        }
        if old.version > version {
            return failure(&format!(
                "INSTALL_FAILED_VERSION_DOWNGRADE: Downgrade detected: Update version code {version} \
                 is older than current {}",
                old.version
            ));
        }
    }
    // La app nace como ayudante en un televisor.
    let helper = Some(phone.television);
    let restricted = phone.sdk >= 33;
    let fresh = App { stopped: true, notifications: true, helper, restricted, ..App::default() };
    let app = phone.app.get_or_insert(fresh);
    (app.signer, app.version, app.compiled) = (signer.into(), version, false);
    // MIUI le quita los suyos en cada instalación, aunque sea una actualización.
    app.miui.clear();
    // Actualizar cierra la app: Android vuelve a poner en marcha su accesibilidad enseguida.
    (app.visible, app.binding) = (false, 1);
    ok(&(pushed + "Success\n"))
}

fn shell(phone: &mut Phone, line: &str) -> Reply {
    let commands = match split(line) {
        Ok(commands) => commands,
        Err(e) => return fail(2, &format!("/system/bin/sh: syntax error: {e}\n")),
    };
    let mut total = Reply::default();
    for words in commands {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let reply = run(phone, &words);
        total.out += &reply.out;
        total.err += &reply.err;
        total.code = reply.code;
    }
    total
}

/// Separa la línea como la consola del celular. Rechaza lo que ella interpretaría: si algo
/// de lo que se envía llega aquí sin proteger, la prueba tiene que fallar.
fn split(line: &str) -> Result<Vec<Vec<String>>, String> {
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => commands.last_mut().unwrap().extend(word.take()),
            ';' => {
                commands.last_mut().unwrap().extend(word.take());
                commands.push(Vec::new());
            }
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err("no closing quote".into()),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next().ok_or("fin de línea")?),
            '"' | '$' | '`' | '&' | '|' | '<' | '>' | '(' | ')' | '*' | '?' | '[' | '#' | '~' | '!'
            | '\n' | '{' => return Err(format!("unexpected '{c}'")),
            c => word.get_or_insert_default().push(c),
        }
    }
    commands.last_mut().unwrap().extend(word);
    commands.retain(|c| !c.is_empty());
    Ok(commands)
}

fn run(phone: &mut Phone, words: &[&str]) -> Reply {
    match *words {
        ["getprop", name] => ok(&format!("{}\n", property(phone, name))),
        ["pm", "grant", "--user", "current", PACKAGE, permission] => grant(phone, permission),
        ["dumpsys", "package", PACKAGE] => ok(&describe(phone)),
        ["cmd", "package", "compile", "-m", "speed", "-f", PACKAGE] => match &mut phone.app {
            Some(app) => {
                app.compiled = true;
                ok("Success\n")
            }
            None => ok(&format!("Failure: package {PACKAGE} not found\n")),
        },
        ["dumpsys", "deviceidle", "whitelist"] => {
            let mut out = "system-excidle,com.android.providers.downloads,10053\n\
                           system,com.google.android.gms,10114\n"
                .to_owned();
            if phone.battery {
                let _ = writeln!(out, "user,{PACKAGE},10234");
            }
            ok(&out)
        }
        ["dumpsys", "deviceidle", "whitelist", change] => match change.strip_prefix('+') {
            Some(PACKAGE) if phone.app.is_some() => {
                phone.battery = true;
                ok(&format!("Added: {PACKAGE}\n"))
            }
            Some(other) => ok(&format!("Unknown package: {other}\n")),
            None => ok(&format!("Package must be prefixed with +, -, or =: {change}\n")),
        },
        ["appops", "set", PACKAGE, "PROJECT_MEDIA", "allow"] => match &mut phone.app {
            Some(app) => {
                app.capture = true;
                ok("")
            }
            None => fail(255, &format!("Error: No UID for {PACKAGE} in user 0\n")),
        },
        ["appops", "get", PACKAGE, "PROJECT_MEDIA"] => ok(match &phone.app {
            Some(App { capture: true, .. }) => "PROJECT_MEDIA: allow\n",
            _ => "No operations.\nDefault mode: ignore\n",
        }),
        ["appops", "set", PACKAGE, "REQUEST_INSTALL_PACKAGES", "allow"] if phone.app.is_some() => {
            let sdk = phone.sdk;
            let app = phone.app.as_mut().unwrap();
            app.installs = true;
            // Android 11 cierra la app cada vez que se cambia esto.
            if sdk == 30 {
                (app.visible, app.binding) = (false, 2);
            }
            ok("")
        }
        ["appops", "set", PACKAGE, "ACCESS_RESTRICTED_SETTINGS", "allow"] if phone.app.is_some() => {
            if phone.sdk < 33 {
                return fail(255, "Error: Unknown operation string: ACCESS_RESTRICTED_SETTINGS\n");
            }
            // Si va a recaer, lo permitido no llega a servir de nada.
            phone.app.as_mut().unwrap().restricted = phone.relapses > 0;
            phone.relapses = phone.relapses.saturating_sub(1);
            ok("")
        }
        ["appops", "set", PACKAGE, number, "allow"] if number.parse::<u32>().is_ok() => {
            let number: u32 = number.parse().unwrap();
            if !phone.is_xiaomi() || !MIUI.contains(&number) {
                let what = format!("java.lang.IllegalArgumentException: Bad operation #{number}");
                return exception("set", &what);
            }
            phone.app.as_mut().unwrap().miui.push(number);
            ok("")
        }
        ["appops", "get", PACKAGE, "10021"] if phone.is_xiaomi() => {
            let allowed = phone.app.as_ref().is_some_and(|app| app.miui.contains(&10021));
            ok(&format!(
                "MIUIOP(10021): {}\n",
                if allowed { "allow" } else { "ignore; rejectTime=+2m1s9ms ago" }
            ))
        }
        ["appops", "set", "--uid", PACKAGE, UNUSED, "ignore"] => match &phone.app {
            Some(_) => {
                phone.unused_exempt = true;
                ok("")
            }
            None => Reply { code: 255, ..Reply::default() },
        },
        ["appops", "get", PACKAGE, UNUSED] => ok(&match phone.unused_exempt {
            true => format!("Uid mode: {UNUSED}: ignore\n"),
            false => "No operations.\nDefault mode: default\n".into(),
        }),
        ["pm", "list", "features"] => {
            let leanback = if phone.television { "feature:android.software.leanback\n" } else { "" };
            ok(&format!("feature:reqGlEsVersion=0x30002\nfeature:android.hardware.wifi\n{leanback}"))
        }
        ["dumpsys", "power"] => ok(&power(phone)),
        ["settings", "get", "secure", "enabled_accessibility_services"] => {
            ok(&format!("{}\n", phone.accessibility.as_deref().unwrap_or("null")))
        }
        ["settings", "put", "secure", "enabled_accessibility_services", list] => {
            phone.accessibility = Some(list.into());
            if has_input_service(phone) {
                // Al figurar en la lista, Android inicia la app aunque nunca se haya abierto.
                if let Some(app) = &mut phone.app {
                    (app.stopped, app.binding) = (false, 2);
                }
                start_service(phone);
            }
            ok("")
        }
        ["ime", "list", "-s"] => ok(&(phone.keyboards.join("\n") + "\n")),
        ["ime", "enable", id] if phone.app.is_some() && id == component(KEYBOARD) => {
            let known = phone.keyboards.iter().any(|k| k == id);
            if !known {
                phone.keyboards.push(id.into());
            }
            let when = if known { "already" } else { "now" };
            ok(&format!("Input method {id}: {when} enabled for user #0\n"))
        }
        ["ime", "enable", id] => ok(&format!("Unknown input method {id} cannot be enabled for user #0\n")),
        ["cmd", "notification", "allow_listener", id] if id == component(ALERT_LISTENER) => {
            phone.app.as_mut().expect("Android no conoce esa app").reads_alerts = true;
            ok("")
        }
        ["rm", "-f", _] => ok(""),
        ["am", "start", "-n", activity] => start(phone, activity),
        ["am", "broadcast", ref options @ ..] => broadcast(phone, options),
        _ => fail(127, &format!("/system/bin/sh: {}: inaccessible or not found\n", words[0])),
    }
}

/// El final de lo que escribe Android; lo del modo de espera, desde la versión 13.
fn power(phone: &Phone) -> String {
    let mut out = "POWER MANAGER (dumpsys power)\n\nPower Manager State:\n  mWakefulness=Awake\n".to_owned();
    if phone.sdk >= 33 {
        let _ = write!(
            out,
            "\nLow Power Standby Controller:\n  mIsActive=false\n  mIsEnabled={}\n  mSupportedConfig=true\n",
            phone.offline_standby
        );
    }
    out
}

fn property(phone: &Phone, name: &str) -> String {
    match name {
        "ro.product.model" => phone.model.clone(),
        "ro.product.manufacturer" => phone.manufacturer.clone(),
        "ro.product.brand" => phone.brand.clone(),
        "ro.build.version.release" => phone.release().into(),
        "ro.build.version.sdk" => phone.sdk.to_string(),
        _ => String::new(),
    }
}

fn grant(phone: &mut Phone, permission: &str) -> Reply {
    let sdk = phone.sdk;
    let Some(app) = &mut phone.app else {
        return exception(
            "grant",
            &format!("java.lang.IllegalArgumentException: Unknown package: {PACKAGE}"),
        );
    };
    match permission {
        "android.permission.WRITE_SECURE_SETTINGS" => app.secure_settings = true,
        "android.permission.POST_NOTIFICATIONS" if sdk >= 33 => app.notifications = true,
        "android.permission.RECORD_AUDIO" => app.sound = true,
        other => {
            return exception(
                "grant",
                &format!("java.lang.IllegalArgumentException: Unknown permission: {other}"),
            )
        }
    }
    ok("")
}

fn describe(phone: &Phone) -> String {
    let Some(app) = &phone.app else {
        return format!("Unable to find package: {PACKAGE}\n");
    };
    let mut out = format!(
        "Packages:\n  Package [{PACKAGE}] (3fa1c2d):\n    userId=10234\n    \
         versionCode={} minSdk=30 targetSdk=36\n    versionName=0.1.{}\n    \
         requested permissions:\n      android.permission.INTERNET\n      \
         android.permission.POST_NOTIFICATIONS\n      android.permission.WRITE_SECURE_SETTINGS\n    \
         install permissions:\n      android.permission.INTERNET: granted=true\n",
        app.version, app.version
    );
    if app.secure_settings {
        out += "      android.permission.WRITE_SECURE_SETTINGS: granted=true\n";
    } else if phone.sdk >= 31 {
        out += "      android.permission.WRITE_SECURE_SETTINGS: granted=false\n";
    }
    let _ = writeln!(
        out,
        "    User 0: ceDataInode=131 installed=true hidden=false suspended=false distractionFlags=0 \
         stopped={0} notLaunched={0} enabled=0 instant=false virtual=false",
        app.stopped
    );
    out += "      gids=[3002, 3003]\n      runtime permissions:\n";
    if phone.sdk >= 33 {
        let _ = writeln!(
            out,
            "        android.permission.POST_NOTIFICATIONS: granted={}, \
             flags=[ USER_SENSITIVE_WHEN_GRANTED|USER_SENSITIVE_WHEN_DENIED]",
            app.notifications
        );
    }
    let _ = writeln!(out, "        android.permission.RECORD_AUDIO: granted={}", app.sound);
    out + "        android.permission.CAMERA: granted=true, flags=[ USER_SENSITIVE_WHEN_GRANTED]\n"
}

fn start(phone: &mut Phone, activity: &str) -> Reply {
    let out = format!("Starting: Intent {{ cmp={activity} }}\n");
    match &mut phone.app {
        Some(app) if names(activity, "MainActivity") => {
            (app.stopped, app.visible) = (false, true);
            ok(&out)
        }
        _ => Reply {
            out,
            err: format!("Error type 3\nError: Activity class {{{activity}}} does not exist.\n"),
            code: 1,
        },
    }
}

fn broadcast(phone: &mut Phone, options: &[&str]) -> Reply {
    let (mut action, mut target, mut stopped_too, mut invite) = ("", "", false, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match *option {
            "-a" => action = options.next().unwrap(),
            "-n" => target = options.next().unwrap(),
            "--include-stopped-packages" => stopped_too = true,
            "--es" => {
                assert_eq!(options.next(), Some(&"invite"));
                invite = options.next().map(|text| text.to_string());
            }
            other => {
                return exception(
                    "broadcast",
                    &format!("java.lang.IllegalArgumentException: Unknown option: {other}"),
                )
            }
        }
    }
    // FLAG_RECEIVER_FROM_SHELL y, si se pidió, FLAG_INCLUDE_STOPPED_PACKAGES.
    let flags = if stopped_too { "0x400020" } else { "0x400000" };
    let extras = if invite.is_some() { " (has extras)" } else { "" };
    let mut out = format!("Broadcasting: Intent {{ act={action} flg={flags} cmp={target}{extras} }}\n");

    let reachable = phone.app.as_ref().is_some_and(|app| !app.stopped || stopped_too);
    if !reachable || !names(target, "service.CableReceiver") {
        out += "Broadcast completed: result=0\n";
        return ok(&out);
    }
    let error = match action {
        "dev.mirror.ESTADO" => None,
        "dev.mirror.REPARAR" => {
            // Con su permiso, la app vuelve a apuntar su servicio si Android lo quitó.
            if phone.app.as_ref().is_some_and(|app| app.secure_settings) && !has_input_service(phone) {
                enlist(phone);
            }
            start_service(phone);
            None
        }
        "dev.mirror.EMPAREJAR" => pair(phone, invite.unwrap_or_default()),
        other => panic!("acción desconocida: {other}"),
    };
    let _ = writeln!(out, "Broadcast completed: result=-1, data=\"{}\"", state(phone, error));
    ok(&out)
}

/// Desde Android 12 un servicio en primer plano solo arranca con la app a la vista o exenta
/// del ahorro de batería; si no, Android cierra la app.
fn start_service(phone: &mut Phone) {
    if let Some(app) = &mut phone.app {
        if phone.sdk >= 31 && !phone.battery && !app.visible {
            app.crashes += 1;
        }
    }
}

/// Por qué no pudo: el nombre que entiende el PC y la frase, que va en el idioma del celular.
type Problem = (&'static str, &'static str);

fn pair(phone: &mut Phone, text: String) -> Option<Problem> {
    let app = phone.app.as_mut()?;
    let used = app.invite.replace(text.clone()).is_some_and(|last| last == text);
    // Por el cable solo vale la que se hizo para el cable.
    let Some(invite) = PairInvite::from_text(&text).ok().filter(|invite| invite.cable) else {
        return Some(("bad_invite", "El código no es de Slipcast."));
    };
    let id = DeviceId::from_public_key(&PC_KEY);
    if !phone.wifi || !invite.is_from(id) {
        return Some(("no_answer", "Este celular no encuentra el PC en la red."));
    }
    let id = id.to_string();
    if used {
        // El PC solo admite cada invitación una vez.
        return Some(("expired", "El código venció. Vuelve a intentarlo."));
    }
    if phone.slow_pairing > 0 || phone.confirm {
        app.pairing = Some(id);
        return Some(if phone.confirm {
            ("accept", "Falta aceptar en el PC.")
        } else {
            ("slow", "El celular tardó demasiado en responder.")
        });
    }
    if !app.paired.contains(&id) {
        app.paired.push(id);
    }
    None
}

fn state(phone: &mut Phone, error: Option<Problem>) -> String {
    let mut requested = has_input_service(phone);
    let refused = phone.protected || phone.app.as_ref().is_some_and(|app| app.restricted);
    if requested && refused && phone.app.as_ref().is_some_and(|app| app.binding == 0) {
        // Android la pone en marcha, ve que no debe y la apaga.
        let list = phone.accessibility.take().unwrap_or_default();
        let others = list.split(':').filter(|entry| !names(entry, INPUT_SERVICE));
        phone.accessibility = Some(others.collect::<Vec<_>>().join(":"));
        requested = false;
    }
    let windows = !phone.is_xiaomi() || phone.app.as_ref().is_some_and(|app| app.miui.contains(&10021));
    let keyboard = phone.sdk >= 33 || phone.keyboards.contains(&component(KEYBOARD));
    let app = phone.app.as_mut().unwrap();
    match &app.pairing {
        Some(_) if phone.slow_pairing > 0 => phone.slow_pairing -= 1,
        Some(id) if !app.paired.contains(id) => app.paired.push(id.clone()),
        _ => {}
    }
    let running = requested && app.binding == 0;
    app.binding = app.binding.saturating_sub(1);
    // A un ayudante no le falta lo que solo sirve para verlo y manejarlo.
    let helper = app.helper == Some(true);
    let mut answer = json!({
        "version": format!("0.1.{}", app.version),
        "paired": app.paired,
        "permissions": {
            "capture": helper || app.capture,
            "secure_settings": helper || app.secure_settings,
            "accessibility": helper || running,
            "ime": helper || keyboard,
            "battery": phone.battery,
            "notifications": app.notifications,
            "windows": helper || windows,
        },
        "ok": error.is_none(),
        "error": error.map(|(_, text)| text),
        "code": error.map(|(code, _)| code),
        "helper": app.helper,
        "advanced_protection": phone.protected,
        "wants_alerts": app.wants_alerts,
    });
    if phone.terse {
        for newer in ["advanced_protection", "code", "wants_alerts"] {
            answer.as_object_mut().unwrap().remove(newer);
        }
        answer["permissions"].as_object_mut().unwrap().remove("windows");
    }
    answer.to_string()
}

fn enlist(phone: &mut Phone) {
    let list = phone.accessibility.take().unwrap_or_default();
    let others = list.split(':').filter(|entry| !entry.is_empty()).map(str::to_owned);
    phone.accessibility = Some(others.chain([component(INPUT_SERVICE)]).collect::<Vec<_>>().join(":"));
    if let Some(app) = &mut phone.app {
        app.binding = 1;
    }
}

fn has_input_service(phone: &Phone) -> bool {
    phone.accessibility.iter().flat_map(|list| list.split(':')).any(|entry| names(entry, INPUT_SERVICE))
}

fn ok(out: &str) -> Reply {
    Reply { out: out.into(), ..Reply::default() }
}

fn fail(code: i32, err: &str) -> Reply {
    Reply { err: err.into(), code, ..Reply::default() }
}

/// Como lo escribe `BasicShellCommandHandler` cuando una orden de Android falla.
fn exception(command: &str, what: &str) -> Reply {
    fail(
        255,
        &format!(
            "\nException occurred while executing '{command}':\n{what}\n\
             \tat com.android.server.pm.PackageManagerShellCommand.onCommand(PackageManagerShellCommand.java:267)\n\
             \tat com.android.modules.utils.BasicShellCommandHandler.exec(BasicShellCommandHandler.java:97)\n"
        ),
    )
}
