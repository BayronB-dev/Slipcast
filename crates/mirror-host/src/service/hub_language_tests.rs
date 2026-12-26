//! Dos personas delante de dos ventanas del mismo PC, una en español y otra en inglés: cada una lee todo en el suyo.

use super::*;
use crate::agent::video::trial::{Date, EncoderFacts, Machine, Outcome, Piece};
use crate::language_tests::is_spanish;

/// La de siempre está en español; esta, en inglés.
const ENGLISH: UiId = 2;

fn two_windows() -> Bench {
    let mut bench = Bench::new();
    bench.give(Input::Ui(ENGLISH, UiRequest::Subscribe));
    bench.give(Input::Ui(ENGLISH, UiRequest::Language(Language::En)));
    bench.out.clear();
    bench
}

/// Lo que se le dice a cada una: primero a la española.
fn told_to_both<T>(bench: &mut Bench, mut pick: impl FnMut(UiEvent) -> Option<T>) -> [Vec<T>; 2] {
    let mut told = [Vec::new(), Vec::new()];
    for output in bench.take() {
        let Output::Ui(ui, event) = output else { continue };
        told[usize::from(ui == ENGLISH)].extend(pick(event));
    }
    told
}

fn errors(bench: &mut Bench) -> [Vec<String>; 2] {
    told_to_both(bench, |event| if let UiEvent::Error { text } = event { Some(text) } else { None })
}

fn diagnostics(bench: &mut Bench) -> [Vec<(String, String)>; 2] {
    bench.out.clear();
    bench.ui(UiRequest::Diagnostics);
    bench.give(Input::Ui(ENGLISH, UiRequest::Diagnostics));
    told_to_both(bench, |event| if let UiEvent::Diagnostics(told) = event { Some(told.lines) } else { None })
        .map(|mut told| told.pop().unwrap())
}

#[test]
fn cada_ventana_lee_los_avisos_en_su_idioma() {
    let mut bench = two_windows();
    // Lo que va a las dos: quien no pidió el archivo también lo ve.
    bench.ui(UiRequest::Rename { id: a(), name: "El de Ana".into() });
    bench.ui(UiRequest::SendFile { id: a(), path: "x".into() });
    bench.give(Input::File { transfer: 1, news: News::Opened { size: 9 } });
    bench.out.clear();
    bench.core(Event::Disconnected { peer: a(), reason: DisconnectReason::Unreachable });
    assert_eq!(
        errors(&mut bench),
        [
            ["No se pudo enviar: «El de Ana» no responde."],
            ["Couldn't send it: “El de Ana” isn't responding."],
        ]
    );

    // Lo que es de una sola.
    bench.give(Input::Ui(ENGLISH, UiRequest::SendFile { id: b(), path: r"C:\fotos\playa.jpg".into() }));
    let news = News::failed(&std::io::ErrorKind::NotFound.into());
    bench.give(Input::File { transfer: 2, news });
    let wrong = || {
        UiRequest::SetSettings(Settings {
            cloud: CloudChoice::Own,
            cloud_url: Some("http://sin-cifrar.dev".into()),
            ..Settings::default()
        })
    };
    bench.ui(wrong());
    bench.give(Input::Ui(ENGLISH, wrong()));
    let [spanish, english] = errors(&mut bench);
    assert_eq!(spanish, ["Escribe la dirección del punto de encuentro así: https://servidor"]);
    assert_eq!(
        english,
        [
            "Couldn't send “playa.jpg”: it doesn't exist.",
            "Enter the meeting point's address like this: https://server",
        ]
    );
}

/// En Windows pregunta el servicio, que no sabe quién está delante: lo sabe la ventana que abrió la puerta.
#[test]
fn windows_pregunta_en_el_idioma_de_la_ventana_que_abrio_la_puerta() {
    let mut bench = two_windows();
    let mut asks_in = |ui, nameless: &str| {
        bench.give(Input::Ui(ui, UiRequest::BeginPairing { cable: false }));
        bench.out.clear();
        bench.core(Event::PairingAsk { name: "📱".into(), left: 3 });
        let ask = UiEvent::PairingAsk { name: nameless.into(), left: 3 };
        assert!(matches!(&bench.take()[..], [Output::Ui(to, event)] if *to == ui && *event == ask));
        bench.core(Event::PairingApproval { token: ui, name: "📱".into(), kind: DeviceKind::Phone });
        let asked = bench.pick(|output| match output {
            Output::AskWindows { newcomer, .. } => Some(newcomer),
            _ => None,
        });
        assert_eq!(asked[0].name, nameless);
        asked[0].language
    };
    assert_eq!(asks_in(ENGLISH, "Phone"), Language::En);
    assert_eq!(asks_in(UI, "Celular"), Language::Es);
}

