//! Las notificaciones de los celulares que siguen vivas, por si todavía no hay quien las vea en este PC. Solo en
//! memoria: lo que dicen es de la persona, y no se escribe en ningún sitio.
//!
//! Aquí no se decide si hay alguien delante: eso lo sabe [`super::hub`], y lo comprueba con Windows
//! [`super::ui::UiServer::send_attended`].

use mirror_proto::signal::Alert;
use mirror_proto::DeviceId;
use std::time::{Duration, Instant};

/// Con más, las primeras ya no interesan: ni caben en el centro de notificaciones.
const MOST: usize = 100;
/// Lo mismo que duran a la vista. Si una se quitó en el celular y ese aviso no llegó, no vuelve al día siguiente.
const LIFE: Duration = Duration::from_secs(12 * 3600);

struct Live {
    id: DeviceId,
    alert: Alert,
    at: Instant,
    /// Nadie la ha visto todavía en este PC.
    waiting: bool,
}

/// En el orden en que llegaron.
#[derive(Default)]
pub struct Notices(Vec<Live>);

impl Notices {
    /// Llegó una. Si ya había otra con su misma clave, la sustituye. `waiting`: no hay quien la vea.
    pub fn arrived(&mut self, id: DeviceId, alert: Alert, waiting: bool, now: Instant) {
        self.gone(id, alert.key);
        if self.0.len() >= MOST {
            self.0.remove(0);
        }
        self.0.push(Live { id, alert, at: now, waiting });
    }

    /// Ya no está en el celular.
    pub fn gone(&mut self, id: DeviceId, key: u64) {
        self.0.retain(|live| (live.id, live.alert.key) != (id, key));
    }

    /// Se mandó a la ventana y al final no la vio nadie: vuelve a esperar, si sigue viva.
    pub fn unseen(&mut self, id: DeviceId, key: u64) {
        let same = |live: &&mut Live| (live.id, live.alert.key) == (id, key);
        self.0.iter_mut().filter(same).for_each(|live| live.waiting = true);
    }

    /// Las que nadie ha visto, y las da por vistas.
    pub fn take_waiting(&mut self, now: Instant) -> Vec<(DeviceId, Alert)> {
        self.0.retain(|live| now < live.at + LIFE);
        let waiting = self.0.iter_mut().filter(|live| live.waiting);
        let shown = |live: &mut Live| {
            live.waiting = false;
            (live.id, live.alert.clone())
        };
        waiting.map(shown).collect()
    }

    /// Ese celular ya no está unido.
    pub fn forget(&mut self, id: DeviceId) {
        self.0.retain(|live| live.id != id);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: DeviceId = DeviceId([1; 16]);
    const TABLET: DeviceId = DeviceId([2; 16]);

    fn alert(key: u64, text: &str) -> Alert {
        let text = text.into();
        Alert { key, package: "com.x".into(), app: "Mensajes".into(), title: "Ana".into(), text }
    }

    impl Notices {
        /// Llega cuando no hay nadie.
        fn missed(&mut self, id: DeviceId, alert: Alert, now: Instant) {
            self.arrived(id, alert, true, now);
        }
    }

    /// Lo que dicen las que esperaban.
    fn waiting(notices: &mut Notices, now: Instant) -> Vec<String> {
        notices.take_waiting(now).into_iter().map(|(_, alert)| alert.text).collect()
    }

    #[test]
    fn cada_una_se_ve_una_vez_y_en_orden() {
        let (mut notices, now) = (Notices::default(), Instant::now());
        notices.missed(PHONE, alert(1, "uno"), now);
        notices.missed(TABLET, alert(1, "otra con la misma clave, de otro celular"), now);
        notices.missed(PHONE, alert(2, "dos"), now);
        assert_eq!(waiting(&mut notices, now), ["uno", "otra con la misma clave, de otro celular", "dos"]);
        assert!(waiting(&mut notices, now).is_empty());
        // La que cambia se vuelve a ver, con lo último que dice y detrás de las demás.
        notices.missed(PHONE, alert(2, "dos, corregida"), now);
        notices.missed(PHONE, alert(3, "tres"), now);
        notices.missed(PHONE, alert(2, "dos, y ya está"), now);
        assert_eq!(waiting(&mut notices, now), ["tres", "dos, y ya está"]);
    }

    /// La que ya se vio solo vuelve si al final no llegó a nadie.
    #[test]
    fn la_que_se_mando_y_no_vio_nadie_vuelve_a_esperar() {
        let (mut notices, now) = (Notices::default(), Instant::now());
        notices.arrived(PHONE, alert(1, "uno"), false, now);
        notices.arrived(PHONE, alert(2, "dos"), false, now);
        assert!(waiting(&mut notices, now).is_empty());
        notices.unseen(PHONE, 2);
        notices.unseen(TABLET, 1);
        assert_eq!(waiting(&mut notices, now), ["dos"]);
    }

    #[test]
    fn la_que_se_quita_en_el_celular_no_llega_a_verse() {
        let (mut notices, now) = (Notices::default(), Instant::now());
        notices.missed(PHONE, alert(1, "uno"), now);
        notices.missed(PHONE, alert(2, "dos"), now);
        notices.missed(TABLET, alert(1, "de la tableta"), now);
        notices.gone(PHONE, 1);
        assert_eq!(waiting(&mut notices, now), ["dos", "de la tableta"]);
        // Tampoco si se quitó mientras se miraba si había alguien delante.
        notices.gone(PHONE, 2);
        notices.unseen(PHONE, 2);
        notices.unseen(TABLET, 1);
        assert_eq!(waiting(&mut notices, now), ["de la tableta"]);
    }

    #[test]
    fn olvidar_un_celular_o_apagarlo_no_deja_nada() {
        let (mut notices, now) = (Notices::default(), Instant::now());
        notices.missed(PHONE, alert(1, "uno"), now);
        notices.missed(TABLET, alert(1, "de la tableta"), now);
        notices.forget(PHONE);
        assert_eq!(waiting(&mut notices, now), ["de la tableta"]);
        notices.missed(PHONE, alert(1, "uno"), now);
        notices.clear();
        assert!(waiting(&mut notices, now).is_empty());
    }

    #[test]
    fn no_crece_sin_fin_ni_enseña_las_de_ayer() {
        let (mut notices, now) = (Notices::default(), Instant::now());
        for key in 0..MOST as u64 + 5 {
            notices.missed(PHONE, alert(key, &key.to_string()), now + Duration::from_secs(key));
        }
        assert_eq!(notices.0.len(), MOST);
        let old = now + LIFE + Duration::from_secs(MOST as u64 + 3);
        assert_eq!(waiting(&mut notices, old), [(MOST + 4).to_string()], "las demás son de hace doce horas");
        assert_eq!(notices.0.len(), 1);
    }
}
