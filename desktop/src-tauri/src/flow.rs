//! Cuadros en camino hacia el visor: cuáles enviar, cuándo empezar de nuevo y qué contarle
//! a quien los codifica.

use mirror_proto::ipc::VideoPacket;
use mirror_proto::session::RxReport;
use std::collections::VecDeque;

/// Cuadros que la página puede tener a la vez sin mostrar.
const MAX_ON_PAGE: usize = 8;
/// Los que esperan aquí. Entre ambos, un cuarto de segundo a 60 cuadros: con más atraso
/// sale más barato pedir una imagen completa que decodificar todo lo acumulado.
const MAX_QUEUED: usize = 8;
const REPORT_EVERY_US: u64 = 100_000;
const ASK_AGAIN_US: u64 = 1_000_000;
/// Un cuadro que la página ni muestra ni descarta en este tiempo ya no va a contestar: lo perdió
/// su decodificador, o ella lleva parada tanto que empezará de nuevo con una clave.
const LOST_ON_PAGE_US: u64 = 1_000_000;
/// Una captura «más antigua» que esto viene de otro reloj.
const MAX_AGE_US: u64 = 10_000_000;

struct Pending {
    frame: u32,
    captured_us: Option<u64>,
    arrived_us: u64,
    sent_us: u64,
}

pub struct VideoFlow {
    queue: VecDeque<(VideoPacket, u64)>,
    /// Enviados a la página, que aún no los mostró ni los descartó.
    on_page: VecDeque<Pending>,
    /// Lo que llegue no se puede decodificar hasta el próximo cuadro clave.
    waiting_key: bool,
    asked_us: Option<u64>,
    period: Period,
    last_shown: u32,
    reported_us: u64,
}

impl Default for VideoFlow {
    /// Quien llega no puede empezar por la mitad: hasta la primera clave no hay nada que enviar.
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            on_page: VecDeque::new(),
            waiting_key: true,
            asked_us: None,
            period: Period::default(),
            last_shown: 0,
            reported_us: 0,
        }
    }
}

#[derive(Default)]
struct Period {
    shown: u16,
    dropped: u16,
    decode_us: u64,
    network_us: u64,
    total_us: u64,
}

impl VideoFlow {
    /// Devuelve si hay que pedir un cuadro clave.
    pub fn push(&mut self, packet: VideoPacket, now_us: u64) -> bool {
        if packet.data.is_empty() {
            // No hay nada que mostrar, y la página no podría contestar.
            return false;
        }
        if packet.keyframe {
            // Una imagen completa deja sin sentido lo que aún no salió.
            self.drop_queue();
            self.waiting_key = false;
            self.asked_us = None;
        } else if self.waiting_key {
            self.count_dropped(1);
            return self.ask(now_us);
        } else if self.queue.len() >= MAX_QUEUED {
            self.count_dropped(1);
            return self.restart(now_us);
        }
        self.queue.push_back((packet, now_us));
        false
    }

    /// El siguiente cuadro que debe salir hacia la página, si no está atascada.
    pub fn pop(&mut self, now_us: u64) -> Option<VideoPacket> {
        if self.on_page.len() >= MAX_ON_PAGE {
            let last = self.on_page.back().map_or(0, |p| p.sent_us);
            if self.queue.is_empty() || now_us.saturating_sub(last) < LOST_ON_PAGE_US {
                return None;
            }
            self.count_dropped(self.on_page.len());
            self.on_page.clear();
        }
        let (packet, arrived_us) = self.queue.pop_front()?;
        let age = arrived_us.checked_sub(packet.capture_us);
        self.on_page.push_back(Pending {
            frame: packet.frame_id,
            captured_us: age.filter(|age| *age < MAX_AGE_US).map(|_| packet.capture_us),
            arrived_us,
            sent_us: now_us,
        });
        Some(packet)
    }

    pub fn shown(&mut self, frame: u32, decode_us: u32, now_us: u64) {
        let Some(pending) = self.take(frame) else { return };
        let since = |start: u64| now_us.saturating_sub(start);
        self.last_shown = frame;
        self.period.shown = self.period.shown.saturating_add(1);
        self.period.decode_us += decode_us as u64;
        self.period.network_us += pending.captured_us.map_or(0, |captured| pending.arrived_us - captured);
        self.period.total_us += since(pending.captured_us.unwrap_or(pending.arrived_us));
    }

    pub fn skipped(&mut self, frame: u32) {
        if self.take(frame).is_some() {
            self.count_dropped(1);
        }
    }