/// Con de todo: un celular que mira, otro que se corta, el router cerrado, un fallo del video y una prueba.
fn eventful() -> Bench {
    let mut bench = two_windows();
    bench.core(Event::Listening { port: 47_822 });
    bench.core(Event::PortMapping { external: None, error: Some(PortProblem::Shared) });
    bench.give(Input::Wake(WakeStatus {
        adapter: Some("Realtek PCIe GbE".into()),
        wired: true,
        armed: mirror_proto::ipc::Answer::Yes,
        model: "PRIME B450M-A II".into(),
        sleep: SleepPlan { after_s: Some(3_600), modern: true, battery: true },
        ..WakeStatus::default()
    }));
    bench.ui(UiRequest::SetSettings(Settings { keep_available: true, ..Settings::default() }));
    bench.connect(a(), Some(view()));
    bench.core(Event::Stats { peer: a(), stats: LinkStats::default() });
    bench.core(Event::Report { peer: a(), report: RxReport::default() });
    bench.agent(FromAgent::Stats(EncoderStats { fps: 60.0, ..EncoderStats::default() }));
    bench.agent(FromAgent::StreamInfo(StreamInfo {
        stream: StreamKind::PcScreen,
        codec: Codec::Hevc,
        width: 1920,
        height: 1080,
        fps: 60,
        source_width: 1920,
        source_height: 1080,
        monitor: 0,
    }));
    bench.connect(b(), None);
    bench.core(Event::Interrupted { peer: b() });
    let text = both("no se pudo capturar la pantalla: 0x887A0004", "couldn't capture the screen: 0x887A0004");
    bench.agent(FromAgent::NoPicture { why: NoPicture::OtherGpu, text });
    let step = VideoStep { via: Via::Windows, codec: Codec::H264, rate: RateMode::Own };
    let facts = EncoderFacts {
        name: both("H264, que no deja ajustar: tasa", "H264, which doesn't allow setting: bitrate"),
        ..Default::default()
    };
    bench.give(Input::VideoTested(vec![
        Note::Machine(Machine {
            mirror: "0.5.0".into(),
            date: Date { year: 2026, month: 12, day: 26 },
            windows: "Windows 10.0.26200 Professional".into(),
            processor: "Ryzen".into(),
            threads: 12,
            on_battery: false,
            cards: Vec::new(),
            screens: Vec::new(),
        }),
        Note::Tested(Piece::Capture(0), Outcome::Captured { first_ms: 35.0, images: 60 }),
        Note::Tested(Piece::Encoder(0, step), Outcome::Encoded(facts)),
        Note::Done,
    ]));
    bench
}

/// Las mismas filas, en el mismo orden, y sin una palabra del otro idioma.
#[test]
fn el_diagnostico_sale_entero_en_el_idioma_de_cada_ventana() {
    let mut bench = eventful();
    let [spanish, english] = diagnostics(&mut bench);
    // `cargo test -p mirror-host --lib el_diagnostico_sale -- --nocapture`: para leerlo seguido, como la persona.
    english.iter().for_each(|(name, value)| println!("{name}: {value}"));
    assert_eq!(spanish.len(), english.len());
    assert!(english.len() >= 30, "{}", english.len());
    for ((spanish, _), (name, value)) in spanish.iter().zip(&english) {
        assert!(!is_spanish(name) && !is_spanish(value), "{spanish} → {name}: {value}");
    }
    let find = |lines: &[(String, String)], name: &str| {
        lines.iter().find(|(found, _)| found == name).unwrap_or_else(|| panic!("falta {name}")).1.clone()
    };
    for (name, value, en_name, en_value) in [
        (
            "Se duerme solo",
            "tras 1 hora sin usarlo, con suspensión moderna",
            "Goes to sleep by itself",
            "after 1 hour without use, with Modern Standby",
        ),
        ("Pantalla 1", "1920x1080 a 165 Hz", "Screen 1", "1920x1080 at 165 Hz"),
        (
            "Último fallo del video",
            "no se pudo capturar la pantalla: 0x887A0004",
            "Last video failure",
            "couldn't capture the screen: 0x887A0004",
        ),
        (
            "Prueba de video",
            "26 de diciembre, este PC no puede mostrar su pantalla",
            "Video test",
            "December 26, this PC can't show its screen",
        ),
        ("Celular 2", "se cortó y está volviendo", "Celular 2", "it dropped and is reconnecting"),
    ] {
        assert_eq!(find(&spanish, name), value);
        assert_eq!(find(&english, en_name), en_value);
    }
}

/// La prueba la hace otro proceso, que no sabe quién la pidió: quien cambie de idioma después la lee en el nuevo.
#[test]
fn la_prueba_de_video_se_redacta_al_ensenarla() {
    let mut bench = two_windows();
    let row = |lines: &[(String, String)]| {
        lines.iter().rfind(|(name, _)| ["Prueba de video", "Video test"].contains(&name.as_str())).cloned()
    };
    bench.ui(UiRequest::TestVideo);
    let pair = |name: &str, value: &str| Some((name.to_owned(), value.to_owned()));
    let running = [pair("Prueba de video", "en marcha"), pair("Video test", "running")];
    assert_eq!(diagnostics(&mut bench).map(|lines| row(&lines)), running);
    bench.give(Input::VideoTested(vec![Note::Unable(both("no llegó a empezar", "it didn't start"))]));
    let ended = [pair("Prueba de video", "no llegó a empezar"), pair("Video test", "it didn't start")];
    assert_eq!(diagnostics(&mut bench).map(|lines| row(&lines)), ended);
    bench.ui(UiRequest::Language(Language::En));
    let [first, second] = diagnostics(&mut bench);
    assert_eq!(first, second);
}

#[test]
fn el_informe_va_en_el_idioma_de_quien_lo_guarda() {
    let mut bench = eventful();
    let mut asked = |ui| {
        bench.give(Input::Ui(ui, UiRequest::Report { window: String::new() }));
        bench
            .pick(|output| match output {
                Output::Report { language, lines, names, .. } => Some((language, lines, names)),
                _ => None,
            })
            .remove(0)
    };
    let (language, lines, names) = asked(ENGLISH);
    assert_eq!(language, Language::En);
    assert!(lines.iter().any(|(name, value)| (name.as_str(), value.as_str()) == ("Version", "0.4.0")));
    let names: Vec<_> = names.iter().map(|(name, other)| (name.as_str(), other.as_str())).collect();
    for expected in [("PC", "This PC"), ("Celular 1", "Phone 1"), ("Celular 2", "Phone 2")] {
        assert!(names.contains(&expected), "{expected:?} en {names:?}");
    }
    let (language, lines, _) = asked(UI);
    assert!(language == Language::Es && lines.iter().any(|(name, _)| name == "Versión"));
}
