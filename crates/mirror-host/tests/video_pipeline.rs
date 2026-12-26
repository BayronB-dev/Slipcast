//! La canalización completa sobre un escritorio de mentira que puede cambiar de
//! tamaño, bloquearse o desconectarse sin molestar a nadie. Todo tiene que valer igual
//! con cualquier codificador: ver `every_encoder`.
#![cfg(windows)]

mod video_util;

use crossbeam_channel::{unbounded, Receiver};
use mirror_host::agent::video::gpu::Gpu;
use mirror_host::agent::video::screens::Place;
use mirror_host::agent::video::source::{Pointer, Source, Surface, Trouble, Update};
use mirror_host::agent::video::synthetic::{Scene, SyntheticSource};
use mirror_host::agent::video::{SurfaceRect, VideoCommand, VideoOptions, VideoOutput, VideoPipeline};
use mirror_proto::ipc::{EncodeParams, Via, VideoPacket};
use mirror_proto::session::{Codec, DesktopState, MonitorInfo, NoPicture, Point, Quality, StreamInfo};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use video_util::*;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const PARAMS: EncodeParams = EncodeParams {
    codec: Codec::H264,
    max_width: 1920,
    max_height: 1920,
    fps: 60,
    bitrate_bps: 20_000_000,
    monitor: 0,
    audio: false,
    quality: Quality::Auto,
};

struct Stage {
    pipeline: VideoPipeline,
    outputs: Receiver<VideoOutput>,
    scene: Arc<Mutex<Scene>>,
    /// Veces que el bucle miró si había algo nuevo.
    laps: Arc<AtomicU32>,
    opens: Arc<AtomicU32>,
    /// Conectaron o quitaron una pantalla.
    replugged: Arc<AtomicBool>,
    /// Windows corta la captura cada vez que se abre.
    cut: Arc<AtomicBool>,
    _turn: MutexGuard<'static, ()>,
}

impl Stage {
    fn new(via: Via, scene: Scene) -> Self {
        let turn = turn();
        let scene = Arc::new(Mutex::new(scene));
        let (sink, outputs) = unbounded();
        let (laps, opens) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (replugged, cut) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let counted = Counted {
            source: SyntheticSource::new(scene.clone()),
            laps: laps.clone(),
            opens: opens.clone(),
            replugged: replugged.clone(),
            cut: cut.clone(),
        };
        let options = VideoOptions { only: Some(via), ..Default::default() };
        let pipeline =
            VideoPipeline::spawn(options, move || Box::new(counted), move |output| _ = sink.send(output));
        Self { pipeline, outputs, scene, laps, opens, replugged, cut, _turn: turn }
    }

    fn started(via: Via, scene: Scene) -> (Self, VideoPacket) {
        let stage = Self::new(via, scene);
        stage.pipeline.send(VideoCommand::Start(PARAMS));
        let first = stage.packet();
        (stage, first)
    }

    /// Espera la primera salida que cumpla la condición.
    fn find<T>(&self, mut pick: impl FnMut(VideoOutput) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let output = self.outputs.recv_deadline(deadline).expect("no llegó lo que se esperaba");
            if let Some(found) = pick(output) {
                return found;
            }
        }
    }

    fn packet(&self) -> VideoPacket {
        self.find(packet)
    }

    fn info(&self) -> (StreamInfo, SurfaceRect) {
        self.find(|output| match output {
            VideoOutput::Info(info, rect) => Some((info, rect)),
            _ => None,
        })
    }

    /// El próximo cuadro clave y todo lo que no es video hasta entonces.
    fn until_keyframe(&self) -> (Vec<VideoOutput>, VideoPacket) {
        let mut told = Vec::new();
        let key = self.find(|output| match output {
            VideoOutput::Packet(packet) => Some(packet).filter(|packet| packet.keyframe),
            other => {
                told.push(other);
                None
            }
        });
        (told, key)
    }

    /// Todo lo que sale durante un rato.
    fn record(&self, time: Duration) -> Vec<VideoOutput> {
        let deadline = Instant::now() + time;
        std::iter::from_fn(|| self.outputs.recv_deadline(deadline).ok()).collect()
    }

    fn packets(&self, time: Duration) -> Vec<VideoPacket> {
        self.record(time).into_iter().filter_map(packet).collect()
    }
}

