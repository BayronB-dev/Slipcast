//! El trabajo: corre como administrador, sin ventana y sin fiarse de nada que otros puedan cambiar.

use crate::channel::{Aftermath, Message, Speaker};
use crate::PACKAGE;
use mirror_proto::{say, Language};
use mirror_setup::package::Package;
use mirror_setup::setup::{self, Failure, Leftovers, Progress};
use mirror_setup::system::System;
use mirror_setup::windows::{harden, Windows};
use mirror_setup::{install, uninstall};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Vale también para actualizar y reparar.
    Install,
    Uninstall {
        keep: bool,
    },
}

impl Order {
    const ALL: [(&'static str, Self); 3] = [
        ("--instalar", Self::Install),
        ("--desinstalar", Self::Uninstall { keep: false }),
        ("--desinstalar-y-conservar", Self::Uninstall { keep: true }),
    ];

    pub fn parse(argument: &str) -> Option<Self> {
        Self::ALL.iter().find(|(flag, _)| *flag == argument).map(|(_, order)| *order)
    }

    pub fn flag(self) -> &'static str {
        Self::ALL.iter().find(|(_, order)| *order == self).map_or("", |(flag, _)| flag)
    }
}

/// Cumple la orden y lo cuenta por `channel`, en el idioma que dijo la ventana. Sin nada de eso, sirve desde una consola
/// de administrador: el código de salida es 0 si todo fue bien.
pub fn run(order: Order, channel: Option<&str>, language: Option<&str>) -> i32 {
    let ready = harden();
    language.and_then(Language::from_code).unwrap_or_else(Language::of_user).speak();
    let mut speaker = Speaker::connect(channel);
    let mut system = match ready.and_then(|()| Windows::new()) {
        Ok(system) => system,
        Err(error) => {
            let detail = Some(error.to_string());
            let text =
                Language::current().pick("No se pudo consultar Windows.", "Windows couldn't be checked.");
            speaker.say(&Message::failed(text, detail, Aftermath::Untouched));
            return 1;
        }
    };
    if let Some(window) = speaker.window() {
        system.spare(window);
    }
    let message = perform(&system, order, PACKAGE, &mut |progress| speaker.say(&progress.into()));
    speaker.say(&message);
    i32::from(!matches!(message, Message::Done { .. }))
}

/// Cumple la orden y devuelve cómo terminó.
pub fn perform(
    system: &dyn System,
    order: Order,
    package: &[u8],
    report: &mut dyn FnMut(Progress),
) -> Message {
    let result = match order {
        Order::Uninstall { keep } => uninstall(system, keep, report),
        Order::Install => match Package::open(package) {
            Ok(package) => install(system, &package, report).map(|()| Leftovers::default()),
            Err(_) => {
                let text = Language::current().pick(
                    "Este instalador está incompleto o dañado. Usa otra copia.",
                    "This installer is incomplete or damaged. Use another copy.",
                );
                return Message::failed(text, None, Aftermath::Untouched);
            }
        },
    };
    result.map_or_else(Into::into, Into::into)
}

impl From<Leftovers> for Message {
    fn from(leftovers: Leftovers) -> Self {
        let language = Language::current();
        let note = match leftovers.stuck.first() {
            Some(dir) => Some(say!(
                language,
                "Otro programa está usando {}. Ciérralo y borra esa carpeta.",
                "Another program is using {}. Close it and delete that folder.",
                dir.display()
            )),
            None if leftovers.at_boot => Some(say!(
                language,
                "Windows borrará el último archivo cuando reinicies el PC.",
                "Windows will delete the last file when you restart the PC."
            )),
            None => None,
        };
        Self::Done { note }
    }
}

impl From<Progress> for Message {
    fn from(progress: Progress) -> Self {
        Self::Progress { text: progress.step.text().into(), percent: progress.percent }
    }
}

impl From<Failure> for Message {
    fn from(failure: Failure) -> Self {
        let aftermath = match failure.aftermath {
            setup::Aftermath::Untouched => Aftermath::Untouched,
            setup::Aftermath::Kept => Aftermath::Kept,
            setup::Aftermath::Damaged(_) => Aftermath::Damaged,
        };
        Self::failed(&failure.error.to_string(), failure.detail(), aftermath)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_setup::fake::{Fake, BROKEN};
    use mirror_setup::package::write_package;

    fn package(version: &str, host: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_package(version, &[("slipcast-host.exe", host), ("Slipcast.exe", b"app")], &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn las_ordenes_van_y_vuelven_por_la_linea_de_comandos() {
        for (_, order) in Order::ALL {
            assert_eq!(Order::parse(order.flag()), Some(order));
        }
        assert_eq!(Order::parse("--otra-cosa"), None);
        assert_eq!(serde_json::from_str::<Order>(r#""install""#).unwrap(), Order::Install);
        let uninstall: Order = serde_json::from_str(r#"{"uninstall":{"keep":true}}"#).unwrap();
        assert_eq!(uninstall, Order::Uninstall { keep: true });
    }

    #[test]
    fn cumple_la_orden_y_lo_cuenta() {
        let fake = Fake::default();
        let mut seen = Vec::new();
        let mut run = |order, package: &[u8]| {
            seen.clear();
            let message = perform(&fake, order, package, &mut |p| seen.push(Message::from(p)));
            (message, seen.clone())
        };
        let (message, seen) = run(Order::Install, &package("0.1.0", b"host"));
        assert_eq!(message, Message::done());
        assert!(
            matches!(&seen[0], Message::Progress { text, .. } if text == "Copiando archivos"),
            "{seen:?}"
        );

        let (message, _) = run(Order::Install, &package("0.2.0", BROKEN));
        let Message::Failed { text, detail, aftermath } = message else { panic!("{message:?}") };
        assert_eq!((text.as_str(), aftermath), ("El servicio de Slipcast no arrancó.", Aftermath::Kept));
        assert_eq!(detail.unwrap(), "el servicio se detuvo al arrancar");

        let (message, _) = run(Order::Install, b"");
        assert!(matches!(message, Message::Failed { aftermath: Aftermath::Untouched, .. }), "{message:?}");
        assert_eq!(run(Order::Uninstall { keep: false }, b"").0, Message::done());
    }

    #[test]
    fn al_quitarlo_dice_lo_que_queda() {
        let note = |at_boot, stuck: &[&str]| {
            let stuck = stuck.iter().map(Into::into).collect();
            let Message::Done { note } = Leftovers { at_boot, stuck }.into() else { panic!() };
            note
        };
        assert_eq!(note(false, &[]), None);
        assert_eq!(note(true, &[]).unwrap(), "Windows borrará el último archivo cuando reinicies el PC.");
        // De las dos, la que tiene que hacer la persona.
        let data = r"C:\ProgramData\Slipcast";
        let expected = format!("Otro programa está usando {data}. Ciérralo y borra esa carpeta.");
        assert_eq!(note(true, &[data]).unwrap(), expected);

        // El desinstalador de verdad corre desde la carpeta que quita.
        let fake = Fake::default();
        perform(&fake, Order::Install, &package("0.1.0", b"host"), &mut |_| {});
        fake.state.borrow_mut().installer = fake.paths().program.join("Desinstalar.exe");
        let uninstaller = fake.state.borrow().installer.clone();
        fake.state.borrow_mut().files.insert(uninstaller, b"desinstalador".into());
        let message = perform(&fake, Order::Uninstall { keep: false }, b"", &mut |_| {});
        assert!(matches!(message, Message::Done { note: Some(_) }), "{message:?}");
    }
}
