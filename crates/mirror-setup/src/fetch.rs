//! Bajar cosas de internet con lo que ya trae Windows (WinHTTP), que sirve desde un servicio y respeta el
//! proxy del equipo. Nunca más de lo que se espera, sin redirecciones, sin cookies y sin decir quién llama.

use crate::notice::{hex, is_address, Blob};
use crate::windows::Plain;
use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

const RESOLVE_MS: i32 = 10_000;
const CONNECT_MS: i32 = 10_000;
const SEND_MS: i32 = 10_000;
/// Sin recibir nada en este tiempo se da por cortado.
const RECEIVE_MS: i32 = 20_000;
/// Esperas antes de volver a pedir una parte.
const RETRIES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(8), Duration::from_secs(20)];

#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    #[error("se canceló")]
    Stopped,
    #[error("no hay conexión: {0}")]
    Network(io::Error),
    #[error("el servidor contestó {0}")]
    Status(u32),
    #[error("llegó algo distinto de lo que se esperaba")]
    Wrong,
    #[error("no se pudo guardar: {0}")]
    Disk(io::Error),
}

impl Trouble {
    /// Merece la pena probar otra vez.
    fn may_pass(&self) -> bool {
        matches!(self, Self::Network(_) | Self::Wrong | Self::Status(429 | 500..))
    }
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, Trouble> {
        if raw.is_null() {
            return Err(Trouble::Network(io::Error::last_os_error()));
        }
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn set(handle: &Handle, option: u32, value: u32) -> Result<(), Trouble> {
    unsafe { WinHttpSetOption(Some(handle.0), option, Some(&value.to_ne_bytes())) }
        .plain()
        .map_err(Trouble::Network)
}

/// Si va cifrada, el servidor, el puerto y lo que se le pide.
fn split(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = url.split_once("://").filter(|_| is_address(url))?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (host, 443),
    };
    Some((scheme == "https", host, port, if path.is_empty() { "/" } else { path }))
}

/// Pide `url` y devuelve lo que conteste, que no puede pasar de `limit` bytes.
pub fn get(url: &str, limit: usize, stop: &AtomicBool) -> Result<Vec<u8>, Trouble> {
    let mut body = Vec::new();
    read(url, limit, stop, |bytes| body.extend_from_slice(bytes))?;
    Ok(body)
}

fn read(url: &str, limit: usize, stop: &AtomicBool, mut deliver: impl FnMut(&[u8])) -> Result<(), Trouble> {
    let (secure, host, port, path) = split(url).ok_or(Trouble::Wrong)?;
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Slipcast"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, RESOLVE_MS, CONNECT_MS, SEND_MS, RECEIVE_MS)
            .plain()
            .map_err(Trouble::Network)?;
        // Un Windows sin TLS 1.3 rechaza los dos juntos.
        let modern = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        if set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, modern).is_err() {
            set(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2)?;
        }
        let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        set(&request, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER)?;
        let nothing_kept = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        set(&request, WINHTTP_OPTION_DISABLE_FEATURE, nothing_kept)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .and_then(|()| WinHttpReceiveResponse(request.0, std::ptr::null_mut()))
            .plain()
            .map_err(Trouble::Network)?;

        let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let target = Some((&raw mut status).cast());
        WinHttpQueryHeaders(request.0, what, PCWSTR::null(), target, &mut size, std::ptr::null_mut())
            .plain()
            .map_err(Trouble::Network)?;
        if status != 200 {
            return Err(Trouble::Status(status));
        }
        let (mut buffer, mut total) = (vec![0u8; 64 * 1024], 0);
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(Trouble::Stopped);
            }
            let mut len = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut len)
                .plain()
                .map_err(Trouble::Network)?;
            let Some(piece) = buffer.get(..len as usize).filter(|piece| !piece.is_empty()) else {
                return Ok(());
            };
            total += piece.len();
            // Lo que no se esperaba no se acumula, diga lo que diga la cabecera.
            if total > limit {
                return Err(Trouble::Wrong);
            }
            deliver(piece);
        }
    }
}

