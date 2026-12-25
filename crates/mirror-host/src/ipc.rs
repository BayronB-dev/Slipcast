//! Tuberías con nombre entre los procesos de Slipcast.
//!
//! Cada mensaje es `longitud u32 LE | postcard`. Un hilo lee y otro escribe a la vez,
//! con E/S superpuesta: en una tubería síncrona, una lectura en espera bloquea las
//! escrituras del mismo manejador.
//!
//! Lo que espera a salir está en una cola acotada. Si el otro lado se atrasa se
//! descarta el video, que envejece; la entrada y las órdenes, nunca.

use crate::win::{current_user_sid, os_error, own, raw, wait_any, Event, SecurityDescriptor, SYSTEM_SID};
use mirror_proto::ipc::{FromAgent, ToAgent, UiEvent, UiRequest, MAX_IPC_LEN};
use parking_lot::{Condvar, Mutex};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::VecDeque;
use std::io;
use std::marker::PhantomData;
use std::os::windows::io::OwnedHandle;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::*;
use windows::Win32::Security::RevertToSelf;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_BUFFER: u32 = 256 * 1024;
/// Leer y escribir, sin el permiso de crear otra instancia de la tubería (0x4), con el
/// que cualquiera podría hacerse pasar por el servicio. `GENERIC_WRITE` lo incluye.
const CLIENT_ACCESS: u32 = (FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0) & !FILE_CREATE_PIPE_INSTANCE.0;
/// Cuadros en espera a partir de los cuales ya no vale la pena enviarlos.
const MAX_VIDEO: usize = 12;
const MAX_AUDIO: usize = 30;
/// Mensajes imprescindibles sin leer: con tantos, el otro lado está colgado.
const MAX_CONTROL: usize = 20_000;
const MAX_CONTROL_BYTES: usize = 64 * 1024 * 1024;

/// Un extremo conectado. Se puede leer y escribir a la vez desde dos hilos.
pub struct Pipe {
    handle: OwnedHandle,
    closed: Event,
}

impl Pipe {
    fn new(handle: HANDLE) -> io::Result<Self> {
        Ok(Self { handle: own(handle), closed: Event::manual()? })
    }

    /// Despierta a quien esté leyendo o escribiendo; ya no se puede usar más.
    pub fn close(&self) {
        self.closed.set();
    }

    /// Solo desde un hilo a la vez.
    pub fn read<M: DeserializeOwned>(&self, buffer: &mut Vec<u8>) -> io::Result<M> {
        let mut length = [0; 4];
        self.fill(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length > MAX_IPC_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "mensaje de tamaño imposible"));
        }
        buffer.resize(length, 0);
        self.fill(buffer)?;
        mirror_proto::decode(buffer).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn fill(&self, mut buffer: &mut [u8]) -> io::Result<()> {
        while !buffer.is_empty() {
            let handle = raw(&self.handle);
            let read =
                self.overlapped(|io| unsafe { ReadFile(handle, Some(&mut *buffer), None, Some(io)) })?;
            if read == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            buffer = &mut std::mem::take(&mut buffer)[read..];
        }
        Ok(())
    }

    /// Solo desde un hilo a la vez.
    fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let handle = raw(&self.handle);
            let written = self.overlapped(|io| unsafe { WriteFile(handle, Some(bytes), None, Some(io)) })?;
            bytes = &bytes[written.min(bytes.len())..];
        }
        Ok(())
    }

    /// Hace una operación y espera a que termine o a que se cierre la tubería.
    fn overlapped(
        &self,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> io::Result<usize> {
        thread_local! {
            static DONE: Option<Event> = Event::manual().ok();
        }
        DONE.with(|done| {
            let done = done.as_ref().ok_or(io::ErrorKind::OutOfMemory)?;
            finish(&self.handle, done, &[self.closed.raw()], None, start)
                .and_then(|count| count.ok_or(io::ErrorKind::ConnectionAborted.into()))
        })
    }

    /// Proceso que abrió el otro extremo de una tubería servida por este.
    pub fn client_pid(&self) -> io::Result<u32> {
        let mut pid = 0;
        unsafe { GetNamedPipeClientProcessId(raw(&self.handle), &mut pid) }.map_err(os_error)?;
        Ok(pid)
    }

    /// Hace algo con la identidad y los permisos de quien está al otro lado, que
    /// debe haber enviado ya algún mensaje. Afecta solo al hilo actual.
    pub fn as_client<T>(&self, action: impl FnOnce() -> T) -> io::Result<T> {
        struct Revert;
        impl Drop for Revert {
            fn drop(&mut self) {
                // Seguir con la identidad de otro sería peor que terminar.
                if unsafe { RevertToSelf() }.is_err() {
                    std::process::abort();
                }
            }
        }
        unsafe { ImpersonateNamedPipeClient(raw(&self.handle)) }.map_err(os_error)?;
        let _revert = Revert;
        Ok(action())
    }
}

