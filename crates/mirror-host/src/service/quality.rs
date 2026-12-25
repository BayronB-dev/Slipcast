//! Qué video pedir al agente según quien mira, lo que puede este PC, su red y la tasa disponible.
//!
//! La tasa se puede cambiar en cada momento sin que se note. Cambiar los cuadros por
//! segundo o el tamaño obliga a empezar el video de nuevo, así que se hace por
//! escalones y con calma: enseguida si la red se hunde, despacio para volver a subir.

use crate::agent::video::convert::fit;
use mirror_proto::ipc::{EncodeParams, PathKind, Settings, VideoAbility};
use mirror_proto::session::{Codec, Quality, ViewRequest};
use std::time::{Duration, Instant};

const MIN_FPS: u32 = 10;
const MAX_FPS: u32 = 240;
/// Con datos móviles, más cuadros solo significan menos bits para cada uno.
const AWAY_FPS: u32 = 60;
const MAX_BPS: u32 = 60_000_000;
const AWAY_MAX_BPS: u32 = 20_000_000;
const MIN_BPS: u32 = 400_000;

/// Al conectar, la red tarda en medirse: hasta entonces solo cambia la tasa.
const SETTLING: Duration = Duration::from_millis(1500);
/// Cuánto debe durar la escasez para bajar un escalón, y cuánto si es grave.
const POOR_PATIENCE: Duration = Duration::from_millis(1500);
const STARVED_PATIENCE: Duration = Duration::from_millis(300);
/// Cuánto debe durar la abundancia para subir. Se dobla cada vez que subir sale mal.
const CLIMB_PATIENCE: Duration = Duration::from_secs(5);
const MAX_CLIMB_PATIENCE: Duration = Duration::from_secs(80);
/// Si un escalón más alto aguanta esto, subir fue buena idea.
const PROVEN: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// No interrumpe el video.
    Bitrate(u32),
    /// Empieza de nuevo con otro tamaño, otros cuadros por segundo u otro códec.
    Restart(EncodeParams),
}

/// Lo que puede cualquier PC: con eso se empieza si el agente todavía no dijo lo que puede este.
pub fn anyone() -> VideoAbility {
    VideoAbility {
        codecs: vec![Codec::H264],
        max_fps: 60,
        max_side: 1920,
        gpu: String::new(),
        driver: String::new(),
        using: None,
    }
}

/// Un escalón: qué parte del tamaño original, en doceavos, y cuadros por segundo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Step {
    scale: u32,
    fps: u32,
}

const FULL: u32 = 12;

#[derive(Debug)]
pub struct Director {
    view: ViewRequest,
    ability: VideoAbility,
    max_fps: u8,
    share_audio: bool,
    path: PathKind,
    /// Tamaño del monitor que se transmite.
    source: (u32, u32),
    target_bps: u32,

    /// Del mejor al más modesto.
    steps: Vec<Step>,
    step: usize,
    settled_at: Instant,
    poor_since: Option<Instant>,
    rich_since: Option<Instant>,
    climbed_at: Option<Instant>,
    climb_patience: Duration,
    current: EncodeParams,
}

impl Director {
    /// `known_bps` es la tasa que dio esta misma vía la última vez: decide el tamaño. La
    /// tasa empieza prudente igualmente, como la conexión.
    pub fn new(
        view: ViewRequest,
        settings: &Settings,
        ability: &VideoAbility,
        path: PathKind,
        source: (u32, u32),
        known_bps: Option<u32>,
        now: Instant,
    ) -> Self {
        let guess = match path {
            PathKind::Local => 20_000_000,
            PathKind::Direct => 5_000_000,
            PathKind::Relay => 3_000_000,
        };
        let mut director = Self {
            ability: ability.clone(),
            max_fps: settings.max_fps,
            share_audio: settings.share_audio,
            path,
            source,
            target_bps: guess,
            steps: Vec::new(),
            step: 0,
            settled_at: now + SETTLING,
            poor_since: None,
            rich_since: None,
            climbed_at: None,
            climb_patience: CLIMB_PATIENCE,
            current: EncodeParams {
                codec: Codec::H264,
                max_width: 0,
                max_height: 0,
                fps: 0,
                bitrate_bps: 0,
                monitor: view.monitor,
                audio: false,
                quality: view.quality,
            },
            view,
        };
        director.rebuild_steps();
        if let Some(known) = known_bps {
            director.target_bps = known;
            director.step = director.best_step(9, 10);
            director.target_bps = known.min(guess);
        }
        director.current = director.params();
        director
    }

