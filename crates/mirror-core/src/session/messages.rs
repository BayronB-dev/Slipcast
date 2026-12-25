//! Mensajes: los fiables se parten en fragmentos; de los de estado solo importa
//! el último, y ese se repite por si se pierde.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// SCTP no intercala mensajes: con fragmentos cortos, uno urgente no espera a
/// que termine de salir uno enorme. A 3 Mbps, este tarda 11 ms. Además, str0m
/// rechaza los de más de 64 KB.
const FRAGMENT_LEN: usize = 4 * 1024;
const MAX_MESSAGE_LEN: usize = 4 * 1024 * 1024;
const MAX_QUEUED: usize = 16 * 1024 * 1024;
const LAST: u8 = 0;
const MORE: u8 = 1;

/// Cola de salida de un canal fiable.
#[derive(Debug, Default)]
pub(super) struct Outbox {
    fragments: VecDeque<Vec<u8>>,
    queued: usize,
}

impl Outbox {
    /// `false` si el mensaje es demasiado grande o la cola se desbordó.
    pub fn push(&mut self, message: &[u8]) -> bool {
        if message.len() > MAX_MESSAGE_LEN || self.queued + message.len() > MAX_QUEUED {
            return false;
        }
        let count = message.len().div_ceil(FRAGMENT_LEN).max(1);
        for i in 0..count {
            let start = i * FRAGMENT_LEN;
            let part = &message[start..message.len().min(start + FRAGMENT_LEN)];
            let kind = if i + 1 == count { LAST } else { MORE };
            self.fragments.push_back([&[kind], part].concat());
        }
        self.queued += message.len();
        true
    }

    /// Entrega fragmentos mientras `send` los acepte. Devuelve si salió alguno.
    pub fn flush(&mut self, mut send: impl FnMut(&[u8]) -> bool) -> bool {
        let mut progress = false;
        while let Some(fragment) = self.fragments.front() {
            if !send(fragment) {
                break;
            }
            self.queued -= fragment.len() - 1;
            self.fragments.pop_front();
            progress = true;
        }
        progress
    }

    pub fn is_empty(&self) -> bool {
        self.fragments.is_empty()
    }
}

/// Vuelve a unir los fragmentos de un canal.
#[derive(Debug, Default)]
pub(super) struct Inbox {
    partial: Vec<u8>,
    /// El mensaje en curso excede el máximo: se ignora hasta su final.
    discarding: bool,
}

impl Inbox {
    pub fn accept(&mut self, fragment: &[u8]) -> Option<Vec<u8>> {
        let (kind, part) = fragment.split_first()?;
        self.discarding |= self.partial.len() + part.len() > MAX_MESSAGE_LEN;
        if self.discarding {
            self.partial = Vec::new();
        } else {
            self.partial.extend_from_slice(part);
        }
        if *kind != LAST {
            return None;
        }
        let message = std::mem::take(&mut self.partial);
        (!std::mem::take(&mut self.discarding)).then_some(message)
    }
}

/// Mensaje del que solo importa el último, como la posición del puntero.
///
/// Mientras cambia, el siguiente corrige la pérdida del anterior. Pero al detenerse no
/// hay siguiente: el último se repite unas pocas veces.
#[derive(Debug, Default)]
pub(super) struct Latest {
    pending: Option<(Vec<u8>, Instant, usize)>,
}

impl Latest {
    const REPEATS: [Duration; 3] =
        [Duration::from_millis(25), Duration::from_millis(75), Duration::from_millis(200)];

    pub fn set(&mut self, payload: Vec<u8>, now: Instant) {
        self.pending = Some((payload, now, 0));
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        let (_, at, repeat) = self.pending.as_ref()?;
        Some(*at + *Self::REPEATS.get(*repeat)?)
    }

    pub fn due(&mut self, now: Instant) -> Option<Vec<u8>> {
        if self.deadline()? > now {
            return None;
        }
        let (payload, _, repeat) = self.pending.as_mut()?;
        *repeat += 1;
        if *repeat < Self::REPEATS.len() {
            return Some(payload.clone());
        }
        self.pending.take().map(|(payload, ..)| payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn through(messages: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let (mut out, mut inbox, mut received) = (Outbox::default(), Inbox::default(), Vec::new());
        for message in messages {
            assert!(out.push(message));
        }
        out.flush(|fragment| {
            assert!(fragment.len() <= FRAGMENT_LEN + 1);
            received.extend(inbox.accept(fragment));
            true
        });
        assert!(out.is_empty());
        assert_eq!(out.queued, 0);
        received
    }

    #[test]
    fn los_mensajes_de_cualquier_tamano_llegan_enteros() {
        let sizes = [0, 1, FRAGMENT_LEN - 1, FRAGMENT_LEN, FRAGMENT_LEN + 1, 70_000, MAX_MESSAGE_LEN];
        let messages: Vec<Vec<u8>> =
            sizes.iter().map(|n| (0..*n).map(|i| (i * 31 % 251) as u8).collect()).collect();
        assert!(through(&messages) == messages);
    }

    #[test]
    fn la_cola_tiene_un_tope() {
        let mut out = Outbox::default();
        assert!(!out.push(&vec![0; MAX_MESSAGE_LEN + 1]));
        let accepted = (0..100).take_while(|_| out.push(&vec![0; MAX_MESSAGE_LEN])).count();
        assert_eq!(accepted, MAX_QUEUED / MAX_MESSAGE_LEN);
        let mut left = 3;
        assert!(out.flush(|_| {
            left -= 1;
            left > 0
        }));
        assert!(!out.flush(|_| false));
    }

    #[test]
    fn un_mensaje_interminable_se_descarta_sin_afectar_al_siguiente() {
        let mut inbox = Inbox::default();
        let mut huge = vec![MORE];
        huge.resize(FRAGMENT_LEN + 1, 7);
        for _ in 0..4 * MAX_MESSAGE_LEN / FRAGMENT_LEN {
            assert!(inbox.accept(&huge).is_none());
            assert!(inbox.partial.capacity() <= 2 * MAX_MESSAGE_LEN);
        }
        assert_eq!(inbox.accept(&[LAST, 9]), None);
        assert_eq!(inbox.accept(&[LAST, 1, 2]), Some(vec![1, 2]));
        assert_eq!(inbox.accept(&[]), None);
    }

    #[test]
    fn el_ultimo_estado_se_repite_y_se_olvida() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let mut latest = Latest::default();
        assert_eq!(latest.deadline(), None);
        latest.set(vec![1], t);
        assert_eq!(latest.due(at(24)), None);
        latest.set(vec![2], at(20));
        let sent: Vec<_> = (0..400).filter_map(|ms| latest.due(at(ms)).map(|p| (ms, p[0]))).collect();
        assert_eq!(sent, [(45, 2), (95, 2), (220, 2)]);
        assert_eq!(latest.deadline(), None);
        latest.set(vec![3], at(500));
        latest.clear();
        assert_eq!(latest.due(at(900)), None);
    }
}