/// Espera el final de una operación superpuesta. Si antes se enciende alguna de
/// `stops` o vence el plazo, la cancela y devuelve `None`.
fn finish(
    handle: &OwnedHandle,
    done: &Event,
    stops: &[HANDLE],
    timeout: Option<Duration>,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> io::Result<Option<usize>> {
    let mut io = OVERLAPPED { hEvent: done.raw(), ..Default::default() };
    let mut stopped = false;
    match start(&mut io) {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {
            let signals: Vec<HANDLE> = stops.iter().copied().chain([done.raw()]).collect();
            if wait_any(&signals, timeout) != Some(stops.len()) {
                stopped = true;
                let _ = unsafe { CancelIoEx(raw(handle), Some(&io)) };
            }
        }
        Err(error) => return Err(os_error(error)),
    }
    let mut count = 0;
    // Windows escribe en `io` hasta que la operación termina, también si se cancela.
    let result = unsafe { GetOverlappedResult(raw(handle), &io, &mut count, true) };
    match result {
        // Pudo terminar justo al cancelarla: entonces sí ocurrió.
        Ok(()) => Ok(Some(count as usize)),
        Err(_) if stopped => Ok(None),
        Err(error) => Err(os_error(error)),
    }
}

/// Quién puede conectarse a una tubería.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// SYSTEM y la cuenta que ejecuta este proceso, que en el servicio es la misma.
    Private,
    /// Además, quien tenga sesión iniciada en este equipo. Nadie desde la red.
    Interactive,
}

impl Access {
    fn sddl(self) -> io::Result<String> {
        let own = current_user_sid()?;
        let mut sddl = format!("D:P(D;;GA;;;NU)(A;;GA;;;{SYSTEM_SID})");
        if own != SYSTEM_SID {
            sddl += &format!("(A;;GA;;;{own})");
        }
        if self == Self::Interactive {
            sddl += &format!("(A;;{CLIENT_ACCESS:#x};;;IU)");
        }
        Ok(sddl)
    }
}

/// Extremo que espera conexiones.
pub struct Listener {
    name: HSTRING,
    security: SecurityDescriptor,
    /// La que está esperando a alguien; siempre hay una.
    next: Pipe,
    accepted: Event,
}

impl Listener {
    /// Falla si otro proceso ya usa ese nombre.
    pub fn bind(name: &str, access: Access) -> io::Result<Self> {
        let security = SecurityDescriptor::from_sddl(&access.sddl()?)?;
        let name = HSTRING::from(name);
        let next = instance(&name, &security, true)?;
        Ok(Self { name, security, next, accepted: Event::manual()? })
    }

    /// Espera a que alguien se conecte. `None` si antes se enciende alguna de
    /// `stops` o vence el plazo.
    pub fn accept(&mut self, stops: &[HANDLE], timeout: Option<Duration>) -> io::Result<Option<Pipe>> {
        let connected = self.wait(stops, timeout);
        if let Ok(false) = connected {
            return Ok(None);
        }
        // Si se conectó y se fue enseguida, esa instancia tampoco sirve ya.
        let used = std::mem::replace(&mut self.next, instance(&self.name, &self.security, false)?);
        connected.map(|_| Some(used))
    }