struct Counted {
    source: SyntheticSource,
    laps: Arc<AtomicU32>,
    opens: Arc<AtomicU32>,
    replugged: Arc<AtomicBool>,
    cut: Arc<AtomicBool>,
}

impl Source for Counted {
    fn place(&mut self, monitor: u8) -> anyhow::Result<Place> {
        self.source.place(monitor)
    }

    fn open(&mut self, gpu: &Gpu, monitor: u8) -> Result<Surface, Trouble> {
        self.laps.fetch_add(1, Ordering::Relaxed);
        self.opens.fetch_add(1, Ordering::Relaxed);
        self.replugged.store(false, Ordering::Relaxed);
        self.source.open(gpu, monitor)
    }

    fn next(&mut self, timeout: Duration) -> Result<Update, Trouble> {
        self.laps.fetch_add(1, Ordering::Relaxed);
        if self.cut.load(Ordering::Relaxed) {
            return Err(Trouble::Lost);
        }
        self.source.next(timeout)
    }

    fn close(&mut self) {
        self.source.close();
    }

    fn outdated(&self) -> bool {
        self.replugged.load(Ordering::Relaxed)
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        self.source.monitors()
    }

    fn desktop(&self) -> DesktopState {
        self.source.desktop()
    }
}

fn packet(output: VideoOutput) -> Option<VideoPacket> {
    match output {
        VideoOutput::Packet(packet) => Some(packet),
        _ => None,
    }
}

/// Procesador gastado por todos los hilos de esta prueba.
fn cpu_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) }.unwrap();
    let hns = |time: FILETIME| (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
    Duration::from_nanos((hns(times[2]) + hns(times[3])) * 100)
}

fn moving() -> Scene {
    Scene { scroll: 5, ..Scene::default() }
}

fn consecutive(packets: &[VideoPacket]) -> bool {
    packets.windows(2).all(|w| w[1].frame_id == w[0].frame_id.wrapping_add(1))
}

/// Cada prueba, con el codificador de NVIDIA, con el de la tarjeta a través de Windows y con el de Windows.
macro_rules! every_encoder {
    ($($name:ident),* $(,)?) => {
        every_encoder!(con_nvenc: Nvenc, $($name),*);
        every_encoder!(con_la_tarjeta: Vendor, $($name),*);
        every_encoder!(con_windows: Windows, $($name),*);
    };
    ($module:ident: $via:ident, $($name:ident),*) => {
        mod $module {
            $(#[test]
            fn $name() {
                super::$name(super::Via::$via);
            })*
        }
    };
}

every_encoder! {
    lo_primero_es_el_estado_y_un_cuadro_clave,
    avisos_de_perdida_absurdos_no_hacen_dano,
    las_claves_pedidas_salen_al_instante_pero_con_limite,
    un_cambio_de_resolucion_se_recupera_solo,
    un_escritorio_prohibido_avisa_y_vuelve_sin_empezar_de_nuevo,
    sin_pantalla_avisa_y_sigue_intentando,
    parametros_absurdos_dan_un_video_razonable,
    una_averia_se_cuenta_y_se_supera_empezando_de_nuevo,
    quieta_se_afina_y_despues_casi_no_gasta,
    la_tasa_cambia_en_marcha_y_quien_llega_despues_recibe_todo,
    el_cursor_avisa_aunque_la_pantalla_este_quieta,
    parado_no_emite_nada,
    el_bucle_nunca_gira_en_vacio,
    sin_nada_que_capturar_el_hilo_descansa,
    varios_cambios_seguidos_no_dejan_sin_claves_a_quien_las_pide,
    una_perdida_sin_arreglo_no_espera_su_clave,
    al_conectar_otra_pantalla_mira_de_nuevo_cuales_hay,
    un_cambio_de_ventana_no_hace_cola_en_la_red,
    quien_llega_no_espera_su_primera_imagen,
}