    /// La página no puede seguir decodificando. Devuelve si hay que pedir un cuadro clave.
    pub fn restart(&mut self, now_us: u64) -> bool {
        self.drop_queue();
        self.waiting_key = true;
        self.ask(now_us)
    }

    /// Cada décima de segundo, mientras haya algo que contar.
    pub fn report(&mut self, now_us: u64) -> Option<RxReport> {
        if now_us.saturating_sub(self.reported_us) < REPORT_EVERY_US {
            return None;
        }
        self.reported_us = now_us;
        let period = std::mem::take(&mut self.period);
        if period.shown == 0 && period.dropped == 0 && self.on_page.is_empty() {
            return None;
        }
        let average = |total: u64| (total / period.shown.max(1) as u64).min(u32::MAX as u64) as u32;
        Some(RxReport {
            last_frame: self.last_shown,
            frames_shown: period.shown,
            frames_dropped: period.dropped,
            decode_us: average(period.decode_us),
            network_us: average(period.network_us),
            total_us: average(period.total_us),
        })
    }

    /// Saca un cuadro de los que tiene la página. Los anteriores ya no se mostrarán.
    fn take(&mut self, frame: u32) -> Option<Pending> {
        let at = self.on_page.iter().position(|p| p.frame == frame)?;
        self.count_dropped(at);
        self.on_page.drain(..at);
        self.on_page.pop_front()
    }

    fn drop_queue(&mut self) {
        self.count_dropped(self.queue.len());
        self.queue.clear();
    }

    fn count_dropped(&mut self, count: usize) {
        self.period.dropped = self.period.dropped.saturating_add(count.min(u16::MAX as usize) as u16);
    }