    /// Lo que se está pidiendo ahora.
    pub fn current(&self) -> EncodeParams {
        self.current
    }

    /// Tasa mínima y máxima entre las que tiene sentido moverse.
    pub fn limits(&self) -> (u32, u32) {
        (MIN_BPS, self.ceiling(self.steps[0]))
    }

    /// Tasa a la que conviene codificar, medida por el núcleo.
    pub fn set_target(&mut self, bps: u32, now: Instant) -> Option<Change> {
        self.target_bps = bps;
        self.review(now)
    }

    pub fn set_path(&mut self, path: PathKind, now: Instant) -> Option<Change> {
        if path != self.path {
            self.path = path;
            self.settled_at = now + SETTLING;
            self.climb_patience = CLIMB_PATIENCE;
            self.rebuild_steps();
        }
        self.review(now)
    }

    pub fn set_source(&mut self, size: (u32, u32), now: Instant) -> Option<Change> {
        self.source = size;
        self.review(now)
    }

    pub fn set_settings(&mut self, settings: &Settings, now: Instant) -> Option<Change> {
        self.max_fps = settings.max_fps;
        self.share_audio = settings.share_audio;
        self.rebuild_steps();
        self.review(now)
    }

    /// El agente sabe ya lo que puede este PC, o tuvo que seguir por otro codificador.
    pub fn set_ability(&mut self, ability: &VideoAbility, now: Instant) -> Option<Change> {
        let at_top = self.step == 0;
        self.ability.clone_from(ability);
        self.rebuild_steps();
        if at_top {
            // Lo que lo frenaba no era la red: no hay que ir subiendo con calma.
            self.step = 0;
        }
        self.review(now)
    }

    pub fn set_audio(&mut self, enabled: bool) {
        self.view.audio = enabled;
        self.current.audio = enabled && self.share_audio;
    }

    /// Cuándo volver a llamar a [`Self::review`] aunque no pase nada.
    pub fn deadline(&self) -> Option<Instant> {
        let poor = self.poor_since.map(|since| (since + self.poor_patience()).max(self.settled_at));
        let rich = self.rich_since.map(|since| since + self.climb_patience);
        poor.into_iter().chain(rich).min()
    }

    /// Sube o baja de escalón si toca, y dice qué cambió.
    pub fn review(&mut self, now: Instant) -> Option<Change> {
        self.choose_step(now);
        let (before, params) = (self.current, self.params());
        self.current = params;
        if params == before {
            None
        } else if (EncodeParams { bitrate_bps: params.bitrate_bps, ..before }) == params {
            Some(Change::Bitrate(params.bitrate_bps))
        } else {
            Some(Change::Restart(params))
        }
    }

    fn choose_step(&mut self, now: Instant) {
        let affordable = self.best_step(9, 10);
        if affordable > self.step {
            self.rich_since = None;
            let since = *self.poor_since.get_or_insert(now);
            if now >= self.settled_at && now >= since + self.poor_patience() {
                if self.climbed_at.take().is_some_and(|at| now < at + PROVEN) {
                    self.climb_patience = (self.climb_patience * 2).min(MAX_CLIMB_PATIENCE);
                }
                self.move_to(affordable);
            }
            return;
        }
        self.poor_since = None;
        if self.climbed_at.is_some_and(|at| now >= at + PROVEN) {
            self.climbed_at = None;
            self.climb_patience = CLIMB_PATIENCE;
        }

        // Para subir hace falta margen: si no, la primera variación haría bajar otra vez. La
        // tasa ya viene con un 15 % descontado, así que no hace falta mucho más.
        let comfortable = self.best_step(23, 20);
        if comfortable >= self.step {
            self.rich_since = None;
            return;
        }
        let since = *self.rich_since.get_or_insert(now);
        if now >= since + self.climb_patience {
            self.move_to(comfortable);
            self.climbed_at = Some(now);
        }
    }