fn lo_primero_es_el_estado_y_un_cuadro_clave(via: Via) {
    let stage = Stage::new(via, Scene { size: (1600, 900), ..moving() });
    stage.pipeline.send(VideoCommand::Start(EncodeParams { max_width: 1280, max_height: 1280, ..PARAMS }));
    let (before, first) = stage.until_keyframe();
    assert!(first.keyframe && !first.recovery && first.codec == Codec::H264);
    assert!(first.encoded_us > first.capture_us);

    let info = before.iter().find_map(|output| match output {
        VideoOutput::Info(info, rect) => Some((*info, *rect)),
        _ => None,
    });
    let (info, rect) = info.expect("el tamaño se anuncia antes del primer cuadro");
    assert_eq!((info.width, info.height, info.fps), (1280, 720, 60));
    assert_eq!((info.source_width, info.source_height), (1600, 900));
    assert_eq!(rect, SurfaceRect { left: 0, top: 0, width: 1600, height: 900 });
    assert!(before.iter().any(|output| matches!(output, VideoOutput::Monitors(list) if list.len() == 1)));
    assert!(before.iter().any(|output| matches!(output, VideoOutput::Desktop(state) if !state.secure)));
    let shape = before.iter().find_map(|output| match output {
        VideoOutput::Shape(shape) => Some(shape.id),
        _ => None,
    });
    let cursor = before.iter().find_map(|output| match output {
        VideoOutput::Cursor { pos, visible, shape } => Some((*pos, *visible, *shape)),
        _ => None,
    });
    let pos = Point { x: 4098, y: 7290 };
    assert_eq!(cursor, Some((pos, true, shape.expect("la forma va antes que la posición"))));

    let (mut last, mut seconds) = (first, Vec::new());
    // Con el equipo ocupado puede quedarse corto un momento. Tres segundos seguidos, no.
    let steady = (0..3).any(|_| {
        let mut packets = vec![last.clone()];
        packets.extend(stage.packets(Duration::from_secs(1)));
        assert!(consecutive(&packets));
        last = packets.pop().unwrap();
        let keys = packets.iter().skip(1).chain([&last]).filter(|packet| packet.keyframe).count();
        seconds.push((packets.len() + 1, keys));
        keys == 0 && (54..=66).contains(&(packets.len() + 1))
    });
    assert!(steady, "cuadros y claves de cada segundo: {seconds:?}");
}

/// NVENC conserva dieciséis cuadros en los que apoyarse.
#[test]
fn con_nvenc_una_perdida_se_recupera_sin_cuadro_clave() {
    let (stage, first) = Stage::started(Via::Nvenc, moving());
    let mut received = vec![first];
    received.extend((0..30).map(|_| stage.packet()));
    // Los dos siguientes se pierden por el camino.
    let lost = [stage.packet(), stage.packet()];
    let request = VideoCommand::Invalidate { first: lost[0].frame_id, last: lost[1].frame_id };
    stage.pipeline.send(request);
    let mut useless = 0;
    let recovery = stage.find(|output| {
        let packet = packet(output)?;
        assert!(!packet.keyframe, "bastaba con apoyarse en un cuadro anterior");
        useless += 1;
        packet.recovery.then_some(packet)
    });
    assert!(useless <= 3, "tardó {useless} cuadros");

    // El aviso se repite mientras viaja la respuesta: no hay que responder dos veces.
    for _ in 0..5 {
        stage.pipeline.send(request);
    }
    let packets = stage.packets(Duration::from_millis(400));
    assert!(packets.iter().all(|packet| !packet.recovery && !packet.keyframe));

    // Si lo que se perdió fue la respuesta, sí; y de lo anterior ya no queda nada.
    let request = VideoCommand::Invalidate { first: recovery.frame_id, last: recovery.frame_id };
    stage.pipeline.send(request);
    assert!(stage.packets(Duration::from_millis(200)).iter().any(|packet| packet.keyframe));

    // Lo que recibió el otro lado se ve entero, y el último se parece al anterior.
    let mut decoder = Decoder::new();
    let pictures: Vec<_> =
        received.iter().map(|packet| decoder.decode(&packet.data).expect("cuadro ilegible")).collect();
    let recovered = decoder.decode(&recovery.data).expect("el cuadro de recuperación no se decodifica");
    let healthy = pictures[29].psnr(&pictures[30]);
    let after = pictures[30].psnr(&recovered);
    assert!(
        (after - healthy).abs() < 4.0,
        "{healthy:.1} dB entre cuadros normales y {after:.1} tras el salto"
    );
}