    /// Pide enseguida y, si no llega nada, vuelve a pedir de vez en cuando.
    fn ask(&mut self, now_us: u64) -> bool {
        let due = self.asked_us.is_none_or(|asked| now_us.saturating_sub(asked) >= ASK_AGAIN_US);
        if due {
            self.asked_us = Some(now_us);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::Codec;

    const FRAME_US: u64 = 16_667;

    fn packet(frame_id: u32, keyframe: bool) -> VideoPacket {
        let capture_us = 1_000_000 + frame_id as u64 * FRAME_US;
        VideoPacket {
            frame_id,
            codec: Codec::H264,
            keyframe,
            recovery: false,
            capture_us,
            encoded_us: capture_us,
            data: vec![frame_id as u8; 10],
        }
    }

    /// Llega 9 ms después de capturado.
    fn arrival(frame: u32) -> u64 {
        1_000_000 + frame as u64 * FRAME_US + 9_000
    }

    fn sent(flow: &mut VideoFlow) -> Vec<u32> {
        std::iter::from_fn(|| flow.pop(0)).map(|p| p.frame_id).collect()
    }

    #[test]
    fn los_cuadros_salen_en_orden() {
        let mut flow = VideoFlow::default();
        for i in 0..5 {
            assert!(!flow.push(packet(i, i == 0), arrival(i)));
        }
        assert_eq!(sent(&mut flow), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn quien_llega_a_mitad_pide_una_imagen_completa() {
        let mut flow = VideoFlow::default();
        assert!(flow.push(packet(7, false), arrival(7)));
        assert!(!flow.push(packet(8, false), arrival(8)), "ya está pedida");
        assert!(flow.pop(0).is_none());
        flow.push(packet(9, true), arrival(9));
        assert_eq!(sent(&mut flow), [9]);
    }

    #[test]
    fn si_la_pagina_se_atasca_se_empieza_de_nuevo() {
        let mut flow = VideoFlow::default();
        let mut asked = Vec::new();
        for i in 0..100 {
            if flow.push(packet(i, i == 0), arrival(i)) {
                asked.push(i);
            }
            // La página recibe, pero no muestra nada.
            flow.pop(0);
        }
        assert_eq!(asked, [16, 76], "se pide una vez y se insiste al segundo");

        flow.push(packet(100, true), arrival(100));
        flow.push(packet(101, false), arrival(101));
        assert!(sent(&mut flow).is_empty(), "sigue atascada: enviarle más no ayuda");
        flow.shown(7, 0, arrival(102));
        assert_eq!(sent(&mut flow), [100, 101]);
    }

    /// Un decodificador puede tragarse cuadros sin mostrarlos ni avisar de un fallo.
    #[test]
    fn lo_que_la_pagina_pierde_no_detiene_el_video_para_siempre() {
        let mut flow = VideoFlow::default();
        for i in 0..8 {
            flow.push(packet(i, i == 0), arrival(i));
            assert!(flow.pop(arrival(i)).is_some());
        }
        flow.push(packet(8, true), arrival(8));
        assert!(flow.pop(arrival(8)).is_none(), "todavía puede contestar");
        assert!(flow.pop(arrival(7) + LOST_ON_PAGE_US - 1).is_none());
        assert_eq!(flow.pop(arrival(7) + LOST_ON_PAGE_US).map(|p| p.frame_id), Some(8));
        flow.shown(8, 0, arrival(80));
        flow.shown(3, 0, arrival(80));
        let report = flow.report(arrival(80)).unwrap();
        assert_eq!((report.frames_shown, report.frames_dropped), (1, 8), "contestar tarde no cuenta");
    }

    #[test]
    fn un_cuadro_vacio_no_ocupa_sitio() {
        let mut flow = VideoFlow::default();
        flow.push(packet(0, true), arrival(0));
        for i in 1..50 {
            assert!(!flow.push(VideoPacket { data: Vec::new(), ..packet(i, i % 2 == 0) }, arrival(i)));
        }
        flow.push(packet(50, false), arrival(50));
        assert_eq!(sent(&mut flow), [0, 50]);
    }

    #[test]
    fn una_clave_adelanta_a_lo_que_aun_no_salio() {
        let mut flow = VideoFlow::default();
        for i in 0..4 {
            flow.push(packet(i, i == 0 || i == 3), arrival(i));
        }
        assert_eq!(sent(&mut flow), [3]);
    }

    #[test]
    fn tras_un_fallo_del_decodificador_solo_sirve_una_clave() {
        let mut flow = VideoFlow::default();
        flow.push(packet(0, true), arrival(0));
        assert!(flow.restart(arrival(0)));
        assert!(!flow.restart(arrival(1)), "ya está pedida");
        assert!(!flow.push(packet(1, false), arrival(1)));
        assert_eq!(flow.pop(0).map(|p| p.frame_id), None);
        flow.push(packet(2, true), arrival(2));
        assert_eq!(sent(&mut flow), [2]);
    }

    #[test]
    fn el_informe_resume_cada_decima() {
        let mut flow = VideoFlow::default();
        assert_eq!(flow.report(arrival(0)), None, "nada que contar");
        for i in 0..6 {
            flow.push(packet(i, i == 0), arrival(i));
            flow.pop(arrival(i));
        }
        // El 2 no se llega a mostrar: la página solo avisa del 3.
        for i in [0, 1, 3, 4] {
            flow.shown(i, 2_000, arrival(i) + 3_000);
        }
        flow.skipped(5);
        assert_eq!(flow.report(arrival(0) + 50_000), None, "aún no toca");
        let report = flow.report(arrival(0) + 100_000).unwrap();
        assert_eq!(
            report,
            RxReport {
                last_frame: 4,
                frames_shown: 4,
                frames_dropped: 2,
                decode_us: 2_000,
                network_us: 9_000,
                total_us: 12_000,
            }
        );
        assert_eq!(flow.report(arrival(0) + 200_000), None, "pantalla quieta");
    }

    #[test]
    fn sin_reloj_comun_no_inventa_la_red() {
        let mut flow = VideoFlow::default();
        // Captura en el futuro y captura de hace una hora: relojes distintos.
        let arrived = 5_000_000_000;
        for (i, capture_us) in [(0, arrived + 1), (1, arrived - 3_600_000_000)] {
            flow.push(VideoPacket { capture_us, ..packet(i, true) }, arrived);
            flow.pop(arrived);
            flow.shown(i, 0, arrived + 4_000);
        }
        let report = flow.report(arrived).unwrap();
        assert_eq!((report.network_us, report.total_us), (0, 4_000));
    }

    #[test]
    fn avisos_repetidos_o_inventados_no_cuentan() {
        let mut flow = VideoFlow::default();
        flow.push(packet(0, true), arrival(0));
        flow.pop(arrival(0));
        flow.shown(0, 1, arrival(0));
        flow.shown(0, 1, arrival(0));
        flow.shown(77, 1, arrival(0));
        flow.skipped(99);
        let report = flow.report(arrival(0)).unwrap();
        assert_eq!((report.frames_shown, report.frames_dropped), (1, 0));
    }
}
