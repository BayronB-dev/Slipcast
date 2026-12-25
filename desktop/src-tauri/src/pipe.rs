//! Tubería con nombre que transporta mensajes `u32 LE | postcard`.
//!
//! La E/S es superpuesta a propósito: en una tubería síncrona, la lectura que siempre
//! está pendiente bloquearía las escrituras del mismo manejador.

use mirror_proto::ipc::MAX_IPC_LEN;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::core::{Error, PCWSTR};
use windows::Win32::Foundation::{
    LocalFree, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, IsWellKnownSid, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_WRITE_DATA, PIPE_ACCESS_DUPLEX,
    SECURITY_IMPERSONATION,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_UNLIMITED_INSTANCES,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// Admite un hilo leyendo y otro escribiendo a la vez.
pub struct Pipe(File);

impl Pipe {
    pub fn connect(name: &str) -> io::Result<Self> {
        let mut tries = 0;
        loop {
            match Self::open(name) {
                // El servicio está atendiendo a otro en este instante.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => return result,
            }
        }
    }

    fn open(name: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            // Lo justo: pedir escritura completa incluiría crear otras instancias de la tubería.
            .access_mode((FILE_GENERIC_READ | FILE_WRITE_DATA).0)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            // El servicio abre los archivos que se envían con los permisos de quien los pide.
            .security_qos_flags(SECURITY_IMPERSONATION.0)
            .open(name)?;
        check_owner(&file)?;
        Ok(Self(file))
    }

    /// Extremo servidor con un solo cliente. El de verdad es el servicio; este es para pruebas.
    pub fn serve(name: &str) -> io::Result<Self> {
        let wide: Vec<u16> = OsStr::new(name).encode_wide().chain([0]).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                1 << 16,
                1 << 16,
                0,
                None,
            )
        };
        if handle.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        let pipe = Self(unsafe { File::from_raw_handle(handle.0) });
        match pipe.transfer(|handle, overlapped| unsafe { ConnectNamedPipe(handle, Some(overlapped)) }) {
            Err(e) if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED.to_hresult().0) => Err(e),
            _ => Ok(pipe),
        }
    }

    /// Interrumpe la lectura y la escritura que estén esperando. Las siguientes sí se hacen.
    pub fn interrupt(&self) {
        // Falla si no había ninguna.
        let _ = unsafe { CancelIoEx(HANDLE(self.0.as_raw_handle()), None) };
    }

    /// Echa a quien esté al otro lado, como un servicio que se cae. Solo para pruebas.
    pub fn hang_up(&self) {
        unsafe { DisconnectNamedPipe(HANDLE(self.0.as_raw_handle())) }.expect("extremo servidor");
    }

    /// Espera el siguiente mensaje completo.
    pub fn receive(&self) -> io::Result<Vec<u8>> {
        let mut header = [0; 4];
        self.read_exact(&mut header)?;
        let len = u32::from_le_bytes(header) as usize;
        if len > MAX_IPC_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "mensaje demasiado grande"));
        }
        let mut body = vec![0; len];
        self.read_exact(&mut body)?;
        Ok(body)
    }

    pub fn send(&self, message: &[u8]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(4 + message.len());
        bytes.extend_from_slice(&(message.len() as u32).to_le_bytes());
        bytes.extend_from_slice(message);
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let written = self.transfer(|handle, overlapped| unsafe {
                WriteFile(handle, Some(rest), None, Some(overlapped))
            })?;
            rest = &rest[written.min(rest.len())..];
        }
        Ok(())
    }

    fn read_exact(&self, mut buffer: &mut [u8]) -> io::Result<()> {
        while !buffer.is_empty() {
            let read = self.transfer(|handle, overlapped| unsafe {
                ReadFile(handle, Some(buffer), None, Some(overlapped))
            })?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buffer = &mut buffer[read..];
        }
        Ok(())
    }

    fn transfer(
        &self,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> io::Result<usize> {
        let handle = HANDLE(self.0.as_raw_handle());
        let event = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0) };
        let mut overlapped = OVERLAPPED { hEvent: HANDLE(event.as_raw_handle()), ..Default::default() };
        if let Err(e) = start(handle, &mut overlapped) {
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(e.into());
            }
        }
        let mut moved = 0;
        // Siempre se espera al final: hasta entonces el sistema sigue usando el búfer.
        unsafe { GetOverlappedResult(handle, &overlapped, &mut moved, true) }?;
        Ok(moved as usize)
    }
}