/// Los de Media Foundation solo conservan el último: para seguir hace falta una clave, y enseguida.
#[test]
fn sin_nvenc_una_perdida_se_recupera_con_un_cuadro_clave() {
    for via in [Via::Vendor, Via::Windows] {
        let (stage, _) = Stage::started(via, moving());
        stage.packets(Duration::from_millis(200));
        let lost = stage.packet().frame_id;
        let request = VideoCommand::Invalidate { first: lost, last: lost };
        stage.pipeline.send(request);
        let (_, key) = stage.until_keyframe();
        let late = key.frame_id.wrapping_sub(lost);
        assert!(late <= 3 && !key.recovery, "{via:?}: tardó {late} cuadros");
        assert!(Decoder::new().decode(&key.data).is_some());

        // El aviso se repite mientras viaja la clave.
        for _ in 0..5 {
            stage.pipeline.send(request);
        }
        let packets = stage.packets(Duration::from_millis(300));
        assert!(packets.len() > 10 && packets.iter().all(|packet| !packet.keyframe && !packet.recovery));
    }
}

fn avisos_de_perdida_absurdos_no_hacen_dano(via: Via) {
    let (stage, first) = Stage::started(via, moving());
    let id = stage.packet().frame_id;
    for (from, to) in [
        (id.wrapping_add(1000), id.wrapping_add(2000)),
        (id, first.frame_id),
        (id.wrapping_add(i32::MAX as u32), 0),
        (id, id.wrapping_add(5000)),
    ] {
        stage.pipeline.send(VideoCommand::Invalidate { first: from, last: to });
    }
    // Más de lo que se espera a que llegue la respuesta anterior.
    let packets = stage.packets(Duration::from_millis(450));
    assert!(packets.len() >= 20 && consecutive(&packets));
    // Una pérdida muy vieja ya no tiene arreglo sin un cuadro clave.
    stage.pipeline.send(VideoCommand::Invalidate { first: id.wrapping_sub(500), last: u32::MAX });
    assert!(stage.packets(Duration::from_millis(300)).iter().any(|packet| packet.keyframe));
}

fn las_claves_pedidas_salen_al_instante_pero_con_limite(via: Via) {
    // Con la pantalla quieta no hay cambios que empujen el siguiente cuadro.
    let (stage, _) = Stage::started(via, Scene::default());
    let ask = || {
        // Pasado el límite de la anterior.
        std::thread::sleep(Duration::from_millis(1_200));
        stage.record(Duration::ZERO);
        let asked = Instant::now();
        stage.pipeline.send(VideoCommand::Keyframe);
        stage.find(|output| packet(output).filter(|packet| packet.keyframe));
        asked.elapsed()
    };
    // Con el equipo ocupado puede tardar una. Tres seguidas, no.
    let took: Vec<Duration> = (0..3).map(|_| ask()).collect();
    assert!(took.iter().any(|took| *took < Duration::from_millis(40)), "tardaron {took:?}");

    let mut keys = 0;
    for _ in 0..50 {
        stage.pipeline.send(VideoCommand::Keyframe);
        keys += stage.packets(Duration::from_millis(50)).iter().filter(|packet| packet.keyframe).count();
    }
    assert!((2..=4).contains(&keys), "{keys} claves en 2,5 segundos de pedir sin parar");
}

fn un_cambio_de_resolucion_se_recupera_solo(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    let before = stage.packets(Duration::from_millis(200)).pop().unwrap();
    stage.scene.lock().size = (1280, 1024);
    let changed = Instant::now();
    let (info, rect) = stage.info();
    assert_eq!((info.width, info.height), (1280, 1024));
    assert_eq!((rect.width, rect.height), (1280, 1024));
    let first = stage.packet();
    assert!(changed.elapsed() < Duration::from_millis(500), "tardó {:?}", changed.elapsed());
    assert!(first.keyframe, "el tamaño nuevo empieza con un cuadro clave");
    assert!(first.frame_id.wrapping_sub(before.frame_id) < 20, "la numeración continúa");
    let picture = Decoder::new().decode(&first.data).unwrap();
    assert_eq!((picture.width, picture.height), (1280, 1024));
}

