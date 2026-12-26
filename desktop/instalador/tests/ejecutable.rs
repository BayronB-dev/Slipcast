//! El ejecutable de verdad, en su papel de proceso con permisos pero abierto sin ellos: no puede
//! cambiar nada, y eso es justo lo que tiene que contar.

use mirror_instalador::channel::{Aftermath, Listener, Message};
use mirror_instalador::launch::{hidden, NoPermission, Process};
use mirror_instalador::window::{delegate, language_in, Start};
use mirror_instalador::worker::Order;
use mirror_proto::Language;
use mirror_setup::system::System;
use mirror_setup::windows::{is_elevated, system_dir, Windows};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::Duration;
use windows::core::{w, Owned};
use windows::Win32::Foundation::{DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, HANDLE, HWND, STATUS_BREAKPOINT};
use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED};
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, DEBUG_ONLY_THIS_PROCESS};

const EXE: &str = env!("CARGO_BIN_EXE_Slipcast-Instalador");

/// Lo que hace `work`, que espera a que el programa termine. Si no termina nunca, la prueba falla.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, answer) = channel();
    std::thread::spawn(move || sender.send(work()));
    answer.recv_timeout(Duration::from_secs(30)).expect("el programa no termina, o se cayó quien lo espera")
}

/// Lo que cuenta quien no tiene permisos. Nada cambia: si Slipcast está instalado en este PC, sigue ahí.
fn no_permission(language: Language) -> Message {
    let installed = Windows::new().unwrap().paths().host().exists();
    let aftermath = if installed { Aftermath::Kept } else { Aftermath::Untouched };
    let text = language.pick("Hace falta permiso de administrador.", "Administrator permission is needed.");
    Message::failed(text, None, aftermath)
}

#[test]
fn cuenta_a_la_ventana_que_le_faltan_permisos() {
    if is_elevated().unwrap() {
        return;
    }
    let tell = |language: &'static str| {
        in_time(move || {
            let listener = Listener::new().unwrap();
            let mut child = Command::new(EXE)
                .args(["--desinstalar", listener.name(), language])
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap();
            let mut seen = Vec::new();
            listener.listen(|message| seen.push(message));
            (seen, child.wait().unwrap().code())
        })
    };
    // En el idioma que le dice la ventana, que no tiene por qué ser el de su cuenta.
    for language in Language::ALL {
        assert_eq!(tell(language.code()), (vec![no_permission(language)], Some(1)));
    }
    // Un argumento que no conoce no lo confunde.
    let (seen, _) = tell("fr");
    assert_eq!(seen, [no_permission(Language::of_user())]);
}

#[test]
fn habla_el_idioma_que_se_eligio_en_slipcast() {
    let settings = std::env::temp_dir().join(format!("mirror-idioma-{}", std::process::id()));
    fs::create_dir_all(&settings).unwrap();
    let written = |text: &str| {
        fs::write(settings.join("idioma"), text).unwrap();
        language_in(Some(&settings))
    };
    assert_eq!((written("en"), written("es\r\n")), (Language::En, Language::Es));
    // Automático, o algo que no se entiende: el de Windows.
    assert_eq!(written("fr"), Language::of_user());
    fs::remove_dir_all(&settings).unwrap();
    assert_eq!(language_in(Some(&settings)), Language::of_user());
    assert_eq!(language_in(None), Language::of_user());
}

fn open(exe: &str) -> impl FnOnce(&str) -> Result<Process, NoPermission> + '_ {
    move |arguments| hidden(HWND::default(), w!("open"), Path::new(exe), arguments)
}

/// Lo mismo que hace la ventana, salvo que Windows no pide permiso.
#[test]
fn la_ventana_recibe_lo_que_cuenta_el_otro_proceso() {
    if is_elevated().unwrap() {
        return;
    }
    let ask = || delegate(Order::Uninstall { keep: true }, &|message| panic!("{message:?}"), open(EXE));
    let last = in_time(ask);
    assert_eq!(last, no_permission(Language::current()));
}

