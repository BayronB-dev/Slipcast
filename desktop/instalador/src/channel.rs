//! La tubería por la que el proceso con permisos cuenta a la ventana cómo va.
//!
//! Va en un solo sentido: el que tiene permisos no escucha nada de quien no los tiene.

use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use windows::core::HSTRING;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE,
};

/// Cabe todo lo que se dice en una instalación: quien escribe nunca espera a que la ventana lea.
const ROOM: u32 = 64 * 1024;

/// Así llega también a la página, con `kind` para distinguirlos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Message {
    Progress {
        text: String,
        percent: u8,
    },
    Done {
        /// Lo que queda por saber: qué se borrará más tarde, o qué hay que borrar a mano.
        note: Option<String>,
    },
    /// El usuario no dio permiso. Solo lo dice la ventana.
    Refused,
    Failed {
        text: String,
        detail: Option<String>,
        aftermath: Aftermath,
    },
}

impl Message {
    pub fn done() -> Self {
        Self::Done { note: None }
    }

    pub fn failed(text: &str, detail: Option<String>, aftermath: Aftermath) -> Self {
        Self::Failed { text: text.into(), detail, aftermath }
    }
}

/// Cómo quedó el PC tras un fallo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aftermath {
    Untouched,
    Kept,
    Damaged,
}

fn path(name: &str) -> String {
    format!(r"\\.\pipe\slipcast-instalador-{name}")
}

/// El extremo de la ventana.
pub struct Listener {
    name: String,
    pipe: File,
}

impl Listener {
    pub fn new() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let pipe = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(path(&name)),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                ROOM,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { name, pipe: unsafe { File::from_raw_handle(pipe.0) } })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Entrega cada mensaje y vuelve cuando el otro extremo se cierra.
    pub fn listen(self, mut deliver: impl FnMut(Message)) {
        // Si falla es porque ya se conectó, o ya se fue y dejó algo escrito: en ambos casos se lee.
        let _ = unsafe { ConnectNamedPipe(HANDLE(self.pipe.as_raw_handle()), None) };
        for line in BufReader::new(self.pipe).lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str(&line) {
                deliver(message);
            }
        }
    }
}

/// Hace que [`Listener::listen`] deje de esperar a alguien que ya no se va a conectar.
pub fn give_up(name: &str) {
    let _ = OpenOptions::new().write(true).open(path(name));
}

/// El extremo del proceso con permisos. Sin nadie al otro lado, el trabajo sigue igual.
pub struct Speaker(Option<File>);

impl Speaker {
    pub fn connect(name: Option<&str>) -> Self {
        let valid = |name: &&str| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit());
        Self(name.filter(valid).and_then(|name| {
            OpenOptions::new()
                .write(true)
                // La ventana puede saber quién soy, pero no actuar con mis permisos.
                .security_qos_flags(SECURITY_IDENTIFICATION.0)
                .open(path(name))
                .ok()
        }))
    }

    /// El proceso que escucha.
    pub fn window(&self) -> Option<u32> {
        let mut pid = 0;
        let pipe = HANDLE(self.0.as_ref()?.as_raw_handle());
        unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) }.ok().map(|()| pid)
    }

    pub fn say(&mut self, message: &Message) {
        let Some(pipe) = &mut self.0 else { return };
        let line = serde_json::to_string(message).unwrap_or_default() + "\n";
        if pipe.write_all(line.as_bytes()).is_err() {
            self.0 = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::thread;
    use std::time::Duration;

    fn listen() -> (String, mpsc::Receiver<Message>) {
        let listener = Listener::new().unwrap();
        let (sender, messages) = mpsc::channel();
        let name = listener.name().to_owned();
        thread::spawn(move || listener.listen(|message| sender.send(message).unwrap()));
        (name, messages)
    }

    /// Lo que llegó hasta que se cerró el otro extremo. Si nadie se conecta, la tubería espera sin fin.
    fn until_closed(messages: &mpsc::Receiver<Message>) -> Vec<Message> {
        let next = || match messages.recv_timeout(Duration::from_secs(10)) {
            Ok(message) => Some(message),
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => panic!("la tubería sigue esperando"),
        };
        std::iter::from_fn(next).collect()
    }

    #[test]
    fn llegan_todos_los_mensajes_en_orden() {
        let (name, messages) = listen();
        let mut speaker = Speaker::connect(Some(&name));
        assert_eq!(speaker.window(), Some(std::process::id()));
        let sent: Vec<Message> = (0..=100)
            .map(|percent| Message::Progress { text: "Copiando «archivos»\n".into(), percent })
            .chain([
                Message::Failed { text: "x".into(), detail: None, aftermath: Aftermath::Kept },
                Message::Done { note: Some("Windows borrará «algo»".into()) },
            ])
            .collect();
        sent.iter().for_each(|message| speaker.say(message));
        drop(speaker);
        assert_eq!(until_closed(&messages), sent);
    }

    #[test]
    fn quien_trabaja_no_espera_a_la_ventana() {
        let listener = Listener::new().unwrap();
        let mut speaker = Speaker::connect(Some(listener.name()));
        for percent in 0..=100 {
            speaker.say(&Message::Progress { text: "Poniendo Slipcast en marcha".into(), percent });
        }
        drop(listener);
        speaker.say(&Message::done());
        speaker.say(&Message::done());
    }

    #[test]
    fn se_puede_dejar_de_esperar() {
        let (name, messages) = listen();
        give_up(&name);
        assert_eq!(until_closed(&messages), []);
        give_up(&name);
    }

    #[test]
    fn solo_se_conecta_a_su_ventana() {
        for name in [None, Some(""), Some(r"..\slipcast-interfaz"), Some("slipcast-interfaz")] {
            assert!(Speaker::connect(name).0.is_none());
        }
        let (name, _messages) = listen();
        let _first = Speaker::connect(Some(&name));
        assert!(Speaker::connect(Some(&name)).0.is_none(), "un solo sitio");
    }
}
