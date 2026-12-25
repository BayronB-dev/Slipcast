//! Qué pasa cuando un codificador falla: se sigue con el mismo o con otro, sin cortar la sesión y sin que quien
//! mira tenga que hacer nada.
#![cfg(windows)]

mod video_util;

use crossbeam_channel::{unbounded, Receiver};
use mirror_host::agent::video::synthetic::{Scene, SyntheticSource};
use mirror_host::agent::video::{Sabotage, VideoCommand, VideoOptions, VideoOutput, VideoPipeline};
use mirror_host::ipc::{random_name, read_all, Access, Listener, Sender};
use mirror_proto::ipc::{EncodeParams, FromAgent, RateMode, ToAgent, Via, VideoAbility, VideoPacket};
use mirror_proto::session::{Codec, NoPicture, Quality};
use parking_lot::Mutex;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use video_util::*;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const PARAMS: EncodeParams = EncodeParams {
    codec: Codec::Hevc,
    max_width: 1920,
    max_height: 1920,
    fps: 60,
    bitrate_bps: 20_000_000,
    monitor: 0,
    audio: false,
    quality: Quality::Auto,
};

struct Rig {
    pipeline: VideoPipeline,
    outputs: Receiver<(Instant, VideoOutput)>,
    scene: Arc<Mutex<Scene>>,
    _turn: MutexGuard<'static, ()>,
}

impl Rig {
    fn new(options: VideoOptions) -> Self {
        let turn = turn();
        let scene = Arc::new(Mutex::new(Scene { scroll: 5, ..Scene::default() }));
        let (sink, outputs) = unbounded();
        let seen = scene.clone();
        let source = move || -> Box<dyn mirror_host::agent::video::source::Source> {
            Box::new(SyntheticSource::new(seen))
        };
        let pipeline =
            VideoPipeline::spawn(options, source, move |output| _ = sink.send((Instant::now(), output)));
        Self { pipeline, outputs, scene, _turn: turn }
    }

    /// Espera la primera salida que cumpla la condición.
    fn find<T>(&self, mut pick: impl FnMut(VideoOutput) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, output) = self.outputs.recv_deadline(deadline).expect("no llegó lo que se esperaba");
            if let Some(found) = pick(output) {
                return found;
            }
        }
    }

    /// Lo que el motor dice que puede cuando ya usa ese codificador.
    fn using(&self, name: &str) -> VideoAbility {
        self.find(|output| match output {
            VideoOutput::Ability(ability) => {
                ability.using.is_some_and(|step| step.name() == name).then_some(ability)
            }
            _ => None,
        })
    }

    /// Los cuadros hasta que haya `count` de ese codificador, y con cuál salió cada uno.
    fn watch(&self, until: &str, count: usize) -> Watched {
        let (mut using, mut seen, mut watched) = (String::new(), 0, Watched::default());
        self.find(|output| {
            match output {
                VideoOutput::Ability(ability) => using = ability.using.unwrap().name(),
                VideoOutput::NoPicture { text, .. } => {
                    panic!("se sigue con otro, no hay que decir nada: {text}")
                }
                VideoOutput::Info(info, _) => watched.told = Some(info.codec),
                VideoOutput::Packet(packet) => {
                    assert_eq!(watched.told, Some(packet.codec), "el formato nuevo se anuncia antes");
                    seen += (using == until) as usize;
                    watched.packets.push((using.clone(), packet));
                }
                _ => {}
            }
            (seen == count).then_some(())
        });
        watched
    }
}

#[derive(Default)]
struct Watched {
    packets: Vec<(String, VideoPacket)>,
    told: Option<Codec>,
}

impl Watched {
    /// Con qué codificador salió cada tramo, cuántos cuadros y cuánto hubo que esperar al primero.
    ///
    /// De paso comprueba lo que necesita quien mira: que la numeración siga, que cada tramo empiece por una
    /// clave y que todo lo que va en H.264 se decodifique.
    fn runs(&self) -> Vec<(String, usize, Duration)> {
        let (mut runs, mut decoder) = (Vec::<(String, usize, Duration)>::new(), Decoder::new());
        for (at, (using, packet)) in self.packets.iter().enumerate() {
            let last = at.checked_sub(1).map(|last| &self.packets[last]);
            if let Some((_, last)) = last {
                assert_eq!(packet.frame_id, last.frame_id.wrapping_add(1), "los números siguen");
            }
            if packet.keyframe {
                let gap = last.map_or(0, |(_, last)| packet.encoded_us - last.encoded_us);
                runs.push((using.clone(), 0, Duration::from_micros(gap)));
                decoder = Decoder::new();
            } else {
                assert_eq!(runs.last().unwrap().0, *using, "otro codificador empieza por una clave");
            }
            runs.last_mut().unwrap().1 += 1;
            if packet.codec == Codec::H264 {
                assert!(decoder.decode(&packet.data).is_some(), "el cuadro {at} no se decodifica");
            }
        }
        println!("{runs:?}");
        runs
    }
}

