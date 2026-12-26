//! Lo que se comparte desde el celular, de punta a punta: el emisor de la app ([`mirror_core::sending`]) contra el
//! servicio de este PC, con los núcleos de verdad en los dos lados. Y las notificaciones, que van por otro camino.
//!
//! Nada queda fuera de la carpeta de cada prueba, y el agente solo anota lo que pondría en el portapapeles.
#![cfg(windows)]

mod service_util;

use mirror_core::sending::{Outgoing, SendEnd};
use mirror_host::service::landing::Landing;
use mirror_host::service::launch::session_of;
use mirror_host::service::{arrivals, RECEIVED};
use mirror_proto::ipc::*;
use mirror_proto::session::*;
use mirror_proto::signal::*;
use mirror_proto::DeviceId;
use mirror_sim::Phone as Sim;
use service_util::*;
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MB: usize = 1024 * 1024;

fn content(size: usize) -> Arc<Vec<u8>> {
    Arc::new((0..size).map(|i| (i * 31 % 251) as u8).collect())
}

/// Un archivo del celular. `pause`: lo que tarda en leerse cada trozo, para que dé tiempo a que pase algo a mitad.
fn file(name: &str, content: &Arc<Vec<u8>>, pause: Duration) -> Outgoing {
    let (size, content) = (content.len() as u64, content.clone());
    let source = move |data: &mut [u8], offset: u64| {
        std::thread::sleep(pause);
        data.copy_from_slice(&content[offset as usize..][..data.len()]);
        Ok(())
    };
    Outgoing { name: name.into(), size, source: Box::new(source) }
}

fn quick(name: &str, content: &Arc<Vec<u8>>) -> Outgoing {
    file(name, content, Duration::ZERO)
}

fn slow(name: &str, content: &Arc<Vec<u8>>) -> Outgoing {
    file(name, content, Duration::from_millis(3))
}

/// Une un celular a ese PC, y espera a que el agente esté listo: es quien pone los textos.
fn joined(ui: &Ui) -> (Sim, DeviceId) {
    let mut phone = Sim::open(None, true).unwrap();
    let pc = phone.pair(&ui.invite()).unwrap();
    ui.joined();
    ui.ask(UiRequest::Subscribe);
    let deadline = Instant::now() + LONG;
    while !phone.state_of(pc).unwrap().remote_ready {
        assert!(Instant::now() < deadline, "el agente no arranca");
        std::thread::sleep(Duration::from_millis(50));
    }
    (phone, pc)
}

/// Y además lo conecta solo para enviar, como la app.
fn visitor(ui: &Ui) -> (Sim, DeviceId) {
    let (mut phone, pc) = joined(ui);
    phone.visit(pc).unwrap();
    (phone, pc)
}

