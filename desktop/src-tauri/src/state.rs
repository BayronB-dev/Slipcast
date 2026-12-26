//! Lo que se deduce de lo último que contó el servicio, sin tocar ventanas.

use crate::contract::{ServiceStatus, ViewerLink};
use mirror_proto::ipc::{DeviceView, UiState};
use mirror_proto::{say, DeviceId, DeviceKind, Language};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Un servicio que se reinicia tarda menos que esto: no hay que alarmar.
const MISSING_AFTER: Duration = Duration::from_secs(3);
/// Un corte más breve no es alguien nuevo entrando.
const SAME_VISIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Model {
    pub service: ServiceStatus,
    pub state: Option<UiState>,
    /// Lo dice el servicio: esta cuenta de Windows no es de administrador, y con ella no se une ninguno.
    pub standard: bool,
    down_since: Option<Instant>,
    left: HashMap<DeviceId, Instant>,
}

impl Model {
    /// Se llama en cada intento fallido. Devuelve si hay algo nuevo que mostrar.
    pub fn down(&mut self, now: Instant) -> bool {
        let since = *self.down_since.get_or_insert(now);
        let status =
            if now - since >= MISSING_AFTER { ServiceStatus::Missing } else { ServiceStatus::Connecting };
        let changed = self.service != status;
        self.service = status;
        changed
    }

    /// Devuelve los nombres de quienes acaban de empezar a usar este PC. Solo aquí se da el
    /// servicio por bueno: una tubería que se abre y se cierra no cuenta como conexión.
    pub fn update(&mut self, state: UiState, now: Instant) -> Vec<String> {
        self.down_since = None;
        self.service = ServiceStatus::Ready;
        let using = |state: Option<&UiState>, id| {
            state.is_some_and(|s| s.devices.iter().any(|d| d.id == id && d.viewing_pc))
        };
        let mut arrived = Vec::new();
        for device in &state.devices {
            let before = using(self.state.as_ref(), device.id);
            if before && !device.viewing_pc {
                self.left.insert(device.id, now);
            } else if !before && device.viewing_pc {
                let away = self.left.remove(&device.id).map(|at| now - at);
                if away.is_none_or(|away| away > SAME_VISIT) {
                    arrived.push(device.name.clone());
                }
            }
        }
        self.state = Some(state);
        arrived
    }

    pub fn device(&self, id: DeviceId) -> Option<&DeviceView> {
        self.state.as_ref()?.devices.iter().find(|d| d.id == id)
    }

    /// Cómo está la conexión con el celular que se está viendo. `seen`: la página ya tiene una
    /// imagen suya.
    pub fn viewer_link(&self, id: DeviceId, seen: bool) -> ViewerLink {
        match self.device(id) {
            _ if self.service != ServiceStatus::Ready => ViewerLink::NoService,
            Some(d) if d.viewed_from_pc && (d.path.is_none() || !d.online) => ViewerLink::Interrupted,
            Some(d) if seen && !d.viewed_from_pc => ViewerLink::Calling,
            _ => ViewerLink::Live,
        }
    }

    pub fn tray(&self) -> Tray {
        let named = |keep: fn(&&DeviceView) -> bool| -> Vec<(DeviceId, String)> {
            let devices = self.state.iter().flat_map(|s| &s.devices);
            devices.filter(keep).map(|d| (d.id, d.name.clone())).collect()
        };
        let language = Language::current();
        if self.service != ServiceStatus::Ready {
            let status = if self.service == ServiceStatus::Missing {
                language.pick("Slipcast no está funcionando en este PC", "Slipcast isn't running on this PC")
            } else {
                language.pick("Conectando con el servicio", "Connecting to the service")
            };
            return Tray { status: status.into(), icon: TrayIcon::NoService, phones: vec![], using: vec![] };
        }
        let using = named(|d| d.viewing_pc);
        let status = match &using[..] {
            [] if self.state.as_ref().is_some_and(|s| s.devices.is_empty()) => {
                say!(language, "Aún no hay dispositivos unidos", "No devices paired yet")
            }
            [] => say!(language, "Este PC está disponible", "This PC is available"),
            [(_, name)] => say!(language, "{name} está usando este PC", "{name} is using this PC"),
            many => {
                say!(
                    language,
                    "{} dispositivos están usando este PC",
                    "{} devices are using this PC",
                    many.len()
                )
            }
        };
        let icon = if using.is_empty() { TrayIcon::Available } else { TrayIcon::InUse };
        Tray { status, icon, phones: named(|d| d.kind == DeviceKind::Phone), using }
    }
}