fn sabotage(via: Via, after: u32, hangs: bool) -> VideoOptions {
    VideoOptions { sabotage: Some(Sabotage { via, after, hangs }), ..Default::default() }
}

#[test]
fn con_un_error_se_reabre_el_mismo_y_con_dos_se_pasa_al_siguiente() {
    let rig = Rig::new(sabotage(Via::Nvenc, 30, false));
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    let runs = rig.watch("vendor:h264", 30).runs();
    let order: Vec<(&str, usize)> = runs.iter().map(|(using, frames, _)| (using.as_str(), *frames)).collect();
    let (hevc, h264) = (("nvenc:hevc", 30), ("nvenc:h264", 30));
    assert_eq!(order, [hevc, hevc, h264, h264, ("vendor:h264", 30)]);
    for (using, _, gap) in &runs[1..] {
        assert!(*gap < Duration::from_millis(100), "{gap:?} sin imagen hasta {using}");
    }
}

#[test]
fn el_que_deja_de_contestar_no_tiene_otra_oportunidad() {
    let rig = Rig::new(sabotage(Via::Nvenc, 30, true));
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    let runs = rig.watch("vendor:h264", 30).runs();
    let order: Vec<(&str, usize)> = runs.iter().map(|(using, frames, _)| (using.as_str(), *frames)).collect();
    assert_eq!(order, [("nvenc:hevc", 30), ("nvenc:h264", 30), ("vendor:h264", 30)]);
    for (using, _, gap) in &runs[1..] {
        // De ellos, 250 son el plazo; abrir el de la tarjeta por Windows son otros 60.
        assert!(*gap < Duration::from_millis(350), "{gap:?} sin imagen hasta {using}");
    }
}

/// Al abrir o cerrar un juego, Windows cambia de modo y la tarjeta se para un momento: a su codificador se le da por
/// colgado sin estarlo. No puede quedar codificando el procesador hasta que quien mira se vaya.
#[test]
fn con_otra_resolucion_se_vuelve_a_probar_el_mejor() {
    let rig = Rig::new(sabotage(Via::Nvenc, 30, true));
    rig.pipeline.send(VideoCommand::Start(EncodeParams { codec: Codec::H264, ..PARAMS }));
    assert_eq!(rig.watch("vendor:h264", 30).runs().len(), 2);
    rig.scene.lock().size = (1280, 1024);
    rig.using("nvenc:h264");
}

/// El último recurso también está probado como tal, y no solo forzándolo.
#[test]
fn si_la_tarjeta_no_puede_sigue_el_de_windows() {
    let avoid = [Codec::Hevc, Codec::H264].map(|codec| (Via::Nvenc, codec)).to_vec();
    let rig = Rig::new(VideoOptions { avoid, ..sabotage(Via::Vendor, 30, true) });
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    let runs = rig.watch("windows:h264", 30).runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs[1].2 < Duration::from_millis(350), "{:?} sin imagen", runs[1].2);
}

/// Esperar dos segundos a uno que nunca da el primer cuadro solo se puede hacer antes de que llegue nadie.
#[test]
fn lo_que_no_funciona_se_descubre_antes_de_que_alguien_se_conecte() {
    let avoid = [Codec::Hevc, Codec::H264].map(|codec| (Via::Nvenc, codec)).to_vec();
    let rig = Rig::new(VideoOptions { avoid, ..sabotage(Via::Vendor, 0, true) });
    let before = rig.using("vendor:h264");
    assert_eq!(before.codecs, [Codec::H264], "se cuenta antes de probarlo");
    let after = rig.using("windows:h264");
    assert!(!after.gpu.is_empty() && after.driver.split('.').count() == 4, "{after:?}");
    assert!(after.max_side == 1920 && after.max_fps <= 60, "{after:?}");

    let asked = Instant::now();
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    let runs = rig.watch("", 0).packets;
    assert!(runs.is_empty());
    let first = rig.find(|output| match output {
        VideoOutput::Packet(packet) => Some(packet),
        _ => None,
    });
    assert!(first.keyframe && first.codec == Codec::H264);
    assert!(asked.elapsed() < Duration::from_millis(400), "tardó {:?}", asked.elapsed());
}