    fn move_to(&mut self, step: usize) {
        self.step = step;
        self.poor_since = None;
        self.rich_since = None;
    }

    fn poor_patience(&self) -> Duration {
        let starved = self.target_bps < self.need(self.steps[self.step]) / 2;
        if starved {
            STARVED_PATIENCE
        } else {
            POOR_PATIENCE
        }
    }

    /// El mejor escalón cuya necesidad, por `times / over`, cabe en la tasa.
    fn best_step(&self, times: u64, over: u64) -> usize {
        let fits = |step: &Step| self.need(*step) as u64 * times / over <= self.target_bps as u64;
        self.steps.iter().position(fits).unwrap_or(self.steps.len() - 1)
    }

    fn rebuild_steps(&mut self) {
        let current = self.steps.get(self.step).copied();
        self.steps = steps(self.view.quality, self.top_fps());
        // El más parecido al que había; si no hay ninguno, desde arriba.
        self.step = current.map_or(0, |current| {
            let same_or_less = |step: &Step| step.scale <= current.scale && step.fps <= current.fps;
            self.steps.iter().position(same_or_less).unwrap_or(self.steps.len() - 1)
        });
    }

    fn top_fps(&self) -> u32 {
        let wanted = self.view.max_fps.min(self.max_fps).min(self.ability.max_fps) as u32;
        let limit = if self.path == PathKind::Local { MAX_FPS } else { AWAY_FPS };
        wanted.min(limit).max(MIN_FPS)
    }

    fn codec(&self) -> Codec {
        if [&self.view.codecs, &self.ability.codecs].iter().all(|codecs| codecs.contains(&Codec::Hevc)) {
            Codec::Hevc
        } else {
            Codec::H264
        }
    }

    /// Lo más grande que admiten quien mira y este PC.
    fn limit(&self) -> (u16, u16) {
        let side = self.ability.max_side;
        (self.view.max_width.min(side), self.view.max_height.min(side))
    }

    fn params(&self) -> EncodeParams {
        let step = self.steps[self.step];
        // A tamaño completo se pide el límite, sin calcular nada: así un cambio de resolución
        // del monitor no obliga a empezar dos veces.
        let (max_width, max_height) = if step.scale == FULL {
            self.limit()
        } else {
            let (width, height) = self.size(step);
            (width as u16, height as u16)
        };
        EncodeParams {
            codec: self.codec(),
            max_width,
            max_height,
            fps: step.fps as u8,
            bitrate_bps: self.target_bps.clamp(MIN_BPS, self.ceiling(step)),
            monitor: self.view.monitor,
            audio: self.view.audio && self.share_audio,
            quality: self.view.quality,
        }
    }

    fn size(&self, step: Step) -> (u32, u32) {
        let (max_width, max_height) = self.limit();
        let (width, height) = fit(self.source, (max_width.into(), max_height.into()));
        let scaled = |side: u32| (side * step.scale / FULL).max(2) & !1;
        (scaled(width), scaled(height))
    }

    /// Bits por segundo con los que un escalón se ve bien al desplazar texto.
    fn need(&self, step: Step) -> u32 {
        let (width, height) = self.size(step);
        let per_million = match (self.codec(), self.view.quality) {
            (_, Quality::Speed) => 50_000,
            (_, Quality::Auto) => 70_000,
            (_, Quality::Sharp) => 100_000,
        };
        let per_million: u64 = if self.codec() == Codec::Hevc { per_million * 7 / 10 } else { per_million };
        // El doble de cuadros no pide el doble de bits: se parecen más entre sí.
        let frames = (step.fps as u64 + 60) / 2;
        (width as u64 * height as u64 * frames * per_million / 1_000_000).min(u32::MAX as u64) as u32
    }

    /// Más de esto no se nota, y cada cuadro tardaría más en viajar.
    fn ceiling(&self, step: Step) -> u32 {
        let limit = if self.path == PathKind::Local { MAX_BPS } else { AWAY_MAX_BPS };
        self.need(step).saturating_mul(4).clamp(MIN_BPS * 2, limit)
    }
}

