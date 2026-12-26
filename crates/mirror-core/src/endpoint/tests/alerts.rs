//! Las notificaciones del celular, que van al PC sin abrir ninguna sesión.

use super::*;

fn alert(key: u64, text: &str) -> SignalBody {
    let (package, app) = ("com.ejemplo".into(), "Ejemplo".into());
    SignalBody::Alert(Alert { key, package, app, title: "Ana".into(), text: text.into() })
}

const GONE: SignalBody = SignalBody::AlertGone { key: 1 };

impl Lab {
    fn notify(&mut self, body: SignalBody) {
        self.command(PHONE, Command::Signal { peer: self.id(PC), body });
    }

    /// Lo que el PC enseñaría, en orden.
    fn shown(&self) -> Vec<SignalBody> {
        let is_one = |body: &SignalBody| matches!(body, SignalBody::Alert(_) | SignalBody::AlertGone { .. });
        let events = self.devices[PC].events.iter().filter_map(|(_, event)| match event {
            Event::Signal { body, .. } if is_one(body) => Some(body.clone()),
            _ => None,
        });
        events.collect()
    }

    /// Lo que se le cuenta a la app del celular: qué fue de cada una.
    fn told(&self) -> Vec<(u64, bool)> {
        let events = self.devices[PHONE].events.iter().filter_map(|(_, event)| match event {
            Event::Alerted { key, ok, .. } => Some((*key, *ok)),
            _ => None,
        });
        events.collect()
    }

    /// Cuánto se insiste con una que nadie contesta.
    fn insists(&mut self) -> Duration {
        self.forget_events();
        let since = self.now;
        self.notify(alert(1, "¿Estás?"));
        self.run(12 * SECOND);
        assert_eq!(self.told(), [(1, false)]);
        self.when(PHONE, since, |event| matches!(event, Event::Alerted { .. })).unwrap()
    }
}

#[test]
fn en_casa_llega_una_sola_vez_y_no_le_cuesta_nada_a_la_nube() {
    let mut lab = Lab::with_cloud();
    lab.notify(alert(1, "Hola"));
    lab.run(ms(50));
    assert_eq!((lab.shown(), lab.told()), (vec![alert(1, "Hola")], vec![(1, true)]));
    let sent = lab.devices[PHONE].sent;
    lab.run(12 * SECOND);
    assert_eq!(lab.devices[PHONE].sent, sent, "confirmada, ya no se repite");
    assert_eq!(lab.cloud_sends(PHONE) + lab.cloud_sends(PC), 0);
    lab.notify(GONE);
    lab.run(SECOND);
    assert_eq!((lab.shown().len(), lab.shown().last(), lab.told().len()), (2, Some(&GONE), 2));
}

#[test]
fn fuera_de_casa_va_por_la_nube_con_un_solo_mensaje() {
    let mut lab = Lab::with_cloud();
    lab.leave_home();
    lab.command(PHONE, Command::NetworkChanged);
    lab.run(6 * SECOND);
    lab.quiet();
    lab.notify(alert(1, "Hola"));
    lab.run(12 * SECOND);
    assert_eq!((lab.shown(), lab.told()), (vec![alert(1, "Hola")], vec![(1, true)]));
    assert_eq!((lab.cloud_sends(PHONE), lab.cloud_sends(PC)), (1, 1), "ella y su confirmación");
}

/// Con la dirección del PC guardada de casa, el celular está en otra red que se le parece.
#[test]
fn si_en_esta_red_no_contesta_nadie_no_se_espera_para_ir_por_la_nube() {
    let mut lab = Lab::with_cloud();
    lab.devices[PC].hub.common.world.interfaces = mobile();
    lab.quiet();
    lab.notify(alert(1, "Hola"));
    lab.run(ms(600));
    assert_eq!((lab.shown().len(), lab.told()), (1, vec![(1, true)]));
}

#[test]
fn se_repite_hasta_que_el_pc_la_confirme_pero_solo_se_ensena_una_vez() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.muted[PC] = true;
    lab.notify(alert(1, "Hola"));
    lab.run(4 * SECOND);
    assert_eq!((lab.shown().len(), lab.told()), (1, vec![]));
    lab.muted[PC] = false;
    lab.run(2 * SECOND);
    assert_eq!((lab.shown().len(), lab.told()), (1, vec![(1, true)]));
}