    /// Lo mismo para una única conexión: después nadie más podrá usar el nombre.
    pub fn accept_only(self, stops: &[HANDLE], timeout: Option<Duration>) -> io::Result<Option<Pipe>> {
        Ok(self.wait(stops, timeout)?.then_some(self.next))
    }

    fn wait(&self, stops: &[HANDLE], timeout: Option<Duration>) -> io::Result<bool> {
        let handle = raw(&self.next.handle);
        let connected = finish(&self.next.handle, &self.accepted, stops, timeout, |io| unsafe {
            ConnectNamedPipe(handle, Some(io))
        });
        match connected {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED.0 as i32) => Ok(true),
            other => Ok(other?.is_some()),
        }
    }
}

fn instance(name: &HSTRING, security: &SecurityDescriptor, first: bool) -> io::Result<Pipe> {
    let mut mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        // Si otro proceso se adelantó con este nombre, mejor saberlo que hablar con él.
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let kind = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    let (limit, buffer) = (PIPE_UNLIMITED_INSTANCES, PIPE_BUFFER);
    let handle =
        unsafe { CreateNamedPipeW(name, mode, kind, limit, buffer, buffer, 0, Some(&security.attributes())) };
    if handle.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Pipe::new(handle)
}

/// Se conecta a una tubería. Si están todas ocupadas espera un momento.
pub fn connect(name: &str) -> io::Result<Pipe> {
    let name = HSTRING::from(name);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (share, flags) = (FILE_SHARE_NONE, FILE_FLAG_OVERLAPPED);
        let opened = unsafe { CreateFileW(&name, CLIENT_ACCESS, share, None, OPEN_EXISTING, flags, None) };
        match opened {
            Ok(handle) => return Pipe::new(handle),
            Err(error) if error.code() == ERROR_PIPE_BUSY.to_hresult() && Instant::now() < deadline => {
                let _ = unsafe { WaitNamedPipeW(&name, 500) };
            }
            Err(error) => return Err(os_error(error)),
        }
    }
}

/// Nombre que nadie puede adivinar.
pub fn random_name() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(format!(r"\\.\pipe\slipcast-{:032x}", u128::from_le_bytes(bytes)))
}

/// Qué se puede hacer con un mensaje si el otro lado se atrasa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Nunca se descarta.
    Control,
    Audio,
    /// Envejece, y cada cuadro necesita al anterior salvo los clave.
    Video {
        keyframe: bool,
    },
}

pub trait Message: Serialize {
    fn class(&self) -> Class {
        Class::Control
    }
}

impl Message for ToAgent {}
impl Message for UiRequest {}

impl Message for FromAgent {
    fn class(&self) -> Class {
        match self {
            Self::Video(packet) => Class::Video { keyframe: packet.keyframe },
            Self::Audio(_) => Class::Audio,
            _ => Class::Control,
        }
    }
}