fn un_escritorio_prohibido_avisa_y_vuelve_sin_empezar_de_nuevo(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    stage.packet();
    let secure = |wanted: bool| {
        stage.find(|output| match output {
            VideoOutput::Desktop(state) => (state.secure == wanted).then_some(()),
            _ => None,
        })
    };
    stage.scene.lock().denied = true;
    secure(true);
    stage.record(Duration::from_millis(300));

    // Quien se conecta en ese momento sabe qué está viendo y recibe lo último
    // que hubo en pantalla.
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    let (told, _) = stage.until_keyframe();
    assert!(told.iter().any(|output| matches!(output, VideoOutput::Info(info, _) if info.width == 1920)));
    assert!(told.iter().any(|output| matches!(output, VideoOutput::Desktop(state) if state.secure)));

    stage.scene.lock().denied = false;
    let back = Instant::now();
    secure(false);
    let packets = stage.packets(Duration::from_millis(300));
    assert!(back.elapsed() < Duration::from_millis(500));
    assert!(packets.len() >= 12 && packets.iter().all(|packet| !packet.keyframe));
}

/// Windows corta la captura en cada cambio de escritorio o de modo, y casi siempre vuelve al abrirla otra vez. Si no
/// vuelve y nadie lo cuenta, el servicio da al agente por mudo y culpa al codificador.
#[test]
fn lo_que_no_se_pasa_solo_se_cuenta() {
    for denied in [false, true] {
        let stage = Stage::new(Via::Nvenc, Scene { denied, ..moving() });
        stage.cut.store(!denied, Ordering::Relaxed);
        stage.pipeline.send(VideoCommand::Start(PARAMS));
        let asked = Instant::now();
        let why = stage.find(|output| match output {
            VideoOutput::NoPicture { why, .. } => Some(why),
            _ => None,
        });
        assert_eq!(why, NoPicture::Broken);
        let waited = asked.elapsed();
        assert!((1_500..3_500).contains(&waited.as_millis()), "lo contó a los {waited:?}");

        stage.scene.lock().denied = false;
        stage.cut.store(false, Ordering::Relaxed);
        assert!(stage.packet().keyframe);
        assert!(stage.packets(Duration::from_millis(300)).len() >= 12, "vuelve sola");
        // Un corte de un momento no es noticia.
        stage.cut.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(1000));
        stage.cut.store(false, Ordering::Relaxed);
        let told = stage.record(Duration::from_millis(500));
        assert!(!told.iter().any(|output| matches!(output, VideoOutput::NoPicture { .. })), "{told:?}");
    }
}

/// Dos veces por segundo sale lo último que se vio, para mantener viva la transmisión. Si ya no se está viendo nada,
/// eso haría creer al servicio y al celular que todo va bien.
#[test]
fn lo_ultimo_que_se_vio_no_se_repite_para_siempre() {
    let (stage, _) = Stage::started(Via::Nvenc, moving());
    let troubles: [fn(&Stage, bool); 2] =
        [|stage, on| stage.cut.store(on, Ordering::Relaxed), |stage, on| stage.scene.lock().unplugged = on];
    for trouble in troubles {
        trouble(&stage, true);
        stage.record(Duration::from_millis(2500));
        assert_eq!(stage.packets(Duration::from_millis(1200)), []);
        trouble(&stage, false);
        assert!(stage.packet().keyframe, "quien dejó de ver no conserva nada en lo que apoyarse");
        assert!(stage.packets(Duration::from_millis(300)).len() >= 12);
    }
}

fn sin_pantalla_avisa_y_sigue_intentando(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    stage.scene.lock().unplugged = true;
    stage.find(|output| matches!(output, VideoOutput::NoPicture { .. }).then_some(()));
    let failures = |outputs: &[VideoOutput]| {
        outputs.iter().filter(|output| matches!(output, VideoOutput::NoPicture { .. })).count()
    };
    assert_eq!(failures(&stage.record(Duration::from_secs(1))), 0, "el mismo aviso no se repite");
    // Quien llega ahora también tiene que saber por qué no ve nada nuevo.
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    assert_eq!(failures(&stage.record(Duration::from_millis(500))), 1);
    stage.scene.lock().unplugged = false;
    let fresh = stage.packets(Duration::from_millis(400));
    assert!(fresh.len() >= 10, "{} cuadros al volver la pantalla", fresh.len());
}

