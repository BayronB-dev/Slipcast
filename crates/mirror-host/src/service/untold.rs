//! Lo que llegó de un celular y todavía no se le ha podido contar a nadie: la app estaba cerrada, o el PC lo tiene ahora
//! otra persona. Solo en memoria.
//!
//! El aviso es de quien estaba delante cuando llegó. Dice en qué carpeta suya quedó, y en un PC con varias cuentas eso
//! no es para las demás. Si su ventana puede oírlo ahora lo mira [`super::ui::UiServer::send_arrived`].

use mirror_proto::ipc::UiEvent;
use mirror_proto::DeviceId;
use std::mem::discriminant;
use std::time::{Duration, Instant};

/// Lo que se esperaría a que vuelva alguien. Después, encontrar los archivos ya no es ninguna noticia.
const LIFE: Duration = Duration::from_secs(12 * 3600);

/// Algo que contar en una sola sesión de Windows: la de quien lo recibió.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrived {
    pub session: u32,
    /// [`UiEvent::FilesReceived`] o [`UiEvent::TextReceived`].
    pub event: UiEvent,
}

impl Arrived {
    pub fn sender(&self) -> Option<DeviceId> {
        match self.event {
            UiEvent::FilesReceived { id, .. } | UiEvent::TextReceived { id } => Some(id),
            _ => None,
        }
    }
}

/// En el orden en que llegaron.
#[derive(Default)]
pub struct Untold(Vec<(Arrived, Instant)>);

impl Untold {
    /// No lo oyó nadie. Dos tandas del mismo celular se cuentan juntas.
    pub fn wait(&mut self, mut arrived: Arrived, now: Instant) {
        let same = |(waiting, _): &(Arrived, Instant)| {
            waiting.session == arrived.session
                && waiting.sender() == arrived.sender()
                && discriminant(&waiting.event) == discriminant(&arrived.event)
        };
        if let Some(at) = self.0.iter().position(same) {
            let before = self.0.remove(at).0;
            if let (UiEvent::FilesReceived { count, .. }, UiEvent::FilesReceived { count: more, .. }) =
                (&mut arrived.event, before.event)
            {
                *count += more;
            }
        }
        self.0.push((arrived, now));
    }

    /// Todo lo que espera, para volver a intentarlo.
    pub fn take(&mut self, now: Instant) -> Vec<Arrived> {
        let waiting = std::mem::take(&mut self.0).into_iter();
        waiting.filter(|(_, since)| now < *since + LIFE).map(|(arrived, _)| arrived).collect()
    }

    /// En esa sesión ya hay otra cosa en el portapapeles: decirle que pegue el texto sería falso.
    pub fn copied(&mut self, session: u32) {
        let old = |arrived: &Arrived| {
            arrived.session == session && matches!(arrived.event, UiEvent::TextReceived { .. })
        };
        self.0.retain(|(arrived, _)| !old(arrived));
    }

    /// Ese celular ya no está unido.
    pub fn forget(&mut self, id: DeviceId) {
        self.0.retain(|(arrived, _)| arrived.sender() != Some(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: DeviceId = DeviceId([1; 16]);
    const TABLET: DeviceId = DeviceId([2; 16]);
    const ANA: u32 = 1;
    const LUIS: u32 = 2;

    fn files(session: u32, id: DeviceId, count: u32, path: &str) -> Arrived {
        Arrived { session, event: UiEvent::FilesReceived { id, count, path: path.into() } }
    }

    fn text(session: u32, id: DeviceId) -> Arrived {
        Arrived { session, event: UiEvent::TextReceived { id } }
    }

    #[test]
    fn lo_del_mismo_celular_se_cuenta_junto_y_lo_de_cada_persona_aparte() {
        let (mut untold, now) = (Untold::default(), Instant::now());
        for arrived in [
            files(ANA, PHONE, 3, "a"),
            text(ANA, PHONE),
            files(LUIS, PHONE, 1, "de Luis"),
            files(ANA, TABLET, 1, "de la tableta"),
            files(ANA, PHONE, 2, "b"),
            text(ANA, PHONE),
        ] {
            untold.wait(arrived, now);
        }
        let told = [
            files(LUIS, PHONE, 1, "de Luis"),
            files(ANA, TABLET, 1, "de la tableta"),
            files(ANA, PHONE, 5, "b"),
            text(ANA, PHONE),
        ];
        assert_eq!(untold.take(now), told);
        assert!(untold.take(now).is_empty(), "una sola vez");
    }

    #[test]
    fn lo_que_ya_no_es_verdad_no_se_cuenta() {
        let (mut untold, now) = (Untold::default(), Instant::now());
        for session in [ANA, LUIS] {
            untold.wait(text(session, PHONE), now);
        }
        untold.wait(files(ANA, PHONE, 1, "a"), now);
        untold.wait(files(ANA, TABLET, 1, "b"), now);
        // Ana copió otra cosa: su portapapeles no es el de Luis, y los archivos siguen ahí.
        untold.copied(ANA);
        untold.forget(TABLET);
        assert_eq!(untold.take(now), [text(LUIS, PHONE), files(ANA, PHONE, 1, "a")]);

        untold.wait(files(ANA, PHONE, 1, "de ayer"), now);
        untold.wait(files(ANA, TABLET, 1, "de hoy"), now + LIFE / 2);
        assert_eq!(untold.take(now + LIFE), [files(ANA, TABLET, 1, "de hoy")]);
    }
}
