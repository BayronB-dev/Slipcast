//! Lo que depende del sistema operativo.

use std::io;
use std::marker::PhantomData;
use std::net::UdpSocket;
use std::time::Duration;

/// Mientras exista, el hilo que lo creó tiene prioridad y el sistema mide las esperas
/// de milisegundo en milisegundo.
pub(crate) struct Urgent(PhantomData<*const ()>);

impl Urgent {
    pub fn new() -> Self {
        set(true);
        Self(PhantomData)
    }
}

impl Drop for Urgent {
    fn drop(&mut self) {
        set(false);
    }
}

#[cfg(windows)]
fn set(urgent: bool) {
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Threading::*;
    let priority = if urgent { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_NORMAL };
    unsafe {
        let _ = if urgent { timeBeginPeriod(1) } else { timeEndPeriod(1) };
        if let Err(e) = SetThreadPriority(GetCurrentThread(), priority) {
            log::debug!("no se pudo cambiar la prioridad del hilo de red: {e}");
        }
    }
}

/// La prioridad que Android da a los hilos de video.
#[cfg(unix)]
fn set(urgent: bool) {
    let nice = if urgent { -10 } else { 0 };
    // Con 0 se refiere al hilo que llama.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) } != 0 {
        log::debug!("no se pudo cambiar la prioridad del hilo de red");
    }
}

/// Tiempo que el equipo ha pasado suspendido desde que arrancó. En Android el reloj con
/// el que se mide todo lo demás se detiene mientras tanto, y al despertar parecería que
/// las conexiones siguen como estaban.
#[cfg(unix)]
pub(crate) fn time_asleep() -> Duration {
    let read = |clock| {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `ts` recibe el resultado.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    };
    read(libc::CLOCK_BOOTTIME).saturating_sub(read(libc::CLOCK_MONOTONIC))
}

/// En Windows el reloj sigue contando.
#[cfg(windows)]
pub(crate) fn time_asleep() -> Duration {
    Duration::ZERO
}

/// Windows avisa de que un envío no encontró a nadie haciendo fallar la siguiente
/// lectura, aunque sea de otro equipo.
#[cfg(windows)]
pub(crate) fn ignore_unreachable(socket: &UdpSocket) {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{WSAIoctl, SIO_UDP_CONNRESET, SIO_UDP_NETRESET, SOCKET};
    let off = 0u32;
    for option in [SIO_UDP_CONNRESET, SIO_UDP_NETRESET] {
        let mut returned = 0;
        // SAFETY: `off` y `returned` viven hasta que vuelve la llamada, que es síncrona.
        unsafe {
            let handle = SOCKET(socket.as_raw_socket() as usize);
            let input = Some((&raw const off).cast());
            WSAIoctl(handle, option, input, 4, None, 0, &mut returned, None, None);
        }
    }
}

#[cfg(unix)]
pub(crate) fn ignore_unreachable(_socket: &UdpSocket) {}

/// Por qué tarjeta de red sale desde ahora lo que envíe este socket de IPv4; con 0, por la que elija el
/// sistema. No pide permisos.
#[cfg(unix)]
pub(crate) fn set_exit(socket: &UdpSocket, index: u32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // El sistema lo espera en el orden de la red.
    let index = index.to_be();
    let size = size_of_val(&index) as libc::socklen_t;
    // SAFETY: `index` vive hasta que vuelve la llamada.
    let result = unsafe {
        let value = (&raw const index).cast();
        libc::setsockopt(socket.as_raw_fd(), libc::IPPROTO_IP, libc::IP_UNICAST_IF, value, size)
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub(crate) fn set_exit(_socket: &UdpSocket, _index: u32) -> io::Result<()> {
    Ok(())
}
