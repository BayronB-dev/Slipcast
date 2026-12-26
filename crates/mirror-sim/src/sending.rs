//! Lo que la persona comparte desde el celular. Lo envía [`mirror_core::sending`], el mismo de la app.

use crate::{Phone, PATIENCE};
use anyhow::{bail, ensure, Context, Result};
use crossbeam_channel::{after, select, Receiver, Sender};
use mirror_core::sending::{Effect, Outgoing, SendEnd, SendEvent, Sending};
use mirror_core::{Command, Endpoint, Event};
use mirror_proto::session::MAX_SHARED_TEXT;
use mirror_proto::signal::SessionWant;
use mirror_proto::DeviceId;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Instant;

/// Extremo de los envíos, y lo que van contando.
pub(crate) struct Sharing {
    sending: Sending,
    pub told: Receiver<SendEvent>,
    endpoint: Arc<OnceLock<Weak<Endpoint>>>,
    /// Cuántas cosas ha enviado, y cómo terminaron las que nadie ha preguntado todavía.
    count: u32,
    ended: HashMap<u32, SendEnd>,
}

impl Sharing {
    pub fn new() -> Result<Self> {
        let (tell, told) = crossbeam_channel::unbounded();
        let endpoint: Arc<OnceLock<Weak<Endpoint>>> = Arc::default();
        let link = endpoint.clone();
        let sending = Sending::spawn(move |effect| match effect {
            Effect::Send(peer, msg) => {
                if let Some(endpoint) = link.get().and_then(Weak::upgrade) {
                    endpoint.send(Command::Bulk { peer, msg });
                }
            }
            Effect::Event(event) => _ = tell.send(event),
        })?;
        Ok(Self { sending, told, endpoint, count: 0, ended: HashMap::new() })
    }

    /// Por dónde salen. Antes de esto no hay conexión que valga.
    pub fn link(&self, endpoint: &Arc<Endpoint>) {
        let _ = self.endpoint.set(Arc::downgrade(endpoint));
    }

    /// Reparte lo que llega de la red como el celular de verdad: lo que contesta a un envío se queda aquí, y lo demás
    /// sigue a `rest`. Corre en el hilo de la red.
    pub fn router(&self, rest: Sender<Event>) -> impl Fn(Event) + Send + 'static {
        let sending = self.sending.clone();
        move |event| {
            let event = match event {
                Event::Bulk { peer, msg } => match sending.answer(peer, msg) {
                    Some(msg) => Event::Bulk { peer, msg },
                    None => return,
                },
                event => event,
            };
            let (connected, gone) = match &event {
                Event::Connected { peer, .. } => (Some(*peer), None),
                Event::Disconnected { peer, .. } | Event::PeerGone { peer, .. } => (None, Some(*peer)),
                _ => (None, None),
            };
            connected.into_iter().for_each(|peer| sending.connected(peer));
            let _ = rest.send(event);
            gone.into_iter().for_each(|peer| sending.gone(peer));
        }
    }

    fn next(&mut self) -> u32 {
        self.count += 1;
        self.count
    }
}

impl Phone {
    /// Conecta con ese PC sin pedirle nada, como la app cuando solo tiene algo que enviar. Al terminar hay que colgar con
    /// [`Self::leave`].
    pub fn visit(&mut self, pc: DeviceId) -> Result<()> {
        self.endpoint.send(Command::Connect { peer: pc, want: SessionWant::default(), view: None });
        let limit = Instant::now() + PATIENCE;
        while let Some(event) = self.next_event(limit)? {
            match event {
                Event::Connected { peer, .. } if peer == pc => return Ok(()),
                Event::Disconnected { reason, .. } => bail!("el PC no contesta: {reason:?}"),
                event => self.note(event)?,
            }
        }
        bail!("el PC no terminó de conectar a tiempo");
    }

    pub fn leave(&mut self, pc: DeviceId) {
        self.endpoint.send(Command::Disconnect { peer: pc });
    }

    /// Envía un archivo a un PC al que está conectado, y espera a que lo tenga entero o a que se sepa por qué no.
    pub fn send_file(&mut self, pc: DeviceId, path: &Path) -> Result<SendEnd> {
        let id = self.share_file(pc, path)?;
        self.shared(id)
    }

    /// Lo deja en el portapapeles de un PC al que está conectado.
    pub fn send_text(&mut self, pc: DeviceId, text: &str) -> Result<SendEnd> {
        let id = self.share_text(pc, text)?;
        self.shared(id)
    }

    /// Lo pone en la fila y no espera. El número vale para [`Self::shared`] y [`Self::stop_sharing`].
    pub fn share_file(&mut self, pc: DeviceId, path: &Path) -> Result<u32> {
        let mut file = File::open(path).with_context(|| format!("no se puede leer {}", path.display()))?;
        let size = file.metadata()?.len();
        let name = path.file_name().context("un archivo sin nombre")?.to_string_lossy().into_owned();
        let source = move |data: &mut [u8], offset| {
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(data)
        };
        Ok(self.share(pc, Outgoing { name, size, source: Box::new(source) }))
    }

    /// Lo mismo con algo que no es un archivo de este equipo.
    pub fn share(&mut self, pc: DeviceId, file: Outgoing) -> u32 {
        let id = self.sharing.next();
        self.sharing.sending.file(pc, id, file);
        id
    }

    pub fn share_text(&mut self, pc: DeviceId, text: &str) -> Result<u32> {
        ensure!(text.len() <= MAX_SHARED_TEXT, "un texto tan largo se envía como archivo");
        let id = self.sharing.next();
        self.sharing.sending.text(pc, id, text.into());
        Ok(id)
    }

    /// La persona se arrepiente.
    pub fn stop_sharing(&self, id: u32) {
        self.sharing.sending.cancel(id);
    }

    /// Espera a que ese envío lleve confirmados al menos esos bytes. Antes de eso no puede terminar.
    pub fn shared_so_far(&mut self, wanted: u32, bytes: u64) -> Result<()> {
        loop {
            if let Some(how) = self.sharing.ended.get(&wanted) {
                bail!("terminó antes de tiempo: {how:?}");
            }
            match self.next_shared()? {
                SendEvent::Progress { id, sent, .. } if id == wanted && sent >= bytes => return Ok(()),
                _ => {}
            }
        }
    }

    /// Espera a que ese envío termine.
    pub fn shared(&mut self, wanted: u32) -> Result<SendEnd> {
        loop {
            if let Some(how) = self.sharing.ended.remove(&wanted) {
                return Ok(how);
            }
            self.next_shared()?;
        }
    }

    /// Lo siguiente que se sepa de lo que envía, atendiendo mientras tanto lo demás.
    fn next_shared(&mut self) -> Result<SendEvent> {
        let limit = after(PATIENCE);
        loop {
            let event = select! {
                recv(self.sharing.told) -> told => {
                    let told = told.context("los envíos se detuvieron")?;
                    if let SendEvent::Ended { id, how, .. } = told {
                        let again = self.sharing.ended.insert(id, how);
                        ensure!(again.is_none(), "el envío {id} terminó dos veces");
                    }
                    return Ok(told);
                }
                recv(self.events) -> event => event.context("el núcleo se detuvo")?,
                recv(limit) -> _ => bail!("no se sabe nada de lo que se envía"),
            };
            self.note(event)?;
        }
    }
}