#[test]
fn la_ventana_se_entera_si_el_otro_proceso_muere_sin_avisar() {
    // No entiende los argumentos y termina enseguida con un error, sin tocar la tubería.
    let mute = system_dir().unwrap().join("findstr.exe");
    let last = in_time(move || delegate(Order::Install, &|_| {}, open(mute.to_str().unwrap())));
    let Message::Failed { text, detail, aftermath } = last else { panic!("{last:?}") };
    assert_eq!(
        (text.as_str(), aftermath),
        ("La instalación se cerró antes de terminar.", Aftermath::Damaged)
    );
    assert!(detail.unwrap().starts_with("código 0x"));

    let last = delegate(Order::Install, &|_| {}, open(r"Z:\no existe\x.exe"));
    assert!(matches!(last, Message::Failed { aftermath: Aftermath::Untouched, .. }), "{last:?}");
    let last = delegate(Order::Install, &|_| {}, |_| Err(NoPermission::Refused));
    assert_eq!(last, Message::Refused);
}

#[test]
fn la_ventana_sabe_que_ofrecer_en_este_pc() {
    let start = Start::new(&Windows::new().unwrap(), None).unwrap();
    assert!(["nothing", "uninstall"].contains(&start.action), "{start:?}");
}

/// Quien pueda escribir en Descargas no debe poder colar una biblioteca en el proceso que corre
/// como administrador.
#[test]
fn no_carga_bibliotecas_de_su_carpeta() {
    if is_elevated().unwrap() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("mirror-descargas-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("Slipcast-Instalador.exe");
    fs::copy(EXE, &exe).unwrap();
    let system = system_dir().unwrap();
    // Las que importa y no están entre las que Windows protege siempre, más las trampas habituales.
    let planted = ["bcrypt", "bcryptprimitives", "comctl32", "cryptbase", "dwmapi", "msimg32", "netapi32"]
        .into_iter()
        .chain(["profapi", "propsys", "uxtheme", "version", "WebView2Loader", "wintypes", "winmm"]);
    for name in planted {
        fs::copy(system.join("winver.exe"), dir.join(name).with_extension("dll")).unwrap();
    }
    let loaded = in_time(move || loaded_by(&exe, "--desinstalar"));
    fs::remove_dir_all(&dir).unwrap();
    assert!(loaded.len() > 10, "{loaded:?}");
    let windows = system.parent().unwrap().display().to_string().to_lowercase();
    let strange: Vec<_> =
        loaded.iter().filter(|dll| !dll.display().to_string().to_lowercase().starts_with(&windows)).collect();
    assert!(strange.is_empty(), "{strange:?}");
}

/// Abre el programa como lo haría un depurador, que se entera de cada biblioteca que carga.
fn loaded_by(exe: &Path, argument: &str) -> Vec<PathBuf> {
    // Si algo falla al cargar, que no aparezca un aviso en pantalla.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let mut child = Command::new(exe)
        .arg(argument)
        .creation_flags(CREATE_NO_WINDOW.0 | DEBUG_ONLY_THIS_PROCESS.0)
        .spawn()
        .unwrap();
    let mut loaded = Vec::new();
    unsafe {
        loop {
            let mut event = DEBUG_EVENT::default();
            WaitForDebugEvent(&mut event, 30_000).expect("el programa no termina");
            let mut answer = DBG_CONTINUE;
            match event.dwDebugEventCode {
                LOAD_DLL_DEBUG_EVENT => loaded.push(path_of(Owned::new(event.u.LoadDll.hFile))),
                CREATE_PROCESS_DEBUG_EVENT => drop(Owned::new(event.u.CreateProcessInfo.hFile)),
                EXCEPTION_DEBUG_EVENT
                    if event.u.Exception.ExceptionRecord.ExceptionCode != STATUS_BREAKPOINT =>
                {
                    answer = DBG_EXCEPTION_NOT_HANDLED;
                }
                _ => {}
            }
            let ended = event.dwDebugEventCode == EXIT_PROCESS_DEBUG_EVENT;
            ContinueDebugEvent(event.dwProcessId, event.dwThreadId, answer).unwrap();
            if ended {
                break;
            }
        }
    }
    assert_eq!(child.wait().unwrap().code(), Some(1), "tenía que decir que le faltan permisos");
    loaded
}

fn path_of(file: Owned<HANDLE>) -> PathBuf {
    let mut buffer = [0u16; 1024];
    let len = unsafe { GetFinalPathNameByHandleW(*file, &mut buffer, FILE_NAME_NORMALIZED) } as usize;
    String::from_utf16_lossy(&buffer[..len]).trim_start_matches(r"\\?\").into()
}