/// Los escalones de cada preferencia, a partir de los cuadros por segundo que se
/// pueden enviar.
fn steps(quality: Quality, top_fps: u32) -> Vec<Step> {
    let slower = |floor: u32| {
        [120, 90, 60, 45, 30, 20, 15].into_iter().filter(move |fps| (floor..top_fps).contains(fps))
    };
    let at = |scale: u32| move |fps: u32| Step { scale, fps };
    match quality {
        // Primero menos cuadros y después menos tamaño.
        Quality::Auto => {
            let slowest = top_fps.min(30);
            // Sin saltos grandes: quien no llega a uno por poco no debe caer muy abajo.
            let smaller = [10, 9, 8, 6].map(|scale| at(scale)(slowest));
            [top_fps].into_iter().chain(slower(30)).map(at(FULL)).chain(smaller).collect()
        }
        // Todos los cuadros posibles, aunque la imagen sea pequeña.
        Quality::Speed => {
            let half = [top_fps].into_iter().chain(slower(30)).map(at(6));
            [at(8)(top_fps)].into_iter().chain(half).chain([at(4)(top_fps.min(30))]).collect()
        }
        // El tamaño no se toca: el texto pequeño dejaría de leerse.
        Quality::Sharp => {
            let top = top_fps.min(60);
            [top].into_iter().chain(slower(15).filter(move |fps| *fps < top)).map(at(FULL)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::StreamKind;

    const SCREEN: (u32, u32) = (1920, 1080);

    /// Una NVIDIA: aquí nunca es ella la que pone el límite.
    fn nvidia() -> VideoAbility {
        VideoAbility { codecs: vec![Codec::Hevc, Codec::H264], max_fps: 240, max_side: 8192, ..anyone() }
    }

    fn view(quality: Quality) -> ViewRequest {
        ViewRequest {
            codecs: vec![Codec::H264, Codec::Hevc],
            max_width: 2460,
            max_height: 1080,
            max_fps: 120,
            quality,
            ..ViewRequest::new(StreamKind::PcScreen)
        }
    }

    /// Un espectador y el tiempo, que avanza a mano.
    struct Bench {
        director: Director,
        now: Instant,
        restarts: Vec<EncodeParams>,
        rates: usize,
    }

    impl Bench {
        fn new(view: ViewRequest, path: PathKind) -> Self {
            let now = Instant::now();
            let director = Director::new(view, &Settings::default(), &nvidia(), path, SCREEN, None, now);
            Self { director, now, restarts: Vec::new(), rates: 0 }
        }

        fn note(&mut self, change: Option<Change>) {
            match change {
                Some(Change::Bitrate(_)) => self.rates += 1,
                Some(Change::Restart(params)) => self.restarts.push(params),
                None => {}
            }
        }

        /// La red da esta tasa durante un rato, contada como lo hace el núcleo: solo
        /// cuando cambia. Lo demás depende de los plazos.
        fn hold(&mut self, bps: u32, seconds: f64) {
            let change = self.director.set_target(bps, self.now);
            self.note(change);
            let end = self.now + Duration::from_secs_f64(seconds);
            while let Some(due) = self.director.deadline().filter(|due| *due <= end) {
                assert!(due >= self.now, "un plazo vencido haría girar el bucle sin pausa");
                self.now = due;
                let change = self.director.review(self.now);
                self.note(change);
                assert_ne!(self.director.deadline(), Some(due), "el plazo no se atendió");
            }
            self.now = end;
        }

        fn size(&self) -> (u16, u16) {
            let params = self.director.current();
            let size = fit(SCREEN, (params.max_width as u32, params.max_height as u32));
            (size.0 as u16, size.1 as u16)
        }

        fn fps(&self) -> u8 {
            self.director.current().fps
        }
    }

    #[test]
    fn prefiere_hevc_si_el_celular_lo_admite() {
        let codec = |codecs: Vec<Codec>| {
            Bench::new(ViewRequest { codecs, ..view(Quality::Auto) }, PathKind::Local)
                .director
                .current()
                .codec
        };
        assert_eq!(codec(vec![Codec::H264, Codec::Hevc]), Codec::Hevc);
        assert_eq!(codec(vec![Codec::H264]), Codec::H264);
        assert_eq!(codec(vec![]), Codec::H264, "es lo que entiende cualquiera");
    }

    #[test]
    fn en_casa_los_cuadros_que_pida_el_celular_y_fuera_hasta_60() {
        let fps = |max_fps, path| Bench::new(ViewRequest { max_fps, ..view(Quality::Auto) }, path).fps();
        assert_eq!(fps(120, PathKind::Local), 120);
        assert_eq!(fps(90, PathKind::Local), 90);
        assert_eq!(fps(120, PathKind::Direct), 60);
        assert_eq!(fps(120, PathKind::Relay), 60);
        assert_eq!(fps(30, PathKind::Direct), 30);
        assert_eq!(fps(0, PathKind::Local), MIN_FPS as u8);

        let settings = Settings { max_fps: 60, ..Settings::default() };
        let (view, now) = (view(Quality::Auto), Instant::now());
        let director = Director::new(view, &settings, &nvidia(), PathKind::Local, SCREEN, None, now);
        assert_eq!(director.current().fps, 60, "el PC también pone su límite");
    }

    #[test]
    fn cambiar_solo_la_tasa_no_empieza_de_nuevo() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        for mbps in [30, 25, 22, 28, 35] {
            bench.hold(mbps * 1_000_000, 1.0);
        }
        assert_eq!((bench.restarts.len(), bench.rates), (0, 5));
        assert_eq!(bench.director.current().bitrate_bps, 35_000_000);
        bench.hold(200_000_000, 10.0);
        assert!(bench.director.current().bitrate_bps <= MAX_BPS, "más no se nota");
        assert_eq!(bench.director.current().bitrate_bps, bench.director.limits().1);
    }

    #[test]
    fn auto_baja_primero_los_cuadros_y_luego_el_tamano() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        let mut seen = vec![(bench.fps(), bench.size())];
        for kbps in (1..=100).rev().map(|n| n * 150) {
            bench.hold(kbps * 1000, 3.0);
            seen.push((bench.fps(), bench.size()));
        }
        seen.dedup();
        let expected = [
            (120, (1920, 1080)),
            (90, (1920, 1080)),
            (60, (1920, 1080)),
            (45, (1920, 1080)),
            (30, (1920, 1080)),
            (30, (1600, 900)),
            (30, (1440, 810)),
            (30, (1280, 720)),
            (30, (960, 540)),
        ];
        assert_eq!(seen, expected);
    }

    #[test]
    fn nitida_nunca_baja_el_tamano() {
        let mut bench = Bench::new(view(Quality::Sharp), PathKind::Local);
        assert_eq!(bench.fps(), 60, "más bits para cada cuadro");
        bench.hold(500_000, 10.0);
        assert_eq!((bench.size(), bench.fps()), ((1920, 1080), 15));
        assert_eq!(bench.director.current().quality, Quality::Sharp);
    }

    #[test]
    fn rapida_baja_el_tamano_y_conserva_los_cuadros() {
        let mut bench = Bench::new(view(Quality::Speed), PathKind::Local);
        assert_eq!((bench.size(), bench.fps()), ((1280, 720), 120));
        bench.hold(2_000_000, 10.0);
        assert_eq!((bench.size(), bench.fps()), ((960, 540), 120), "Auto ya habría bajado a 30");
    }

    /// Con datos móviles la tasa no para quieta. Cada cambio de tamaño es un tirón.
    #[test]
    fn una_tasa_que_oscila_no_cambia_el_tamano_a_cada_rato() {
        for center in (1_000..12_000).step_by(500) {
            let mut bench = Bench::new(view(Quality::Auto), PathKind::Direct);
            bench.hold(center * 1000, 10.0);
            bench.restarts.clear();
            let mut state = center;
            for _ in 0..600 {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let percent = 85 + (state >> 16) % 31;
                bench.hold(center * 10 * percent, 0.2);
            }
            // Dos minutos variando un 15 % arriba y abajo.
            assert!(bench.restarts.len() <= 2, "{center} kbps: {} cambios", bench.restarts.len());
        }
    }

    /// Cambia despacio y llega justo a lo que pide el escalón de arriba.
    #[test]
    fn sin_margen_no_se_sube() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Direct);
        let need = bench.director.need(bench.director.steps[0]);
        for _ in 0..10 {
            bench.hold(need / 100 * 80, 10.0);
            bench.hold(need / 100 * 110, 10.0);
        }
        assert_eq!(bench.restarts.len(), 1, "baja una vez y ahí se queda");
        bench.hold(need / 100 * 130, 10.0);
        assert_eq!(bench.restarts.len(), 2);
    }

    #[test]
    fn insistir_en_un_escalon_que_no_aguanta_cada_vez_cuesta_mas() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Direct);
        // Parece que hay sitio, pero al usarlo la red se hunde.
        for _ in 0..60 {
            let full = bench.fps() == 60;
            bench.hold(if full { 3_000_000 } else { 9_000_000 }, 5.0);
        }
        assert!(bench.restarts.len() <= 14, "{} cambios en 5 minutos", bench.restarts.len());
    }

    #[test]
    fn una_caida_fuerte_se_atiende_enseguida_y_la_vuelta_con_calma() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Direct);
        bench.hold(12_000_000, 5.0);
        assert_eq!((bench.fps(), bench.size()), (60, (1920, 1080)));
        bench.hold(1_500_000, 0.4);
        assert_eq!((bench.fps(), bench.size()), (30, (960, 540)), "de una vez, no escalón a escalón");
        bench.hold(12_000_000, 4.0);
        assert_eq!(bench.size(), (960, 540), "puede ser un respiro pasajero");
        bench.hold(12_000_000, 2.0);
        assert_eq!((bench.fps(), bench.size()), (60, (1920, 1080)));
        assert_eq!(bench.restarts.len(), 2);
    }

    /// Medido a través de una red de 6 Mbps con un 2 % de pérdida: al empezar se atasca y
    /// después el núcleo ofrece 4,4 sin moverse. Se quedaba en 960x540 para siempre.
    #[test]
    fn tras_un_mal_comienzo_aprovecha_lo_que_da_la_red() {
        let h264 = ViewRequest { codecs: vec![Codec::H264], max_fps: 60, ..view(Quality::Auto) };
        let mut bench = Bench::new(h264, PathKind::Local);
        bench.hold(3_400_000, 1.2);
        bench.hold(1_900_000, 1.0);
        assert_eq!((bench.fps(), bench.size()), (30, (960, 540)));
        bench.hold(4_400_000, 6.0);
        assert_eq!((bench.fps(), bench.size()), (30, (1440, 810)));
        assert_eq!(bench.restarts.len(), 2);
    }

    #[test]
    fn recien_conectado_espera_a_que_la_red_se_mida() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Direct);
        for kbps in 600..610 {
            bench.hold(kbps * 1000, 0.1);
        }
        assert_eq!((bench.restarts.len(), bench.fps()), (0, 60), "la primera medida siempre es baja");
        bench.hold(8_000_000, 5.0);
        assert_eq!(bench.restarts.len(), 0);

        // Si la última vez ya no dio para más, no hace falta comprobarlo de nuevo.
        let known = Some(1_500_000);
        let now = Instant::now();
        let settings = Settings::default();
        let away = |known| {
            let view = view(Quality::Auto);
            Director::new(view, &settings, &nvidia(), PathKind::Direct, SCREEN, known, now)
        };
        let director = away(known);
        assert_eq!((director.current().fps, director.current().max_width), (30, 960));
        assert_eq!(director.current().bitrate_bps, 1_500_000);
        let director = away(Some(18_000_000));
        assert_eq!((director.current().fps, director.current().bitrate_bps), (60, 5_000_000));
    }

    #[test]
    fn al_salir_de_casa_baja_a_60_y_al_volver_sube() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        bench.hold(40_000_000, 5.0);
        let change = bench.director.set_path(PathKind::Direct, bench.now);
        assert!(matches!(change, Some(Change::Restart(params)) if params.fps == 60));
        assert!(bench.director.current().bitrate_bps <= AWAY_MAX_BPS);
        assert_eq!(bench.director.set_path(PathKind::Direct, bench.now), None);
        let change = bench.director.set_path(PathKind::Local, bench.now);
        bench.note(change);
        bench.hold(40_000_000, 6.0);
        assert_eq!(bench.fps(), 120);
    }

    #[test]
    fn otra_resolucion_solo_importa_si_el_tamano_esta_reducido() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        bench.hold(50_000_000, 5.0);
        let change = bench.director.set_source((2560, 1440), bench.now);
        assert!(!matches!(change, Some(Change::Restart(_))), "el agente ya se adapta solo");
        bench.director.set_source(SCREEN, bench.now);
        bench.hold(1_000_000, 5.0);
        let change = bench.director.set_source((1280, 1024), bench.now);
        let Some(Change::Restart(params)) = change else { panic!("{change:?}") };
        assert_eq!((params.max_width, params.max_height), (640, 512));
    }

    /// Con el codificador de Windows no se puede pedir lo mismo que a una NVIDIA.
    #[test]
    fn no_se_pide_lo_que_este_pc_no_puede() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        bench.hold(60_000_000, 5.0);
        let before = bench.director.current();
        assert_eq!((before.codec, before.fps, before.max_width), (Codec::Hevc, 120, 2460));
        let same = VideoAbility { gpu: "otra".into(), ..nvidia() };
        assert_eq!(bench.director.set_ability(&same, bench.now), None, "no cambia nada de lo que se pide");

        let Some(Change::Restart(params)) = bench.director.set_ability(&anyone(), bench.now) else {
            panic!()
        };
        assert_eq!((params.codec, params.fps), (Codec::H264, 60));
        assert_eq!((params.max_width, params.max_height), (1920, 1080), "el lado más largo, hasta 1920");
        // Quien conecta mientras el servicio arranca llega antes de que se sepa lo que puede este PC.
        let Some(Change::Restart(params)) = bench.director.set_ability(&nvidia(), bench.now) else {
            panic!()
        };
        assert_eq!((params.codec, params.fps), (Codec::Hevc, 120), "sin esperar a que la red dé confianza");
        // En vertical el lado más largo es el otro.
        let tall = ViewRequest { max_width: 1080, max_height: 2460, ..view(Quality::Auto) };
        let mut bench = Bench::new(tall, PathKind::Local);
        bench.director.set_ability(&VideoAbility { max_fps: 30, ..anyone() }, bench.now);
        let params = bench.director.current();
        assert_eq!((params.max_width, params.max_height, params.fps), (1080, 1920, 30));

        // Lo cuenta otro proceso: un disparate no puede tumbar el servicio.
        for (codecs, max_fps, max_side) in [(vec![], 0, 0), (vec![Codec::Hevc], 255, 1)] {
            let ability = VideoAbility { codecs, max_fps, max_side, ..anyone() };
            bench.director.set_ability(&ability, bench.now);
            bench.hold(1, 10.0);
            assert!((10..=240).contains(&bench.fps()));
        }
    }

    #[test]
    fn el_sonido_y_los_ajustes_se_respetan() {
        let mut bench = Bench::new(view(Quality::Auto), PathKind::Local);
        assert!(bench.director.current().audio);
        bench.director.set_audio(false);
        assert_eq!(bench.director.review(bench.now), None, "el sonido se cambia aparte");
        bench.director.set_audio(true);
        let silent = Settings { share_audio: false, max_fps: 60, ..Settings::default() };
        let Some(Change::Restart(params)) = bench.director.set_settings(&silent, bench.now) else { panic!() };
        assert!(!params.audio && params.fps == 60);
    }

    /// Lo que pide el celular no es de fiar.
    #[test]
    fn peticiones_absurdas_dan_algo_razonable() {
        for (max_width, max_height, max_fps) in [(0, 0, 0), (1, 65535, 255), (65535, 65535, 1)] {
            for quality in [Quality::Auto, Quality::Speed, Quality::Sharp] {
                let request = ViewRequest { max_width, max_height, max_fps, ..view(quality) };
                let mut bench = Bench::new(request, PathKind::Local);
                bench.director.set_source((0, 0), bench.now);
                for bps in [0, u32::MAX, 1] {
                    bench.hold(bps, 10.0);
                    let params = bench.director.current();
                    assert!((10..=240).contains(&params.fps), "{params:?}");
                    assert!((MIN_BPS..=MAX_BPS).contains(&params.bitrate_bps), "{params:?}");
                }
            }
        }
    }
}