#[test]
fn sin_ningun_codificador_se_dice_y_se_sigue_probando() {
    let options = VideoOptions { only: Some(Via::Nvenc), ..sabotage(Via::Nvenc, 0, false) };
    let rig = Rig::new(options);
    // Primero por qué no hay imagen y después que no puede.
    let unable = || {
        let mut told = None;
        let codecs = rig.find(|output| match output {
            VideoOutput::NoPicture { why, .. } => {
                told = Some(why);
                None
            }
            VideoOutput::Ability(ability) => told.map(|_| ability.codecs),
            _ => None,
        });
        assert_eq!((told, codecs), (Some(NoPicture::NoEncoder), Vec::new()));
    };
    unable();
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    unable();
    // Lo vuelve a intentar sin que se lo pidan.
    rig.using("nvenc:hevc");
    rig.using("nvenc:h264");
}

/// Con 200 kbps no hay calidad tan mala que baste para una página que se desplaza a 1080p.
#[test]
fn a_quien_no_respeta_la_tasa_se_le_reparte_de_otra_manera() {
    let rig = Rig::new(VideoOptions { only: Some(Via::Vendor), ..Default::default() });
    let before = rig.using("vendor:h264").using.unwrap();
    assert_eq!(before.rate, RateMode::Own);
    rig.pipeline.send(VideoCommand::Start(EncodeParams { bitrate_bps: 200_000, ..PARAMS }));
    let after = rig.using("vendor:h264").using.unwrap();
    assert_eq!(after.rate, RateMode::Driver);
    rig.find(|output| match output {
        VideoOutput::Packet(packet) => Some(packet).filter(|packet| packet.keyframe),
        _ => None,
    });
}

#[test]
fn sin_tarjeta_grafica_tambien_hay_imagen() {
    let rig = Rig::new(VideoOptions { warp: true, ..Default::default() });
    let ability = rig.using("windows:h264");
    assert_eq!(ability.codecs, [Codec::H264], "ni siquiera se prueban los de una tarjeta");
    rig.pipeline.send(VideoCommand::Start(PARAMS));
    let started = Instant::now();
    let mut decoder = Decoder::new();
    for _ in 0..30 {
        let packet = rig.find(|output| match output {
            VideoOutput::Packet(packet) => Some(packet),
            _ => None,
        });
        assert!(decoder.decode(&packet.data).is_some());
    }
    assert!(started.elapsed() < Duration::from_secs(3), "tardó {:?}", started.elapsed());
}

/// Si el controlador tira el agente al preparar el primero, el servicio tiene que saber ya cuál era; y al
/// siguiente agente le dice cuál evitar.
#[test]
fn el_agente_cuenta_cual_va_a_probar_y_evita_los_que_le_digan() {
    let _turn = turn();
    let name = random_name().unwrap();
    let listener = Listener::bind(&name, Access::Private).unwrap();
    let mut agent = Command::new(env!("CARGO_BIN_EXE_slipcast-host"))
        .args([
            "agente",
            "--sintetico",
            "--evitar",
            "nvenc:hevc",
            "--codificador",
            "nvenc",
            "--tuberia",
            &name,
        ])
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap();
    let pipe =
        Arc::new(listener.accept_only(&[], Some(Duration::from_secs(20))).unwrap().expect("no se conectó"));
    let service = Sender::<ToAgent>::spawn(pipe.clone(), "prueba").unwrap();
    let mut told = Vec::new();
    read_all(&pipe, |message: FromAgent| {
        let done = matches!(message, FromAgent::Ability(_));
        told.push(message);
        !done
    });
    service.send(&ToAgent::Exit);
    let ended = agent.wait().unwrap();
    assert!(matches!(told[..], [FromAgent::Ready { .. }, FromAgent::Ability(_)]), "{told:?}");
    let FromAgent::Ability(ability) = &told[1] else { unreachable!() };
    assert_eq!(ability.using.unwrap().name(), "nvenc:h264");
    assert_eq!((&ability.codecs[..], ability.max_fps, ability.max_side), (&[Codec::H264][..], 240, 4096));
    assert!(ended.success(), "{ended:?}");
}