/// Los parámetros llegan del celular.
fn parametros_absurdos_dan_un_video_razonable(via: Via) {
    let stage = Stage::new(via, moving());
    for params in [
        EncodeParams { fps: 0, bitrate_bps: 0, max_width: 0, max_height: 0, monitor: 200, ..PARAMS },
        EncodeParams { fps: 255, bitrate_bps: u32::MAX, max_width: 65535, max_height: 65535, ..PARAMS },
    ] {
        stage.pipeline.send(VideoCommand::Start(params));
        let (info, _) = stage.info();
        assert!((160..=1920).contains(&info.width) && (10..=240).contains(&info.fps), "{info:?}");
        let packets = stage.packets(Duration::from_millis(600));
        assert!(packets.len() >= 6, "{} cuadros con {params:?}", packets.len());
        assert!(packets[0].keyframe && consecutive(&packets));
    }
}

fn una_averia_se_cuenta_y_se_supera_empezando_de_nuevo(via: Via) {
    let (stage, first) = Stage::started(via, moving());
    stage.scene.lock().broken = true;
    let text = stage.find(|output| match output {
        VideoOutput::NoPicture { text, .. } => Some(text),
        _ => None,
    });
    assert!(text.to_string().contains("avería de prueba"), "{text}");
    assert!(stage.record(Duration::from_millis(500)).is_empty(), "mientras dura no hay nada que enviar");

    stage.scene.lock().broken = false;
    let (told, key) = stage.until_keyframe();
    assert!(told.iter().any(|output| matches!(output, VideoOutput::Info(..))));
    assert!(key.frame_id.wrapping_sub(first.frame_id) < 100);
    assert!(stage.packets(Duration::from_millis(300)).len() >= 12);
}

fn quieta_se_afina_y_despues_casi_no_gasta(via: Via) {
    let (stage, first) = Stage::started(via, Scene::default());
    let packets = stage.packets(Duration::from_millis(3500));
    let size = |packets: &[VideoPacket]| packets.iter().map(|packet| packet.data.len()).sum::<usize>();
    let (sharpening, idle): (Vec<_>, Vec<_>) =
        packets.into_iter().partition(|packet| packet.encoded_us - first.encoded_us < 2_000_000);
    assert!((8..80).contains(&sharpening.len()), "{} cuadros para afinar", sharpening.len());
    assert!((2..=4).contains(&idle.len()), "{} latidos en segundo y medio", idle.len());
    assert!(size(&idle) / idle.len() < 1_000, "cada latido ocupa {}", size(&idle) / idle.len());
    // La hora es la del momento: si no, el receptor creería que hay retraso.
    assert!(idle.iter().all(|packet| packet.encoded_us - packet.capture_us < 100_000));
}

fn la_tasa_cambia_en_marcha_y_quien_llega_despues_recibe_todo(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    stage.pipeline.send(VideoCommand::Bitrate(2_000_000));
    let packets = stage.packets(Duration::from_secs(1));
    assert!(consecutive(&packets) && packets.iter().all(|packet| !packet.keyframe));

    // Otro espectador con los mismos parámetros: no se reinicia nada.
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    let (seen, key) = stage.until_keyframe();
    // Entre medias cabe algún cuadro normal, según cuándo se atienda la orden.
    let gap = key.frame_id.wrapping_sub(packets.last().unwrap().frame_id);
    assert!((1..=3).contains(&gap), "la clave llegó {gap} cuadros después");
    for expected in ["Shape", "Info", "Monitors", "Desktop"] {
        assert!(seen.iter().any(|output| format!("{output:?}").starts_with(expected)), "falta {expected}");
    }
    let cursor = stage.record(Duration::from_millis(50));
    let cursor = seen.iter().chain(&cursor).any(|output| matches!(output, VideoOutput::Cursor { .. }));
    assert!(cursor, "la posición del cursor también se repite");
}

fn el_cursor_avisa_aunque_la_pantalla_este_quieta(via: Via) {
    let (stage, _) = Stage::started(via, Scene::default());
    stage.record(Duration::from_millis(1500));
    stage.scene.lock().pointer = Pointer { x: 1919, y: 0, visible: true };
    let moved = Instant::now();
    let pos = stage.find(|output| match output {
        VideoOutput::Cursor { pos, .. } => Some(pos),
        _ => None,
    });
    assert_eq!(pos, Point { x: 65535, y: 0 });
    assert!(moved.elapsed() < Duration::from_millis(40), "tardó {:?}", moved.elapsed());
}