/// Lo que quedó en la carpeta donde se dejan, por orden.
fn received(place: &Place) -> Vec<String> {
    let files = std::fs::read_dir(place.folder.join(RECEIVED)).into_iter().flatten();
    let mut names: Vec<_> = files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn is_there(place: &Place, name: &str, content: &[u8]) -> bool {
    std::fs::read(place.folder.join(RECEIVED).join(name)).is_ok_and(|there| there == content)
}

/// Lo que ve la ventana de lo que llega.
#[derive(Default)]
struct Seen {
    /// El número y el nombre de los que terminaron, bien o mal.
    whole: Vec<(u32, String)>,
    failed: Vec<(u32, String)>,
    /// Los números de todos los que se vieron.
    numbers: Vec<u32>,
    texts: u32,
    batches: Vec<(u32, String)>,
}

impl Seen {
    /// Mira hasta que se cumpla.
    fn until(ui: &Ui, done: impl Fn(&Self) -> bool) -> Self {
        let mut seen = Self::default();
        ui.find(|event| {
            seen.note(event);
            done(&seen).then_some(())
        });
        seen
    }

    fn note(&mut self, event: UiEvent) {
        match event {
            UiEvent::FileProgress { transfer, name, sent, size, failed, incoming, .. } => {
                assert!(incoming, "{name}");
                if !self.numbers.contains(&transfer) {
                    self.numbers.push(transfer);
                }
                if failed {
                    self.failed.push((transfer, name));
                } else if sent == size {
                    self.whole.push((transfer, name));
                }
            }
            UiEvent::TextReceived { .. } => self.texts += 1,
            UiEvent::FilesReceived { count, path, .. } => self.batches.push((count, path)),
            _ => {}
        }
    }
}

/// El número con el que conoce la ventana a lo que está llegando.
fn number(ui: &Ui) -> u32 {
    ui.find(|event| match event {
        UiEvent::FileProgress { transfer, incoming: true, failed: false, .. } => Some(transfer),
        _ => None,
    })
}

/// De todos los tamaños en los que algo cambia: vacío, un trozo justo, una ventana justa y uno más de cada.
#[test]
fn muchos_seguidos_llegan_enteros_y_un_texto_no_espera_a_que_acaben() {
    let place = Place::new();
    let _console = Console::start(&place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let (mut phone, pc) = visitor(&ui);

    let sizes = [0, 1, 65_535, 65_536, 65_537, 262_144, MB, MB + 1, 3_000_001];
    let big = content(12 * MB);
    let first = phone.share(pc, slow("secreto grande.mp4", &big));
    let others: Vec<_> = (0..36).map(|n| (n, content(sizes[n % sizes.len()]))).collect();
    let ids: Vec<u32> = others
        .iter()
        // Todas las cámaras los llaman igual.
        .map(|(n, content)| phone.share(pc, quick(&format!("secreto {}.jpg", n / 2), content)))
        .collect();
    phone.shared_so_far(first, 1).unwrap();
    let text = phone.share_text(pc, "texto-secreto").unwrap();
    assert_eq!(phone.shared(text).unwrap(), SendEnd::Sent);
    phone.shared_so_far(first, 1).expect("el grande tenía que seguir en marcha");

    assert_eq!(phone.shared(first).unwrap(), SendEnd::Sent);
    // En cuanto el celular lo da por enviado, ya está entero y se puede abrir.
    assert!(is_there(&place, "secreto grande.mp4", &big));
    for ((n, content), id) in others.iter().zip(ids) {
        assert_eq!(phone.shared(id).unwrap(), SendEnd::Sent, "{n}");
        let copy = if n % 2 == 0 { "" } else { " (2)" };
        assert!(is_there(&place, &format!("secreto {}{copy}.jpg", n / 2), content), "{n}");
    }
    phone.leave(pc);
    assert_eq!(received(&place).len(), 37);

    let seen = Seen::until(&ui, |seen| !seen.batches.is_empty());
    assert_eq!((seen.whole.len(), seen.failed.len(), seen.texts), (37, 0, 1));
    assert_eq!(seen.numbers, (1..=37).collect::<Vec<_>>(), "cada uno con su número");
    assert_eq!(seen.batches.len(), 1);
    assert_eq!(seen.batches[0].0, 37, "un solo aviso por todos");
    place.wait_log("agente", "portapapeles solo anotado");
    for name in ["servicio", "agente"] {
        assert!(!place.log(name).contains("secreto"), "{}", place.log(name));
    }
}

/// Para la persona es el mismo archivo, y en la carpeta no quedan dos.
#[test]
fn tras_un_corte_a_mitad_vuelve_a_empezar_y_llega_una_sola_vez() {
    let pc_side = Pc::start();
    let ui = pc_side.place.ui();
    let (mut phone, pc) = visitor(&ui);
    let big = content(24 * MB);
    let id = phone.share(pc, slow("viaje ñ.mp4", &big));
    let next = phone.share(pc, quick("nota.txt", &content(9)));
    for _ in 0..2 {
        phone.shared_so_far(id, 2 * MB as u64).unwrap();
        phone.endpoint().simulate_cut(true);
        pc_side.place.ui().until(|state| state.devices[0].path.is_none().then_some(()));
        phone.endpoint().simulate_cut(false);
        // Empieza otra vez desde cero, y lo dice.
        phone.shared_so_far(id, 0).unwrap();
    }
    assert_eq!(phone.shared(id).unwrap(), SendEnd::Sent);
    assert_eq!(phone.shared(next).unwrap(), SendEnd::Sent);
    phone.leave(pc);
    assert_eq!(received(&pc_side.place), ["nota.txt", "viaje ñ.mp4"]);
    assert!(is_there(&pc_side.place, "viaje ñ.mp4", &big));
    let seen = Seen::until(&ui, |seen| !seen.batches.is_empty());
    assert_eq!((seen.numbers, seen.failed), (vec![1, 2], Vec::new()), "la ventana lo ve como el mismo");
    assert_eq!(seen.batches[0].0, 2);
}

/// De lo que no llega entero no queda nada en el PC. Cancelar uno en el celular no toca los demás; en el PC solo se ve el
/// que va llegando, y cancelarlo los detiene todos.
#[test]
fn se_puede_cancelar_desde_cada_lado() {
    let pc_side = Pc::start();
    let (place, ui) = (&pc_side.place, pc_side.place.ui());
    let (mut phone, pc) = visitor(&ui);
    let big = content(24 * MB);

    let id = phone.share(pc, slow("a.mp4", &big));
    let next = phone.share(pc, quick("a.txt", &content(9)));
    phone.shared_so_far(id, 1).unwrap();
    phone.stop_sharing(id);
    assert_eq!((phone.shared(id).unwrap(), phone.shared(next).unwrap()), (SendEnd::Cancelled, SendEnd::Sent));
    let seen = Seen::until(&ui, |seen| !seen.failed.is_empty());
    assert_eq!(seen.failed, [(1, "a.mp4".to_owned())]);
    assert_eq!(received(place), ["a.txt"]);

    let id = phone.share(pc, slow("b.mp4", &big));
    let next = phone.share(pc, quick("b.txt", &content(9)));
    phone.shared_so_far(id, 1).unwrap();
    let transfer = ui.find(|event| match event {
        UiEvent::FileProgress { transfer, name, .. } if name == "b.mp4" => Some(transfer),
        _ => None,
    });
    ui.ask(UiRequest::CancelFile { transfer });
    assert_eq!(
        (phone.shared(id).unwrap(), phone.shared(next).unwrap()),
        (SendEnd::Stopped, SendEnd::Stopped)
    );
    assert_eq!(received(place), ["a.txt"]);
    // Lo que se comparta después es otra cosa. «a.txt» se cuenta cuando esa tanda termina.
    Seen::until(&ui, |seen| !seen.batches.is_empty());
    let again = phone.share(pc, quick("b.txt", &content(9)));
    assert_eq!(phone.shared(again).unwrap(), SendEnd::Sent);
    assert_eq!(received(place), ["a.txt", "b.txt"]);

    // Y si el celular se va, o ya no puede leerlo.
    let mut broken = slow("c.mp4", &big);
    let mut read = broken.source;
    broken.source = Box::new(move |data, offset| {
        if offset > 2 * MB as u64 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        read(data, offset)
    });
    let id = phone.share(pc, broken);
    assert_eq!(phone.shared(id).unwrap(), SendEnd::Unreadable);
    let id = phone.share(pc, slow("d.mp4", &big));
    phone.shared_so_far(id, 1).unwrap();
    phone.leave(pc);
    assert_eq!(phone.shared(id).unwrap(), SendEnd::Gone);
    let seen = Seen::until(&ui, |seen| seen.failed.iter().any(|(_, name)| name == "d.mp4"));
    assert!(seen.failed.iter().any(|(_, name)| name == "c.mp4"));
    assert_eq!(received(place), ["a.txt", "b.txt"], "no queda nada a medias");
}

/// Durante un corte, el celular no puede decirle al PC que ya no lo envía.
#[test]
fn lo_que_se_cancela_durante_un_corte_no_deja_al_pc_esperando() {
    let pc_side = Pc::start();
    let ui = pc_side.place.ui();
    let (mut phone, pc) = visitor(&ui);
    let id = phone.share(pc, slow("a.mp4", &content(24 * MB)));
    phone.shared_so_far(id, 2 * MB as u64).unwrap();
    phone.endpoint().simulate_cut(true);
    pc_side.place.ui().until(|state| state.devices[0].path.is_none().then_some(()));
    phone.stop_sharing(id);
    assert_eq!(phone.shared(id).unwrap(), SendEnd::Cancelled);
    phone.endpoint().simulate_cut(false);
    pc_side.place.ui().until(|state| state.devices[0].path.is_some().then_some(()));
    let back = Instant::now();
    let seen = Seen::until(&ui, |seen| !seen.failed.is_empty());
    assert!(back.elapsed() < Duration::from_secs(5), "tardó {:?}", back.elapsed());
    assert_eq!(seen.failed, [(1, "a.mp4".to_owned())]);
    assert!(received(&pc_side.place).is_empty());
}

/// Un disco que se llena por otra cosa cuando ya se había visto que cabía.
struct Filling(usize);

impl Write for Filling {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(data.len()).ok_or(ErrorKind::StorageFull)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Lo que diga el PC le llega a la persona en palabras, y no estropea lo siguiente.
#[test]
fn el_celular_sabe_por_que_no_llego() {
    let session = session_of(std::process::id()).unwrap();
    let decide = move |name: &str, _: u64| {
        let place = arrivals::Place { session, path: PathBuf::from(name) };
        match name {
            "lleno" => Err((Some(session), Declined::NoSpace)),
            "nadie" => Err((None, Declined::NobodyThere)),
            "sin permiso" => Err((Some(session), Declined::CannotWrite)),
            "se llena" => Ok((place, Box::new(Filling(MB)) as _)),
            _ => Ok((place, Box::new(Filling(usize::MAX)) as _)),
        }
    };
    let pc_side = Pc::with(|options| options.landing = Landing::Someone(Arc::new(decide)));
    let ui = pc_side.place.ui();
    let (mut phone, pc) = visitor(&ui);
    let some = content(4 * MB);
    let cases = [
        ("lleno", SendEnd::NoSpace),
        ("nadie", SendEnd::NobodyThere),
        ("sin permiso", SendEnd::CannotWrite),
        ("se llena", SendEnd::NoSpace),
        ("cabe", SendEnd::Sent),
    ];
    let ids: Vec<u32> = cases.iter().map(|(name, _)| phone.share(pc, quick(name, &some))).collect();
    for ((name, how), id) in cases.iter().zip(ids) {
        assert_eq!(phone.shared(id).unwrap(), *how, "{name}");
    }
    let seen = Seen::until(&ui, |seen| !seen.batches.is_empty());
    let names = |list: &[(u32, String)]| list.iter().map(|(_, name)| name.clone()).collect::<Vec<_>>();
    // Sin nadie delante no se sabe para quién era: su nombre no se enseña en ninguna ventana.
    assert_eq!(names(&seen.failed), ["lleno", "sin permiso", "se llena"]);
    assert_eq!((names(&seen.whole), &seen.batches), (vec!["cabe".into()], &vec![(1, "cabe".into())]));
}

/// Mientras llega algo nadie corta esa conexión: ni la ventana al dejar de ver el celular, ni la persona al terminar la
/// sesión desde el PC.
#[test]
fn dejar_de_ver_el_celular_no_corta_lo_que_envia() {
    let pc_side = Pc::start();
    let ui = pc_side.place.ui();
    let (mut phone, pc) = visitor(&ui);
    let (id, big) = (phone.id(), content(16 * MB));
    let sent = phone.share(pc, slow("viaje.mp4", &big));
    phone.shared_so_far(sent, 1).unwrap();
    assert_eq!(number(&ui), 1);
    ui.ask(UiRequest::OpenPhone { id, view: ViewRequest::new(StreamKind::PhoneScreen) });
    ui.ask(UiRequest::ClosePhone { id });
    ui.ask(UiRequest::EndSession { id });
    assert_eq!(phone.shared(sent).unwrap(), SendEnd::Sent);
    assert!(is_there(&pc_side.place, "viaje.mp4", &big));
}

/// Con los dos núcleos y sin ninguna sesión abierta. Lo que dice solo sale del servicio si hay alguien delante para verlo.
#[test]
fn una_notificacion_del_celular_llega_a_la_ventana_y_no_a_los_registros() {
    let place = Place::new();
    let _console = Console::start(&place, free_port(), &["--sintetico"]);
    let ui = place.ui();
    let (mut phone, pc) = joined(&ui);
    // El servicio pregunta a Windows de verdad si está bloqueado, y puede estarlo.
    let attended = |phone: &mut Sim| {
        let state = phone.state_of(pc).unwrap();
        state.user_session && !state.locked
    };
    let before = attended(&mut phone);

    let alert = Alert {
        key: 7,
        package: "com.whatsapp".into(),
        app: "WhatsApp".into(),
        title: "Ana-secreta".into(),
        text: "¿Vienes? 🙂 secreto".into(),
    };
    // La confirma, la enseñe o no. Repetida igual, otra vez.
    for _ in 0..2 {
        assert!(phone.alert(pc, alert.clone()).unwrap());
    }
    assert!(phone.alert_gone(pc, 7).unwrap());
    let mut told = Vec::new();
    ui.find(|event| match event {
        UiEvent::PhoneAlert { id, alert, .. } => {
            told.push((id, alert));
            None
        }
        UiEvent::PhoneAlertGone { key: 7, .. } => Some(()),
        _ => None,
    });
    // Si justo entonces alguien lo bloqueó, no se sabe qué tocaba.
    if attended(&mut phone) == before {
        let expected = if before { vec![(phone.id(), alert); 2] } else { Vec::new() };
        assert_eq!(told, expected, "con Windows bloqueado no sale del servicio");
    }
    for name in ["servicio", "agente"] {
        let log = place.log(name);
        assert!(!log.contains("secret") && !log.contains("whatsapp"), "{log}");
    }
}
