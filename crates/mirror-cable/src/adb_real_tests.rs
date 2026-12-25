//! Comprobaciones con el adb de verdad, para repetirlas cuando se cambie de versión:
//!
//! ```text
//! MIRROR_ADB=D:/dev/android-sdk/platform-tools/adb.exe cargo test -p mirror-cable --lib -- --ignored
//! ```
//!
//! No tocan ningún celular: el servidor corre con `ADB_USB=0`, que le impide mirar el USB, y las
//! órdenes van a un servidor de mentira de esta misma prueba.

use super::*;
use crate::handset::Handset;
use crate::{Absent, Cable, Detection};
use std::io::Write;
use std::sync::atomic::AtomicBool;

fn real_adb() -> PathBuf {
    std::env::set_var("ADB_USB", "0");
    PathBuf::from(std::env::var_os("MIRROR_ADB").expect("falta MIRROR_ADB con la ruta de adb.exe"))
}

fn is_listening(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(300))
        .is_ok()
}

#[test]
#[ignore = "necesita el adb de verdad"]
fn el_servidor_propio_arranca_y_se_cierra_sin_tocar_el_del_sistema() {
    let system = is_listening(5037);
    let data = std::env::temp_dir().join(format!("mirror cable ñ {}", std::process::id()));
    let never = AtomicBool::new(false);
    let cable = Cable::open(&real_adb(), &data, &never).unwrap();
    let port = cable.adb.port(Cancel::NEVER).unwrap();
    assert_ne!(port, 5037);
    // Con un celular conectado, Windows lo vería y aquí se diría que está ocupado.
    assert!(matches!(
        cable.detect(&never).unwrap(),
        Detection::None(Absent::NoData | Absent::DebuggingOff(_) | Absent::Busy)
    ));

    // Muerto de golpe, se vuelve a arrancar en otro puerto.
    cable.adb.server.lock().as_mut().unwrap().process.kill().unwrap();
    let second = cable.adb.port(Cancel::NEVER).unwrap();
    cable.detect(&never).unwrap();

    let start = Instant::now();
    drop(cable);
    assert!(start.elapsed() < Duration::from_secs(1), "se cerró a la fuerza: {:?}", start.elapsed());
    assert!(!is_listening(port) && !is_listening(second));
    assert_eq!(is_listening(5037), system);
    assert!(data.join("adb.log").is_file());
    let _ = fs::remove_dir_all(data);
}

/// Lo que contesta adb cuando no puede llegar a un televisor. En ese puerto de este equipo no hay nadie.
#[test]
#[ignore = "necesita el adb de verdad"]
fn a_un_televisor_que_no_esta_se_le_da_por_perdido() {
    let data = std::env::temp_dir().join(format!("mirror televisor {}", std::process::id()));
    let adb = Adb::open(&real_adb(), &data, false, Cancel::NEVER).unwrap();
    let nobody = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, nobody);
    assert_eq!(adb.pair(address, "482924", Cancel::NEVER), Err(CableError::NotReached));
    assert_eq!(adb.connect(address, Cancel::NEVER), Err(CableError::NotReached));
    assert_eq!(adb.devices(Cancel::NEVER).unwrap(), []);
    drop(adb);
    let _ = fs::remove_dir_all(data);
}

/// Contesta a una sola orden como un celular y devuelve la línea que recibiría su consola.
fn fake_phone(listener: &TcpListener, code: u8) -> io::Result<Vec<u8>> {
    let status = |body: &str| format!("OKAY{:04x}{body}", body.len());
    loop {
        let (mut client, _) = listener.accept()?;
        loop {
            let mut length = [0; 4];
            if client.read_exact(&mut length).is_err() {
                break;
            }
            let length = usize::from_str_radix(&String::from_utf8_lossy(&length), 16).unwrap();
            let mut request = vec![0; length];
            client.read_exact(&mut request)?;
            if request == b"host:version" {
                client.write_all(status("0029").as_bytes())?;
                break;
            } else if request.ends_with(b":features") {
                client.write_all(status("shell_v2,cmd").as_bytes())?;
                break;
            } else if request.starts_with(b"host:tport:") {
                client.write_all(b"OKAY\x01\0\0\0\0\0\0\0")?;
            } else {
                // `shell,v2,TERM=…,raw:orden`; la salida va en paquetes: tipo, longitud y datos.
                client.write_all(b"OKAY\x01\x04\0\0\0hola\x02\x06\0\0\0adi\xc3\xb3s\x03\x01\0\0\0")?;
                client.write_all(&[code])?;
                let start = request.iter().position(|&b| b == b':').unwrap() + 1;
                return Ok(request[start..].to_vec());
            }
        }
    }
}

#[test]
#[ignore = "necesita el adb de verdad"]
fn las_ordenes_llegan_intactas_a_la_consola() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    // Hace las veces del servidor propio: un proceso cualquiera, y el puerto de esta prueba.
    let idle = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let adb = Adb {
        exe: real_adb(),
        log: PathBuf::new(),
        usb: false,
        server: Mutex::new(Some(Server { process: idle, port })),
        job: Job::new().unwrap(),
    };
    let phone = Handset { adb: &adb, serial: "ZY22 ñ", cancel: Cancel::NEVER };
    for text in [
        "SLIPCAST1:0 $%*+-./:Z",
        r#"comi'lla "doble" $(reboot) `id` ; rm -rf / && echo $HOME \ fin\"#,
        "ñandú 🙂 *?[a] %PATH% ^ | < > ~ #",
        "línea1\nlínea2\ttabulador",
        "",
        "-n",
        r#"\"\\"#,
    ] {
        std::thread::scope(|scope| {
            let received = scope.spawn(|| fake_phone(&listener, 7).unwrap());
            let output = phone.shell(&["am", "broadcast", "--es", "invite", text]).unwrap();
            assert_eq!((output.code, output.out.as_str(), output.err.as_str()), (7, "hola", "adiós"));
            let line = String::from_utf8(received.join().unwrap()).unwrap();
            assert_eq!(line, format!("am broadcast --es invite {}", expected(text)));
        });
    }
}

/// Entre comillas simples la consola no interpreta nada, salvo otra comilla simple.
fn expected(text: &str) -> String {
    match text {
        "-n" => text.into(),
        _ => format!("'{}'", text.replace('\'', r"'\''")),
    }
}
