//! Lo que suena en este celular, hacia el PC que lo mira. Android lo entrega en un hilo que no puede
//! esperar: ahí solo se copia, y lo comprime otro.

use crossbeam_channel::{bounded, Receiver, Sender};
use mirror_core::clock::mono_us;
use mirror_proto::ipc::AudioPacket;
use mirror_proto::DeviceId;
use mirror_sound::packer::Packer;
use parking_lot::Mutex;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Entregas sin comprimir. Con tantas, el celular no da abasto: se pierde sonido antes que atrasarlo.
const MAX_WAITING: usize = 20;

/// Unas muestras y cuándo terminan.
type Chunk = (Vec<f32>, u64);

struct Sound {
    peer: DeviceId,
    chunks: Sender<Chunk>,
    thread: JoinHandle<()>,
}

/// El sonido que se está enviando, si lo hay. Es para un solo equipo, como la pantalla.
pub(crate) struct Sounds {
    send: Arc<dyn Fn(DeviceId, AudioPacket) + Send + Sync>,
    current: Mutex<Option<Sound>>,
}

impl Sounds {
    pub fn new(send: impl Fn(DeviceId, AudioPacket) + Send + Sync + 'static) -> Self {
        Self { send: Arc::new(send), current: Mutex::default() }
    }

    /// Sustituye al que hubiera.
    pub fn start(&self, peer: DeviceId) -> anyhow::Result<()> {
        self.stop();
        let packer = Packer::new()?;
        let (chunks, waiting) = bounded(MAX_WAITING);
        let send = self.send.clone();
        let work = move || pack(packer, &waiting, &mut |packet| send(peer, packet));
        let thread = std::thread::Builder::new().name("mirror-suena".into()).spawn(work)?;
        *self.current.lock() = Some(Sound { peer, chunks, thread });
        Ok(())
    }

    /// Nunca espera. Lo que suene cuando ese equipo no mira, según `watches`, no se envía.
    pub fn push(&self, samples: impl Iterator<Item = f32>, watches: impl FnOnce(DeviceId) -> bool) {
        let current = self.current.lock();
        if let Some(sound) = current.as_ref().filter(|sound| watches(sound.peer)) {
            let _ = sound.chunks.try_send((samples.collect(), mono_us()));
        }
    }

    /// Vuelve cuando ya salió lo que faltaba.
    pub fn stop(&self) {
        let sound = self.current.lock().take();
        if let Some(Sound { chunks, thread, .. }) = sound {
            drop(chunks);
            let _ = thread.join();
        }
    }
}

fn pack(mut packer: Packer, chunks: &Receiver<Chunk>, send: &mut impl FnMut(AudioPacket)) {
    for (samples, end_us) in chunks {
        packer.push(&samples, end_us, send);
    }
    packer.finish(send);
}