/// Deja en `path` lo que describe `blob`, pidiendo cada parte a `<base>/partes/<huella>`. Lo que ya estuviera
/// bajado y entero se aprovecha: así un corte cuesta como mucho una parte. `told` recibe los bytes que hay.
pub fn bring(
    base: &str,
    blob: &Blob,
    path: &Path,
    stop: &AtomicBool,
    mut told: impl FnMut(u64),
) -> Result<(), Trouble> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(Trouble::Disk)?;
    let mut whole = Sha256::new();
    let kept = salvage(&mut file, blob, &mut whole).map_err(Trouble::Disk)?;
    let (ready, missing) = blob.parts.split_at(kept);
    let mut done: u64 = ready.iter().map(|part| u64::from(part.size)).sum();
    told(done);
    for part in missing {
        let url = format!("{}/partes/{}", base.trim_end_matches('/'), part.sha256);
        let mut retries = RETRIES.iter();
        let bytes = loop {
            let mut bytes = Vec::with_capacity(part.size as usize);
            let result = read(&url, part.size as usize, stop, |piece| {
                bytes.extend_from_slice(piece);
                told(done + bytes.len() as u64);
            });
            let trouble = match result {
                Ok(()) if hex(&Sha256::digest(&bytes)) == part.sha256 => break bytes,
                Ok(()) => Trouble::Wrong,
                Err(trouble) => trouble,
            };
            match retries.next().filter(|_| trouble.may_pass()) {
                Some(wait) => pause(*wait, stop)?,
                None => return Err(trouble),
            }
        };
        whole.update(&bytes);
        file.write_all(&bytes).map_err(Trouble::Disk)?;
        done += bytes.len() as u64;
    }
    file.sync_all().map_err(Trouble::Disk)?;
    if hex(&whole.finalize()) != blob.sha256 {
        return Err(Trouble::Wrong);
    }
    Ok(())
}

/// Cuántas partes seguidas, desde la primera, están ya bien. Lo demás se corta.
fn salvage(file: &mut File, blob: &Blob, whole: &mut Sha256) -> io::Result<usize> {
    let (mut kept, mut done) = (0, 0);
    for part in &blob.parts {
        let mut bytes = Vec::with_capacity(part.size as usize);
        Read::take(&mut *file, part.size.into()).read_to_end(&mut bytes)?;
        if hex(&Sha256::digest(&bytes)) != part.sha256 {
            break;
        }
        whole.update(&bytes);
        kept += 1;
        done += u64::from(part.size);
    }
    file.set_len(done)?;
    file.seek(SeekFrom::Start(done))?;
    Ok(kept)
}