impl Message for UiEvent {
    fn class(&self) -> Class {
        match self {
            Self::PhoneFrame { frame, .. } => Class::Video { keyframe: frame.keyframe },
            Self::PhoneAudio { .. } => Class::Audio,
            _ => Class::Control,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Queued,
    /// El otro lado va atrasado: se descartó el video en espera, y también este
    /// cuadro si no era clave. El siguiente que llegue no tendrá en qué apoyarse.
    VideoDropped,
    /// Ya no hay nadie al otro lado.
    Closed,
}

/// Lo que espera a salir, en orden.
#[derive(Default)]
struct Queue {
    items: VecDeque<(Class, Vec<u8>)>,
    control_bytes: usize,
}

impl Queue {
    fn push(&mut self, class: Class, bytes: Vec<u8>) -> Sent {
        match class {
            Class::Control => {
                let waiting = self.items.iter().filter(|(class, _)| *class == Class::Control);
                if self.control_bytes > MAX_CONTROL_BYTES
                    || (self.items.len() > MAX_CONTROL && waiting.count() > MAX_CONTROL)
                {
                    return Sent::Closed;
                }
                self.control_bytes += bytes.len();
            }
            Class::Audio => {
                let waiting = self.items.iter().filter(|(class, _)| *class == Class::Audio);
                if waiting.count() >= MAX_AUDIO {
                    // Se oye antes un corte que un sonido atrasado.
                    self.items.retain(|(class, _)| *class != Class::Audio);
                }
            }
            Class::Video { keyframe } => {
                let waiting = self.items.iter().filter(|(class, _)| matches!(class, Class::Video { .. }));
                if waiting.count() >= MAX_VIDEO {
                    self.items.retain(|(class, _)| !matches!(class, Class::Video { .. }));
                    if keyframe {
                        self.items.push_back((class, bytes));
                    }
                    return Sent::VideoDropped;
                }
            }
        }
        self.items.push_back((class, bytes));
        Sent::Queued
    }

    fn pop(&mut self) -> Option<Vec<u8>> {
        let (class, bytes) = self.items.pop_front()?;
        if class == Class::Control {
            self.control_bytes -= bytes.len();
        }
        Some(bytes)
    }
}

struct Outbox {
    state: Mutex<OutboxState>,
    changed: Condvar,
}

#[derive(Default)]
struct OutboxState {
    queue: Queue,
    writing: bool,
    closed: bool,
}

/// Lado que envía de una conexión: encola y vuelve enseguida. Al soltar el último
/// clon se cierra la tubería.
pub struct Sender<M>(Arc<SenderInner>, PhantomData<fn(M)>);

struct SenderInner {
    pipe: Arc<Pipe>,
    outbox: Arc<Outbox>,
}

impl<M> Clone for Sender<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl Drop for SenderInner {
    fn drop(&mut self) {
        self.close();
    }
}

impl SenderInner {
    fn close(&self) {
        self.outbox.state.lock().closed = true;
        self.outbox.changed.notify_all();
        self.pipe.close();
    }
}

impl<M: Message> Sender<M> {
    /// Crea el hilo que escribe.
    pub fn spawn(pipe: Arc<Pipe>, name: &str) -> io::Result<Self> {
        let outbox = Arc::new(Outbox { state: Mutex::default(), changed: Condvar::new() });
        let (writer_pipe, writer_outbox) = (pipe.clone(), outbox.clone());
        std::thread::Builder::new().name(format!("{name}-escribe")).spawn(move || {
            crate::win::raise_priority(THREAD_PRIORITY_HIGHEST);
            write_all(&writer_pipe, &writer_outbox);
        })?;
        Ok(Self(Arc::new(SenderInner { pipe, outbox }), PhantomData))
    }

    pub fn send(&self, message: &M) -> Sent {
        let mut bytes = vec![0; 4];
        bytes = match postcard::to_extend(message, bytes) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::error!("mensaje interno que no se puede escribir: {error}");
                return Sent::Queued;
            }
        };
        let length = bytes.len() - 4;
        if length > MAX_IPC_LEN {
            log::error!("mensaje interno demasiado grande: {length} bytes");
            return Sent::Queued;
        }
        bytes[..4].copy_from_slice(&(length as u32).to_le_bytes());

        let mut state = self.0.outbox.state.lock();
        if state.closed {
            return Sent::Closed;
        }
        let sent = state.queue.push(message.class(), bytes);
        drop(state);
        if sent == Sent::Closed {
            log::warn!("el otro proceso no lee sus mensajes: se corta la conexión");
            self.close();
        }
        self.0.outbox.changed.notify_all();
        sent
    }

    pub fn close(&self) {
        self.0.close();
    }

    /// Espera a que salga todo lo encolado. `false` si no dio tiempo.
    pub fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.0.outbox.state.lock();
        while !state.closed && (state.writing || !state.queue.items.is_empty()) {
            if self.0.outbox.changed.wait_until(&mut state, deadline).timed_out() {
                return false;
            }
        }
        !state.closed
    }
}

