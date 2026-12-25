//! Conexión con el servicio: se mantiene sola y avisa cuando va y viene.

use crate::pipe::Pipe;
use crossbeam_channel::{bounded, Sender, TrySendError};
use mirror_proto::ipc::{UiEvent, UiRequest};
use parking_lot::Mutex;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const RETRY: Duration = Duration::from_secs(1);
/// Si el servicio no lee, más vale perder movimientos del ratón que acumularlos.
const MAX_QUEUED: usize = 512;

pub enum LinkEvent {
    /// La tubería se abrió y se pidió el estado. Lo que se hacía con el servicio anterior,
    /// este no lo sabe.
    Connected,
    /// Se perdió la conexión o no se pudo abrir. Se repite en cada intento fallido.
    Down(io::Error),
    Message(Box<UiEvent>),
}

#[derive(Clone)]
pub struct ServiceLink {
    outbox: Arc<Mutex<Option<Sender<UiRequest>>>>,
    /// El servicio no lee. Se anota una vez por conexión: con el ratón en marcha llenaría el
    /// registro.
    clogged: Arc<AtomicBool>,
}

impl ServiceLink {
    /// `sink` corre en el hilo que lee: debe volver enseguida.
    pub fn spawn(pipe_name: String, sink: impl FnMut(LinkEvent) + Send + 'static) -> io::Result<Self> {
        let link = Self { outbox: Arc::default(), clogged: Arc::default() };
        let worker = link.clone();
        thread::Builder::new().name("servicio".into()).spawn(move || worker.run(&pipe_name, sink))?;
        Ok(link)
    }

    /// `false` si el servicio no está. Lo pedido no se guarda para después: un clic de hace
    /// un minuto no debe ejecutarse al volver la conexión.
    pub fn send(&self, request: UiRequest) -> bool {
        match self.outbox.lock().as_ref().map(|outbox| outbox.try_send(request)) {
            Some(Ok(())) => true,
            Some(Err(TrySendError::Full(_))) => {
                if !self.clogged.swap(true, Ordering::Relaxed) {
                    log::warn!("el servicio no está leyendo; se descartan órdenes");
                }
                false
            }
            Some(Err(TrySendError::Disconnected(_))) | None => false,
        }
    }

    fn run(&self, pipe_name: &str, mut sink: impl FnMut(LinkEvent)) {
        crate::raise_priority();
        loop {
            let error = match Pipe::connect(pipe_name) {
                Ok(pipe) => self.serve(Arc::new(pipe), &mut sink),
                Err(e) => e,
            };
            sink(LinkEvent::Down(error));
            thread::sleep(RETRY);
        }
    }