/// No hay cola: con el PC apagado se pierden. Pero un celular recibe muchas en una noche, y cada copia enciende la radio.
#[test]
fn con_el_pc_apagado_se_insiste_con_la_primera_y_poco_con_las_demas() {
    let mut lab = Lab::with_cloud();
    lab.switch_off(PC);
    lab.run(SECOND);
    assert_eq!(lab.insists(), 10 * SECOND);
    assert_eq!(lab.insists(), 2 * SECOND);
    assert_eq!(lab.cloud_sends(PHONE), 0, "ella ya dice que no está");
    // Vuelve, y la nube lo cuenta: con la siguiente se insiste como al principio.
    lab.switch_on(PC);
    lab.run(SECOND);
    assert!(!lab.devices[PHONE].hub.has_lost_alerts());
    lab.forget_events();
    lab.notify(alert(2, "Ya volviste"));
    lab.run(SECOND);
    assert_eq!((lab.shown(), lab.told()), (vec![alert(2, "Ya volviste")], vec![(2, true)]));
}

#[test]
fn si_vuelve_a_dar_senales_de_vida_se_insiste_como_al_principio() {
    let mut lab = Lab::new();
    lab.muted[PC] = true;
    assert_eq!(lab.insists(), 10 * SECOND);
    lab.muted[PC] = false;
    lab.command(PHONE, Command::Probe { peer: lab.id(PC) });
    lab.run(SECOND);
    lab.muted[PC] = true;
    assert_eq!(lab.insists(), 10 * SECOND);
}

/// La Wi-Fi la oye cualquiera. Otro día, enseñaría lo que la persona ya leyó y quitó.
#[test]
fn una_notificacion_grabada_no_se_vuelve_a_ensenar() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.notify(alert(1, "Hola"));
    let recorded = on_the_air(&lab, PC);
    assert!(!recorded.is_empty());
    lab.run(2 * SECOND);
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    assert_eq!(lab.shown().len(), 1);
    // Al volver a encenderse no recuerda haberla atendido.
    lab.switch_off(PC);
    lab.run(40 * SECOND);
    lab.switch_on(PC);
    recorded.iter().for_each(|envelope| lab.hear(PC, envelope));
    assert_eq!(lab.shown(), []);
}

/// Leída enseguida en el celular, con mala red: la copia que se quedó por el camino no puede traerla de vuelta.
#[test]
fn una_copia_rezagada_no_trae_de_vuelta_lo_que_ya_no_esta() {
    for (first, second) in
        [(alert(1, "Hola"), GONE), (alert(1, "Hola"), alert(1, "Hola, ¿vienes?")), (GONE, alert(1, "Otra"))]
    {
        let mut lab = Lab::new();
        lab.forget_events();
        lab.notify(first);
        let late = std::mem::take(&mut lab.flying);
        lab.run(ms(50));
        lab.notify(second.clone());
        lab.run(ms(20));
        for (to, parcel) in late.into_values() {
            lab.fly(to, ms(1), parcel);
        }
        lab.run(12 * SECOND);
        assert_eq!(lab.shown(), std::slice::from_ref(&second));
        assert_eq!(lab.told(), [(1, true)], "de la primera no se cuenta nada: dejó de importar");
    }
}

#[test]
fn con_mala_red_una_rafaga_llega_entera() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.lost = |n| n % 3 == 0;
    let all: Vec<_> = (1..=10).map(|key| alert(key, "Hola")).collect();
    all.iter().for_each(|one| lab.notify(one.clone()));
    lab.run(12 * SECOND);
    let shown = lab.shown();
    assert!(shown.len() == 10 && all.iter().all(|one| shown.contains(one)), "{}", shown.len());
    assert_eq!(lab.told().iter().filter(|(_, ok)| *ok).count(), 10);
}

/// Solo van del celular al PC.
#[test]
fn un_celular_no_atiende_las_de_un_pc() {
    let mut lab = Lab::new();
    lab.forget_events();
    lab.command(PC, Command::Signal { peer: lab.id(PHONE), body: alert(1, "Hola") });
    lab.run(12 * SECOND);
    let received = |event: &Event| matches!(event, Event::Signal { .. }).then_some(());
    assert_eq!(lab.find(PHONE, received), None);
    assert_eq!(lab.find(PC, |event| matches!(event, Event::Alerted { ok: true, .. }).then_some(())), None);
}