fn write_all(pipe: &Pipe, outbox: &Outbox) {
    loop {
        let bytes = {
            let mut state = outbox.state.lock();
            state.writing = false;
            loop {
                if state.closed {
                    return;
                }
                if let Some(bytes) = state.queue.pop() {
                    state.writing = true;
                    break bytes;
                }
                outbox.changed.notify_all();
                outbox.changed.wait(&mut state);
            }
        };
        if let Err(error) = pipe.write(&bytes) {
            log::debug!("se dejó de escribir en la tubería: {error}");
            outbox.state.lock().closed = true;
            outbox.changed.notify_all();
            pipe.close();
            return;
        }
    }
}

/// Entrega cada mensaje que llega hasta que `on_message` devuelve `false` o se
/// corta la conexión. Devuelve por qué terminó; `None` si fue lo primero.
pub fn read_all<M: DeserializeOwned>(
    pipe: &Pipe,
    mut on_message: impl FnMut(M) -> bool,
) -> Option<io::Error> {
    let mut buffer = Vec::new();
    loop {
        match pipe.read(&mut buffer) {
            Ok(message) => {
                if !on_message(message) {
                    return None;
                }
            }
            Err(error) => {
                pipe.close();
                return Some(error);
            }
        }
        // Un mensaje enorme no debe dejar reservada su memoria para siempre.
        if buffer.capacity() > 4 * 1024 * 1024 {
            buffer = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::ipc::VideoPacket;
    use mirror_proto::session::{Codec, InputEvent, KeyCode};
    use std::sync::mpsc::channel;
    use std::thread;

    const LONG: Duration = Duration::from_secs(5);

    /// Los dos extremos: el que sirve y el que se conecta.
    pub fn pair() -> (Arc<Pipe>, Arc<Pipe>) {
        let name = random_name().unwrap();
        let listener = Listener::bind(&name, Access::Private).unwrap();
        let client = thread::spawn(move || connect(&name).unwrap());
        let server = listener.accept_only(&[], Some(LONG)).unwrap().expect("nadie se conectó");
        (Arc::new(server), Arc::new(client.join().unwrap()))
    }

    fn video(frame_id: u32, keyframe: bool, size: usize) -> FromAgent {
        FromAgent::Video(VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us: 1,
            encoded_us: 2,
            data: vec![frame_id as u8; size],
        })
    }

    fn key(n: u16) -> ToAgent {
        ToAgent::Input(vec![InputEvent::Key { code: KeyCode(n), down: true }])
    }

    /// Los dos lados envían a la vez mensajes de tamaños muy distintos.
    #[test]
    fn tuberia_no_mezcla_mensajes() {
        const COUNT: usize = 3000;
        fn text(i: usize) -> String {
            let size = [0, 1, 3, 60, 5_000, 70_000, 300_000][i * 31 % 7] / (1 + i % 5);
            format!("{i}:{}", "ñ".repeat(size))
        }
        fn check(received: impl Fn(usize) -> String) {
            for i in 0..COUNT {
                assert!(received(i) == text(i), "el mensaje {i} llegó alterado o fuera de lugar");
            }
        }
        let (server, client) = pair();
        let to_client = Sender::<ToAgent>::spawn(server.clone(), "servidor").unwrap();
        let to_server = Sender::<FromAgent>::spawn(client.clone(), "cliente").unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                let buffer = std::cell::RefCell::new(Vec::new());
                check(|i| match server.read(&mut buffer.borrow_mut()) {
                    Ok(FromAgent::Clipboard(text)) => text,
                    other => panic!("mensaje {i}: {other:?}"),
                });
            });
            scope.spawn(|| {
                let buffer = std::cell::RefCell::new(Vec::new());
                check(|i| match client.read(&mut buffer.borrow_mut()) {
                    Ok(ToAgent::TypeText(text)) => text,
                    other => panic!("mensaje {i}: {other:?}"),
                });
            });
            scope.spawn(|| {
                for i in 0..COUNT {
                    assert_eq!(to_client.send(&ToAgent::TypeText(text(i))), Sent::Queued);
                    assert!(i % 100 != 0 || to_client.flush(LONG));
                }
            });
            for i in 0..COUNT {
                assert_eq!(to_server.send(&FromAgent::Clipboard(text(i))), Sent::Queued);
                assert!(i % 100 != 0 || to_server.flush(LONG));
            }
        });
    }

    /// En una tubería síncrona, este envío no saldría hasta que llegara algo.
    #[test]
    fn una_lectura_en_espera_no_frena_los_envios() {
        let (server, client) = pair();
        let reader = server.clone();
        let waiting = thread::spawn(move || read_all::<FromAgent>(&reader, |_| true));
        thread::sleep(Duration::from_millis(50));

        let sender = Sender::<ToAgent>::spawn(server, "prueba").unwrap();
        let start = Instant::now();
        sender.send(&ToAgent::Keyframe);
        assert_eq!(client.read::<ToAgent>(&mut Vec::new()).unwrap(), ToAgent::Keyframe);
        assert!(start.elapsed() < Duration::from_millis(50), "{:?}", start.elapsed());

        sender.close();
        assert!(waiting.join().unwrap().is_some(), "cerrar despierta a quien está leyendo");
        assert_eq!(sender.send(&ToAgent::Keyframe), Sent::Closed);
    }

    #[test]
    fn cola_llena_descarta_video_no_entrada() {
        let (server, client) = pair();
        let sender = Sender::<FromAgent>::spawn(client, "prueba").unwrap();
        // Nadie lee: estos cuadros llenan la tubería y después la cola.
        let start = Instant::now();
        let mut dropped = 0;
        for i in 0..200 {
            sender.send(&FromAgent::Pong(i));
            dropped += (sender.send(&video(i as u32, i == 0, 100_000)) == Sent::VideoDropped) as u32;
        }
        assert!(start.elapsed() < Duration::from_secs(1), "enviar no debe esperar: {:?}", start.elapsed());
        assert!(dropped > 5, "descartó {dropped} veces");

        let (mut frames, mut pongs, mut buffer) = (Vec::new(), Vec::new(), Vec::new());
        while pongs.len() < 200 {
            match server.read(&mut buffer).unwrap() {
                FromAgent::Video(packet) => frames.push(packet.frame_id),
                FromAgent::Pong(i) => pongs.push(i),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(pongs, (0..200).collect::<Vec<_>>(), "nada más se pierde ni cambia de orden");
        assert!(frames.is_sorted() && frames.len() <= 20, "{frames:?}");
        assert!(frames.last() > Some(&180), "lo que llega es lo más reciente: {frames:?}");
    }

    #[test]
    fn al_atascarse_solo_sobrevive_un_cuadro_clave() {
        let mut queue = Queue::default();
        let mut push = |keyframe| queue.push(Class::Video { keyframe }, vec![keyframe as u8]);
        for _ in 0..MAX_VIDEO {
            assert_eq!(push(false), Sent::Queued);
        }
        assert_eq!(push(false), Sent::VideoDropped);
        assert_eq!(push(false), Sent::Queued, "la cola vuelve a empezar");
        for _ in 1..MAX_VIDEO {
            assert_eq!(push(false), Sent::Queued);
        }
        assert_eq!(push(true), Sent::VideoDropped);
        assert_eq!(queue.pop(), Some(vec![1]));
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn el_sonido_atrasado_se_corta() {
        let mut queue = Queue::default();
        for i in 0..100 {
            queue.push(Class::Audio, vec![i]);
        }
        let first = queue.pop().unwrap()[0];
        assert!(first >= 70, "sonaría con {} tramas de retraso", 100 - first);
    }

    /// Un proceso colgado no debe consumir la memoria del otro.
    #[test]
    fn si_nadie_lee_nunca_la_conexion_se_corta() {
        let (_server, client) = pair();
        let sender = Sender::<FromAgent>::spawn(client, "prueba").unwrap();
        let text = "x".repeat(1024 * 1024);
        let sent = (0..100).take_while(|_| sender.send(&FromAgent::Clipboard(text.clone())) == Sent::Queued);
        assert!((60..80).contains(&sent.count()));
        assert_eq!(sender.send(&FromAgent::Pong(1)), Sent::Closed);
    }

    #[test]
    fn la_basura_corta_la_conexion_sin_panico() {
        // Una longitud imposible se rechaza sin esperar a que llegue lo que anuncia.
        let huge = (MAX_IPC_LEN as u32 + 1).to_le_bytes();
        for bytes in [huge, [255; 4]] {
            let (server, client) = pair();
            client.write(&bytes).unwrap();
            let read = thread::spawn(move || read_all::<ToAgent>(&server, |_| true));
            let deadline = Instant::now() + LONG;
            while !read.is_finished() {
                assert!(Instant::now() < deadline, "se quedó esperando un mensaje de {bytes:?}");
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(read.join().unwrap().unwrap().kind(), io::ErrorKind::InvalidData);
            drop(client);
        }

        let cases: [&[u8]; 3] = [&[0, 0, 0, 0], &[3, 0, 0, 0, 250, 250, 250], &[9, 0, 0, 0, 1]];
        for bytes in cases {
            let (server, client) = pair();
            client.write(bytes).unwrap();
            drop(client);
            let mut seen = 0;
            let error = read_all::<ToAgent>(&server, |_| {
                seen += 1;
                true
            });
            assert!(error.is_some() && seen == 0, "{bytes:?}");
        }
    }

    #[test]
    fn todo_lo_encolado_sale_antes_de_cerrar_si_se_espera() {
        let (server, client) = pair();
        let sender = Sender::<ToAgent>::spawn(server, "prueba").unwrap();
        let (seen, received) = channel();
        let reader = thread::spawn(move || read_all(&client, |message: ToAgent| seen.send(message).is_ok()));
        for i in 0..500 {
            sender.send(&key(i));
        }
        assert!(sender.flush(LONG));
        drop(sender);
        reader.join().unwrap();
        assert_eq!(received.iter().count(), 500);
    }

    #[test]
    fn el_nombre_no_se_comparte_y_solo_entra_uno() {
        let name = random_name().unwrap();
        let listener = Listener::bind(&name, Access::Private).unwrap();
        assert!(Listener::bind(&name, Access::Private).is_err(), "otro proceso no puede hacerse pasar");
        let first = connect(&name).unwrap();
        let server = listener.accept_only(&[], Some(LONG)).unwrap().unwrap();
        assert_eq!(server.client_pid().unwrap(), std::process::id());
        let again = CreateFile::open(&name);
        assert!(again.is_err(), "ya había alguien");
        drop((first, server));
    }

    struct CreateFile;
    impl CreateFile {
        /// Sin la paciencia de [`connect`].
        fn open(name: &str) -> io::Result<std::fs::File> {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().access_mode(CLIENT_ACCESS).open(name)
        }
    }

    #[test]
    fn varios_se_conectan_y_se_van_sin_estorbarse() {
        let name = random_name().unwrap();
        let mut listener = Listener::bind(&name, Access::Interactive).unwrap();
        let stop = Event::manual().unwrap();
        assert!(listener.accept(&[stop.raw()], Some(Duration::from_millis(20))).unwrap().is_none());
        let clients: Vec<_> = (0..3)
            .map(|_| {
                let client = CreateFile::open(&name).unwrap();
                (client, listener.accept(&[stop.raw()], Some(LONG)).unwrap().unwrap())
            })
            .collect();
        assert_eq!(clients.len(), 3);
        // Entra y se va antes de que nadie la atienda.
        drop(CreateFile::open(&name).unwrap());
        let _ = listener.accept(&[stop.raw()], Some(LONG));
        let client = CreateFile::open(&name).unwrap();
        assert!(listener.accept(&[stop.raw()], Some(LONG)).unwrap().is_some());
        drop(client);

        stop.set();
        assert!(listener.accept(&[stop.raw()], None).unwrap().is_none(), "se puede dejar de esperar");
    }
}