/// Todo lo que cambia en la bandeja.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tray {
    pub status: String,
    pub icon: TrayIcon,
    pub phones: Vec<(DeviceId, String)>,
    pub using: Vec<(DeviceId, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIcon {
    Available,
    InUse,
    NoService,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::ipc::{PathKind, Settings, WakeStatus};

    fn device(n: u8, name: &str) -> DeviceView {
        DeviceView {
            id: DeviceId([n; 16]),
            name: name.into(),
            kind: DeviceKind::Phone,
            online: true,
            last_seen_ms: 0,
            viewing_pc: false,
            viewed_from_pc: false,
            path: Some(PathKind::Local),
            rtt_us: None,
            phone: None,
            outdated: None,
            version: None,
        }
    }

    fn state(devices: Vec<DeviceView>) -> UiState {
        UiState {
            id: DeviceId([0; 16]),
            name: "PC".into(),
            version: "0.4.0".into(),
            devices,
            settings: Settings::default(),
            cloud_online: true,
            port_open: None,
            wake: WakeStatus::default(),
            cloud_refused: None,
            port_problem: None,
            no_picture: None,
        }
    }

    fn using(n: u8, name: &str) -> DeviceView {
        DeviceView { viewing_pc: true, ..device(n, name) }
    }

    #[test]
    fn avisa_una_vez_por_visita() {
        let mut model = Model::default();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        assert!(model.update(state(vec![device(1, "moto g60")]), at(0)).is_empty());
        assert_eq!(model.update(state(vec![using(1, "moto g60")]), at(1)), ["moto g60"]);
        assert!(
            model.update(state(vec![using(1, "moto g60")]), at(2)).is_empty(),
            "sigue siendo la misma visita"
        );
        assert!(model.update(state(vec![device(1, "moto g60")]), at(3)).is_empty());
        assert!(
            model.update(state(vec![using(1, "moto g60")]), at(12)).is_empty(),
            "volvió tras un corte breve"
        );
        model.update(state(vec![device(1, "moto g60")]), at(20));
        assert_eq!(
            model.update(state(vec![using(1, "moto g60"), using(2, "tableta")]), at(31)),
            ["moto g60", "tableta"]
        );
    }

    #[test]
    fn avisa_si_ya_lo_usaban_al_abrir_la_app() {
        assert_eq!(Model::default().update(state(vec![using(1, "moto g60")]), Instant::now()), ["moto g60"]);
    }

    #[test]
    fn un_reinicio_del_servicio_no_alarma() {
        let mut model = Model::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!model.down(at(0)), "sigue conectando");
        assert!(!model.down(at(2_000)));
        assert!(model.down(at(3_000)));
        assert_eq!(model.service, ServiceStatus::Missing);
        assert!(!model.down(at(4_000)), "ya se dijo");
        model.update(state(vec![]), at(5_000));
        assert_eq!(model.service, ServiceStatus::Ready);
        assert!(model.down(at(60_000)));
        assert_eq!(model.service, ServiceStatus::Connecting, "la cuenta empieza de nuevo");
    }

    #[test]
    fn la_bandeja_dice_quien_usa_el_pc_y_permite_cortarlo() {
        let mut model = Model::default();
        assert_eq!(model.tray().icon, TrayIcon::NoService);
        model.update(state(vec![]), Instant::now());
        assert_eq!(model.tray().status, "Aún no hay dispositivos unidos");

        let helper = DeviceView { kind: DeviceKind::Watcher, ..device(3, "ayudante") };
        model.update(state(vec![device(1, "moto g60"), helper.clone()]), Instant::now());
        let tray = model.tray();
        assert_eq!((tray.status.as_str(), tray.icon), ("Este PC está disponible", TrayIcon::Available));
        assert_eq!(tray.phones, [(DeviceId([1; 16]), "moto g60".into())], "el ayudante no tiene pantalla");
        assert!(tray.using.is_empty());

        model.update(state(vec![using(1, "moto g60"), helper]), Instant::now());
        let tray = model.tray();
        assert_eq!((tray.status.as_str(), tray.icon), ("moto g60 está usando este PC", TrayIcon::InUse));
        assert_eq!(tray.using, [(DeviceId([1; 16]), "moto g60".into())]);

        model.update(state(vec![using(1, "a"), using(2, "b")]), Instant::now());
        assert_eq!(model.tray().status, "2 dispositivos están usando este PC");

        model.down(Instant::now());
        let tray = model.tray();
        assert!(tray.phones.is_empty() && tray.using.is_empty(), "sin servicio no hay nada que pedir");
    }

    #[test]
    fn el_visor_distingue_un_corte_de_un_servicio_caido() {
        let mut model = Model::default();
        let id = DeviceId([1; 16]);
        assert_eq!(model.viewer_link(id, true), ViewerLink::NoService);
        let viewed = DeviceView { viewed_from_pc: true, ..device(1, "moto g60") };
        model.update(state(vec![viewed.clone()]), Instant::now());
        assert_eq!(model.viewer_link(id, true), ViewerLink::Live);
        for lost in [DeviceView { path: None, ..viewed.clone() }, DeviceView { online: false, ..viewed }] {
            model.update(state(vec![lost]), Instant::now());
            assert_eq!(model.viewer_link(id, true), ViewerLink::Interrupted);
        }
        // Mientras se le llama no hay vía, y al contestar todavía falta su imagen. No es un corte,
        // pero la que ya hubiera en pantalla es de antes.
        let called = device(1, "moto g60");
        for calling in [DeviceView { path: None, ..called.clone() }, called] {
            model.update(state(vec![calling]), Instant::now());
            assert_eq!(model.viewer_link(id, false), ViewerLink::Live, "la primera vez no hay ninguna");
            assert_eq!(model.viewer_link(id, true), ViewerLink::Calling);
        }
    }
}