    /// Atiende una conexión hasta que se corta y devuelve el motivo.
    fn serve(&self, pipe: Arc<Pipe>, sink: &mut impl FnMut(LinkEvent)) -> io::Error {
        let (outbox, requests) = bounded(MAX_QUEUED);
        let _ = outbox.send(UiRequest::Subscribe);
        let writer = thread::spawn({
            let pipe = pipe.clone();
            move || {
                crate::raise_priority();
                for request in requests {
                    if pipe.send(&mirror_proto::encode(&request)).is_err() {
                        break;
                    }
                }
            }
        });
        self.clogged.store(false, Ordering::Relaxed);
        *self.outbox.lock() = Some(outbox);
        sink(LinkEvent::Connected);
        let error = loop {
            match pipe.receive().map(|bytes| mirror_proto::decode(&bytes)) {
                Ok(Ok(event)) => sink(LinkEvent::Message(Box::new(event))),
                Ok(Err(e)) => log::warn!("mensaje del servicio que no se entiende: {e}"),
                Err(e) => break e,
            }
        };
        *self.outbox.lock() = None;
        // Si el servicio sigue ahí pero no lee, una escritura a medias no terminaría nunca.
        while !writer.is_finished() {
            pipe.interrupt();
            thread::sleep(Duration::from_millis(5));
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe::tests::{talk_nonsense, test_name};
    use crossbeam_channel::{unbounded, Receiver};
    use mirror_proto::session::{InputEvent, StreamEndReason};
    use mirror_proto::DeviceId;

    fn link(name: &str) -> (ServiceLink, Receiver<LinkEvent>) {
        let (tx, rx) = unbounded();
        (ServiceLink::spawn(name.to_owned(), move |event| drop(tx.send(event))).unwrap(), rx)
    }

    fn next(events: &Receiver<LinkEvent>) -> LinkEvent {
        events.recv_timeout(Duration::from_secs(10)).expect("no llegó ningún aviso")
    }

    fn wait_connected(events: &Receiver<LinkEvent>) {
        while !matches!(next(events), LinkEvent::Connected) {}
    }

    fn request(server: &Pipe) -> UiRequest {
        mirror_proto::decode(&server.receive().unwrap()).unwrap()
    }

    #[test]
    fn se_suscribe_y_habla_en_ambos_sentidos() {
        let name = test_name();
        let (link, events) = link(&name);
        assert!(matches!(next(&events), LinkEvent::Down(_)), "aún no hay servicio");
        assert!(!link.send(UiRequest::BeginPairing { cable: false }), "sin servicio no se guarda nada");

        let server = Pipe::serve(&name).unwrap();
        wait_connected(&events);
        assert_eq!(request(&server), UiRequest::Subscribe);

        let id = DeviceId([7; 16]);
        let typed = UiRequest::PhoneInput { id, events: vec![InputEvent::Text("ñandú 🙂".into())] };
        assert!(link.send(typed.clone()));
        assert_eq!(request(&server), typed);

        let ended = UiEvent::PhoneEnded { id, reason: StreamEndReason::Failed };
        server.send(&mirror_proto::encode(&ended)).unwrap();
        let LinkEvent::Message(event) = next(&events) else { panic!("se esperaba un mensaje") };
        assert_eq!(*event, ended);
    }

    #[test]
    fn si_el_servicio_se_reinicia_vuelve_sola() {
        let name = test_name();
        let (link, events) = link(&name);
        for _ in 0..2 {
            let server = Pipe::serve(&name).unwrap();
            wait_connected(&events);
            assert_eq!(request(&server), UiRequest::Subscribe, "cada conexión empieza de cero");
            drop(server);
            assert!(matches!(next(&events), LinkEvent::Down(_)));
            assert!(!link.send(UiRequest::CancelPower));
        }
    }

    #[test]
    fn un_servicio_que_desvaria_y_no_lee_no_la_deja_colgada() {
        let name = test_name();
        let (link, events) = link(&name);
        let server = Pipe::serve(&name).unwrap();
        wait_connected(&events);
        // Llena la tubería hasta que la escritura se queda esperando.
        let id = DeviceId([7; 16]);
        let long = UiRequest::PhoneInput { id, events: vec![InputEvent::Text("x".repeat(100_000))] };
        while link.send(long.clone()) {}
        talk_nonsense(&server);
        assert!(matches!(next(&events), LinkEvent::Down(e) if e.kind() == io::ErrorKind::InvalidData));
        let again = Pipe::serve(&name).unwrap();
        wait_connected(&events);
        assert_eq!(request(&again), UiRequest::Subscribe);
    }

    #[test]
    fn un_mensaje_incomprensible_no_corta_la_conexion() {
        let name = test_name();
        let (_link, events) = link(&name);
        let server = Pipe::serve(&name).unwrap();
        wait_connected(&events);
        server.send(&[0xFF; 40]).unwrap();
        server.send(&[]).unwrap();
        server.send(&mirror_proto::encode(&UiEvent::Error { text: "sigue".into() })).unwrap();
        let LinkEvent::Message(event) = next(&events) else { panic!("se cortó") };
        assert_eq!(*event, UiEvent::Error { text: "sigue".into() });
    }
}