fn pause(time: Duration, stop: &AtomicBool) -> Result<(), Trouble> {
    let step = Duration::from_millis(50);
    let time = if cfg!(test) { step } else { time };
    for _ in 0..time.as_millis() / step.as_millis() {
        if stop.load(Ordering::Relaxed) {
            return Err(Trouble::Stopped);
        }
        std::thread::sleep(step);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::Part;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    type Answer = Box<dyn Fn(&str, usize) -> Vec<u8> + Send + Sync>;

    /// Un servidor en este mismo equipo que contesta a cada petición lo que se le diga. Anota las rutas.
    fn serve(answer: Answer) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let Some(first) = lines.next() else { continue };
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                let mut paths = seen.lock().unwrap();
                paths.push(path.clone());
                let reply = answer(&path, paths.len());
                drop(paths);
                let _ = (&stream).write_all(&reply);
            }
        });
        (base, asked)
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        [head.as_bytes(), body].concat()
    }

    fn content(len: usize) -> Vec<u8> {
        (0..len as u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
    }

    /// Un paquete en partes pequeñas, para no esperar.
    fn blob(whole: &[u8], part: usize) -> (Blob, HashMap<String, Vec<u8>>) {
        let mut stored = HashMap::new();
        let parts = whole
            .chunks(part)
            .map(|piece| {
                let sha256 = hex(&Sha256::digest(piece));
                stored.insert(format!("/partes/{sha256}"), piece.to_vec());
                Part { size: piece.len() as u32, sha256 }
            })
            .collect();
        (Blob { size: whole.len() as u64, sha256: hex(&Sha256::digest(whole)), parts }, stored)
    }

    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("mirror-bajar-{name}-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    static GO: AtomicBool = AtomicBool::new(false);

    #[test]
    fn baja_entero_y_lo_comprueba() {
        let whole = content(1_000_003);
        let (blob, stored) = blob(&whole, 300_000);
        let (base, asked) = serve(Box::new(move |path, _| ok(&stored[path])));
        let file = Temp::new("entero");
        let mut told = Vec::new();
        bring(&base, &blob, &file.0, &GO, |bytes| told.push(bytes)).unwrap();
        assert!(std::fs::read(&file.0).unwrap() == whole);
        assert_eq!(asked.lock().unwrap().len(), 4);
        assert!(told.is_sorted() && told.last() == Some(&1_000_003));
        // Con todo ya bajado no se pide nada.
        bring(&base, &blob, &file.0, &GO, |_| {}).unwrap();
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[test]
    fn un_corte_cuesta_como_mucho_una_parte() {
        let whole = content(900_000);
        let (blob, stored) = blob(&whole, 300_000);
        let cut = stored.clone();
        // La tercera llega a la mitad, siempre.
        let last = format!("/partes/{}", blob.parts[2].sha256);
        let (base, _) = serve(Box::new(move |path, _| {
            let mut reply = ok(&cut[path]);
            if path == last {
                reply.truncate(reply.len() / 2);
            }
            reply
        }));
        let file = Temp::new("corte");
        let result = bring(&base, &blob, &file.0, &GO, |_| {});
        assert!(matches!(result, Err(Trouble::Network(_) | Trouble::Wrong)), "{result:?}");
        let (base, asked) = serve(Box::new(move |path, _| ok(&stored[path])));
        bring(&base, &blob, &file.0, &GO, |_| {}).unwrap();
        assert!(std::fs::read(&file.0).unwrap() == whole);
        assert_eq!(asked.lock().unwrap().len(), 1, "solo se vuelve a pedir la que faltaba");
    }

    /// Quedó otra versión a medio bajar, o algo que no es ninguna.
    #[test]
    fn lo_que_no_sirve_de_antes_se_sustituye() {
        let whole = content(500_000);
        let (blob, stored) = blob(&whole, 200_000);
        let (base, asked) = serve(Box::new(move |path, _| ok(&stored[path])));
        let file = Temp::new("sustituye");
        std::fs::write(&file.0, [&whole[..200_000], &[7; 900_000]].concat()).unwrap();
        bring(&base, &blob, &file.0, &GO, |_| {}).unwrap();
        assert!(std::fs::read(&file.0).unwrap() == whole);
        assert_eq!(asked.lock().unwrap().len(), 2, "la primera parte ya estaba");
    }

    #[test]
    fn un_servidor_tomado_no_puede_colar_ni_agotar_nada() {
        let whole = content(500_000);
        let (blob, _) = blob(&whole, 250_000);
        let file = Temp::new("tomado");
        // Otra cosa del mismo tamaño, algo sin fin, y una puerta a otro sitio.
        let other = content(250_001)[1..].to_vec();
        let endless = [&b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n"[..], &vec![7u8; 40_000_000]].concat();
        let moved = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/malo\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n";
        for (name, reply) in [("otra cosa", ok(&other)), ("sin fin", endless), ("redirigido", moved.into())] {
            let (base, _) = serve(Box::new(move |_, _| reply.clone()));
            let (begun, mut most) = (Instant::now(), 0);
            let result = bring(&base, &blob, &file.0, &GO, |bytes| most = most.max(bytes));
            assert!(matches!(result, Err(Trouble::Wrong | Trouble::Status(302))), "{name}: {result:?}");
            assert!(most <= 250_000, "{name}: acumula {most} bytes de una parte de 250.000");
            assert_eq!(std::fs::metadata(&file.0).unwrap().len(), 0, "{name}: no se guarda nada malo");
            assert!(begun.elapsed() < Duration::from_secs(10), "{name}");
        }
    }

    #[test]
    fn un_tropiezo_del_servidor_se_supera_solo() {
        let whole = content(100_000);
        let (blob, stored) = blob(&whole, 100_000);
        let busy = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (base, asked) = serve(Box::new(move |path, turn| match turn {
            1 => busy.into(),
            2 => Vec::new(),
            _ => ok(&stored[path]),
        }));
        let file = Temp::new("tropiezo");
        bring(&base, &blob, &file.0, &GO, |_| {}).unwrap();
        assert_eq!(asked.lock().unwrap().len(), 3);
    }

    #[test]
    fn se_puede_cancelar_a_mitad() {
        let whole = content(3_000_000);
        let (blob, stored) = blob(&whole, 1_000_000);
        let (base, _) = serve(Box::new(move |path, _| ok(&stored[path])));
        let (file, stop) = (Temp::new("cancelar"), AtomicBool::new(false));
        let told = |bytes| stop.store(bytes > 1_200_000, Ordering::Relaxed);
        let result = bring(&base, &blob, &file.0, &stop, told);
        assert!(matches!(result, Err(Trouble::Stopped)), "{result:?}");
        assert_eq!(std::fs::metadata(&file.0).unwrap().len(), 1_000_000, "lo entero se conserva");
    }

    #[test]
    fn sin_cifrar_solo_en_este_equipo() {
        for url in ["http://example.com/x", "ftp://x", "file:///c:/x", "", "https://x:0x1/", "x"] {
            assert!(matches!(get(url, 10, &GO), Err(Trouble::Wrong)), "{url}");
        }
        assert_eq!(split("https://a.b/c/d"), Some((true, "a.b", 443, "/c/d")));
        assert_eq!(split("http://127.0.0.1:8797"), Some((false, "127.0.0.1", 8797, "/")));
    }

    #[test]
    fn sin_nadie_al_otro_lado_falla_pronto() {
        let begun = Instant::now();
        assert!(matches!(get("http://127.0.0.1:1/x", 10, &GO), Err(Trouble::Network(_))));
        assert!(begun.elapsed() < Duration::from_secs(12), "{:?}", begun.elapsed());
    }
}