fn parado_no_emite_nada(via: Via) {
    let (stage, first) = Stage::started(via, moving());
    stage.pipeline.send(VideoCommand::Stop);
    stage.record(Duration::from_millis(200));
    assert!(stage.record(Duration::from_millis(500)).is_empty());
    for command in [
        VideoCommand::Keyframe,
        VideoCommand::Bitrate(5_000_000),
        VideoCommand::Invalidate { first: first.frame_id, last: first.frame_id },
        VideoCommand::Stop,
    ] {
        stage.pipeline.send(command);
    }
    assert!(stage.record(Duration::from_millis(300)).is_empty());

    let restarted = Instant::now();
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    let again = stage.packet();
    assert!(again.keyframe && again.frame_id.wrapping_sub(first.frame_id) < 1000);
    assert!(restarted.elapsed() < Duration::from_millis(400), "tardó {:?}", restarted.elapsed());
}

/// El hilo tiene la prioridad más alta: si girara sin pausa dejaría sin
/// procesador a los demás.
fn el_bucle_nunca_gira_en_vacio(via: Via) {
    let stage = Stage::new(via, Scene { asleep: true, ..moving() });
    let laps_per_second = |name: &str| {
        std::thread::sleep(Duration::from_millis(300));
        stage.laps.store(0, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(500));
        let laps = stage.laps.load(Ordering::Relaxed) * 2;
        assert!(laps <= 700, "{laps} vueltas por segundo {name}");
    };
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    laps_per_second("sin ninguna imagen todavía");
    stage.scene.lock().asleep = false;
    laps_per_second("con movimiento");
    for _ in 0..10 {
        stage.pipeline.send(VideoCommand::Keyframe);
        std::thread::sleep(Duration::from_millis(20));
    }
    laps_per_second("con claves pendientes");
    stage.scene.lock().scroll = 0;
    laps_per_second("con la pantalla quieta");
    stage.scene.lock().denied = true;
    laps_per_second("con un escritorio prohibido");
    stage.pipeline.send(VideoCommand::Keyframe);
    laps_per_second("con un escritorio prohibido y una clave pendiente");
    stage.scene.lock().unplugged = true;
    laps_per_second("sin pantalla");
    stage.pipeline.send(VideoCommand::Stop);
    std::thread::sleep(Duration::from_millis(100));
    stage.laps.store(0, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(stage.laps.load(Ordering::Relaxed), 0, "parado no debe mirar nada");
}

/// Contar vueltas no basta: con todo fallando, el hilo podría girar sin llegar a
/// mirar la pantalla. Aquí se mide el procesador que gasta el proceso.
fn sin_nada_que_capturar_el_hilo_descansa(via: Via) {
    let rests = |name: &str| {
        // Que venza el plazo de repetir la última imagen que hubo.
        std::thread::sleep(Duration::from_millis(700));
        let before = cpu_time();
        std::thread::sleep(Duration::from_millis(500));
        let used = cpu_time() - before;
        assert!(used < Duration::from_millis(100), "{used:?} de procesador en medio segundo {name}");
    };
    let (stage, _) = Stage::started(via, moving());
    stage.packet();
    stage.scene.lock().broken = true;
    rests("con una avería");

    stage.pipeline.send(VideoCommand::Stop);
    *stage.scene.lock() = Scene { unplugged: true, ..moving() };
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    rests("al volver a conectar con el monitor apagado");

    *stage.scene.lock() = Scene { denied: true, ..moving() };
    stage.pipeline.send(VideoCommand::Start(EncodeParams { max_width: 1280, ..PARAMS }));
    rests("al cambiar de tamaño con un escritorio prohibido");
}

/// Cada cambio de tamaño empieza con una clave que nadie pidió. Si gastaran sin
/// tope el presupuesto de las pedidas, un decodificador que se queda sin nada tras
/// varios cambios seguidos esperaría muchos segundos con la imagen congelada.
fn varios_cambios_seguidos_no_dejan_sin_claves_a_quien_las_pide(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    for round in 0..8u16 {
        stage.pipeline.send(VideoCommand::Start(EncodeParams { max_width: 1280 + round * 64, ..PARAMS }));
        stage.until_keyframe();
    }
    stage.record(Duration::from_millis(100));
    let asked = Instant::now();
    stage.pipeline.send(VideoCommand::Keyframe);
    stage.until_keyframe();
    assert!(asked.elapsed() < Duration::from_millis(1200), "tardó {:?}", asked.elapsed());
}

/// Sin ninguna referencia que el receptor tenga, nada de lo que se envíe le sirve
/// hasta la próxima clave: hacerla esperar congela la imagen y gasta la red en
/// cuadros que se van a descartar.
fn una_perdida_sin_arreglo_no_espera_su_clave(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    for _ in 0..4 {
        // Agota el margen de claves pedidas.
        stage.pipeline.send(VideoCommand::Keyframe);
        stage.packets(Duration::from_millis(50));
    }
    let lost = stage.packet().frame_id;
    // El aviso tarda más de lo que viven las 16 referencias: un corte de casi medio segundo.
    stage.packets(Duration::from_millis(400));
    let asked = Instant::now();
    stage.pipeline.send(VideoCommand::Invalidate { first: lost, last: lost });
    let (_, key) = stage.until_keyframe();
    assert!(asked.elapsed() < Duration::from_millis(200), "tardó {:?}", asked.elapsed());

    // Los avisos repetidos de lo mismo no provocan más claves.
    for _ in 0..5 {
        stage.pipeline.send(VideoCommand::Invalidate { first: lost, last: key.frame_id.wrapping_sub(1) });
    }
    assert!(stage.packets(Duration::from_millis(200)).iter().all(|packet| !packet.keyframe));
}

/// La pantalla pedida puede ser la que acaban de conectar, y Windows no interrumpe
/// la captura para decirlo.
fn al_conectar_otra_pantalla_mira_de_nuevo_cuales_hay(via: Via) {
    // Despacio: si la página salta mucho mientras se mira, el control de tasa cambia ese cuadro por una clave.
    let (stage, _) = Stage::started(via, Scene { scroll: 1, ..Scene::default() });
    stage.packet();
    let opens = stage.opens.load(Ordering::Relaxed);
    stage.replugged.store(true, Ordering::Relaxed);
    let packets = stage.packets(Duration::from_millis(1500));
    assert_eq!(stage.opens.load(Ordering::Relaxed), opens + 1);
    assert!(packets.len() > 60 && packets.iter().all(|packet| !packet.keyframe), "sin interrumpir el video");
}

/// Reconectar en una red mala llega justo cuando ya se pidieron muchas claves.
fn quien_llega_no_espera_su_primera_imagen(via: Via) {
    let (stage, _) = Stage::started(via, moving());
    for _ in 0..4 {
        stage.pipeline.send(VideoCommand::Keyframe);
        stage.packets(Duration::from_millis(50));
    }
    let arrived = Instant::now();
    stage.pipeline.send(VideoCommand::Start(PARAMS));
    stage.until_keyframe();
    assert!(arrived.elapsed() < Duration::from_millis(200), "tardó {:?}", arrived.elapsed());
}

/// Todo lo que se vea después tiene que esperar a que acabe de llegar ese cuadro: a 20 Mbps, 150 KB son 60 ms.
fn un_cambio_de_ventana_no_hace_cola_en_la_red(via: Via) {
    let (stage, _) = Stage::started(via, Scene::default());
    let mut largest = 0;
    for window in 1..=3 {
        // Que se afine del todo y deje de gastar.
        stage.packets(Duration::from_millis(1200));
        stage.scene.lock().window = window;
        let sizes: Vec<usize> =
            stage.packets(Duration::from_millis(600)).iter().map(|packet| packet.data.len()).collect();
        assert!(sizes.len() > 5, "{via:?}: {} cuadros tras el cambio", sizes.len());
        largest = largest.max(*sizes.iter().max().unwrap());
    }
    println!("{via:?}: el mayor, de {} KB", largest / 1024);
    assert!(largest <= 150 * 1024, "{via:?}: {} KB en un cuadro", largest / 1024);
}