/// Otro usuario del equipo podría abrir la tubería antes que el servicio, hacerse pasar por
/// él y actuar en nombre de quien se conecte. Solo vale la de SYSTEM, los administradores o
/// uno mismo (así corre el servicio durante el desarrollo).
fn check_owner(file: &File) -> io::Result<()> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?;
        let trusted = IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
            || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool()
            || is_current_user(owner)?;
        LocalFree(Some(HLOCAL(descriptor.0)));
        if trusted {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "la tubería no es del servicio de Slipcast"))
        }
    }
}

unsafe fn is_current_user(sid: PSID) -> Result<bool, Error> {
    let mut token = HANDLE::default();
    OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
    let token = OwnedHandle::from_raw_handle(token.0);
    // TOKEN_USER seguido de su SID, que ocupa como mucho 68 bytes.
    let mut buffer = [0u64; 32];
    let mut len = 0;
    GetTokenInformation(
        HANDLE(token.as_raw_handle()),
        TokenUser,
        Some(buffer.as_mut_ptr().cast()),
        size_of_val(&buffer) as u32,
        &mut len,
    )?;
    let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
    Ok(EqualSid(sid, user.User.Sid).is_ok())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    /// Nombre propio de cada prueba: nunca el del servicio real.
    pub(crate) fn test_name() -> String {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        format!(r"\\.\pipe\slipcast-prueba-{:016x}", u64::from_ne_bytes(random))
    }

    /// Los dos extremos de una tubería: servidor y cliente.
    pub(crate) fn pair() -> (Pipe, Pipe) {
        let name = test_name();
        let server = thread::spawn({
            let name = name.clone();
            move || Pipe::serve(&name).unwrap()
        });
        let client = connect_retrying(&name);
        (server.join().unwrap(), client)
    }

    fn connect_retrying(name: &str) -> Pipe {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            match Pipe::connect(name) {
                Ok(pipe) => return pipe,
                Err(e) if Instant::now() > limit => panic!("no conecta: {e}"),
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[test]
    fn los_mensajes_llegan_enteros_y_en_orden() {
        let (server, client) = pair();
        let sizes = [0, 1, 3, 4096, 65_536, 65_537, 700_000];
        let sender = thread::spawn(move || {
            for (i, size) in sizes.into_iter().enumerate() {
                server.send(&vec![i as u8; size]).unwrap();
            }
            server
        });
        for (i, size) in sizes.into_iter().enumerate() {
            assert_eq!(client.receive().unwrap(), vec![i as u8; size]);
        }
        drop(sender.join().unwrap());
        assert!(client.receive().is_err(), "el otro extremo se cerró");
    }

    #[test]
    fn se_puede_escribir_con_una_lectura_pendiente() {
        let (server, client) = pair();
        let client = Arc::new(client);
        let reader = thread::spawn({
            let client = client.clone();
            move || client.receive().unwrap()
        });
        // Tiempo de sobra para que la lectura ya esté esperando.
        thread::sleep(Duration::from_millis(100));
        let (done, finished) = crossbeam_channel::bounded(1);
        thread::spawn(move || done.send(client.send(b"hola")));
        finished
            .recv_timeout(Duration::from_secs(10))
            .expect("la lectura pendiente bloqueó la escritura")
            .unwrap();
        assert_eq!(server.receive().unwrap(), b"hola");
        server.send(b"adi\xF3s").unwrap();
        assert_eq!(reader.join().unwrap(), b"adi\xF3s");
    }

    #[test]
    fn una_longitud_absurda_no_reserva_memoria() {
        let (server, client) = pair();
        talk_nonsense(&server);
        assert_eq!(client.receive().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// Solo la cabecera de un mensaje, que anuncia más de lo que cabe.
    pub(crate) fn talk_nonsense(server: &Pipe) {
        server.transfer(|h, o| unsafe { WriteFile(h, Some(&[0xFF; 4]), None, Some(o)) }).unwrap();
    }

    #[test]
    fn sin_servicio_falla_enseguida() {
        assert_eq!(Pipe::connect(&test_name()).err().unwrap().kind(), io::ErrorKind::NotFound);
    }
}
