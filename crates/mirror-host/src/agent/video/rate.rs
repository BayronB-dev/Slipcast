//! Control de tasa propio, para los codificadores que no respetan bien la que se les pide: se le dice a cada
//! cuadro con qué calidad (QP) salir para que quepa en su parte.
//!
//! Lo que ocupa un cuadro es `coste · 2^(-QP/6)`: seis puntos menos son el doble de bits. Lo que no cambió no
//! cuesta nada. Lo que cambió no se sabe hasta codificarlo, y hay que suponerlo: si no, al pasar a otra ventana
//! saldría un cuadro de un mega. Windows dice qué zona es; se supone que está bastante llena de texto y se
//! corrige con lo que de verdad ocupó.
//!
//! Mirar la imagen antes de codificarla no compensa. Buscar lo que ya estaba en la anterior, aunque fuera
//! desplazado, da un poco más de calidad al desplazar despacio, pero cuesta 1,5 ms por cuadro en la tarjeta y
//! falla donde más falta hace: si se desplaza deprisa, el codificador no lo encuentra y salen hasta 790 KB.

use std::time::Duration;

/// QP más alto de los dos códecs.
const MAX_QP: f64 = 51.0;
/// Cuánto puede mejorar una imagen quieta de un cuadro al siguiente.
const STEP: f64 = 6.0;
/// Lo que se supone que cuesta cada píxel que cambió. Una página llena de letra pequeña son unos 52, y un
/// escritorio normal, 14: con 26, la primera ocupa el doble de su parte y lo demás no sale borroso sin motivo.
const DENSITY: f64 = 26.0;
/// Partes de la tasa que puede ocupar un cuadro antes de que compense tirarlo. A 20 Mbps y 60 por segundo, 146 KB.
const MOST: f64 = 3.5;

fn scale(qp: f64) -> f64 {
    2f64.powf(-qp / 6.0)
}

#[derive(Clone, Copy, Debug)]
pub struct Rate {
    fps: f64,
    /// Bits que le tocan a cada cuadro.
    share: f64,
    min_qp: f64,
    /// Coste que se supone a la imagen entera.
    whole: f64,
    /// Qué parte del próximo cuadro puede ser distinta del anterior.
    changed: f64,
    /// Coste de lo que viene moviéndose de un cuadro al siguiente.
    motion: f64,
    /// Cuánto cuesta de verdad lo que cambia, respecto a lo supuesto. Al desplazar una página casi nada, porque
    /// el codificador la encuentra movida.
    trust: f64,
    /// Lo mismo para volver a describir con más calidad lo que no cambia.
    polish: f64,
    /// Con qué calidad se ve ahora la imagen, en la escala de [`scale`]. Lo que no cambia conserva la mejor que
    /// haya tenido, aunque después se codifique con otra peor.
    sharpness: f64,
    /// Bits que aún estarán saliendo por la red: los que no cupieron en la parte de los últimos cuadros. Todo
    /// lo que venga detrás tiene que esperarlos.
    queue: f64,
}

impl Rate {
    pub fn new(bitrate_bps: u32, fps: u32, pixels: u32, min_qp: u32) -> Self {
        Self {
            fps: fps as f64,
            share: bitrate_bps as f64 / fps as f64,
            min_qp: min_qp as f64,
            whole: pixels as f64 * DENSITY,
            changed: 1.0,
            motion: 0.0,
            trust: 1.0,
            polish: 1.0,
            sharpness: scale(MAX_QP),
            queue: 0.0,
        }
    }

    pub fn set_bitrate(&mut self, bitrate_bps: u32) {
        self.share = bitrate_bps as f64 / self.fps;
    }

    /// Si lo que acaba de salir ocupa tanto que más vale tirarlo y codificar una clave. Al desplazar una página se
    /// aprende que lo que cambia casi no cuesta, y si justo entonces se salta a otra, sale con la calidad de la
    /// anterior: medio mega que tarda más en llegar que en volver a codificarse.
    pub fn missed(&self, bytes: usize, qp: u32) -> bool {
        // Lo que cuesta afinar lo que ya se veía no se tira: una clave lo echaría a perder.
        let refining = (scale(qp as f64) - self.sharpness).max(0.0) * self.whole;
        let too_big = self.changed >= 0.5 && bytes as f64 * 8.0 > MOST * self.share + refining;
        // Con una clave casi igual de buena no se ganaría nada.
        too_big && self.clone().choose(1.0, true, Duration::ZERO) >= qp + STEP as u32
    }

    /// Con qué QP codificar el próximo cuadro: el mejor con el que se espera que quepa. `changed`: qué parte
    /// puede ser distinta del anterior, de 0 a 1; `since`: cuánto hace de ese.
    pub fn choose(&mut self, changed: f32, keyframe: bool, since: Duration) -> u32 {
        self.changed = changed.clamp(0.0, 1.0) as f64;
        if keyframe {
            // Una clave lo describe todo otra vez, y nada de lo aprendido vale para ella.
            (self.changed, self.motion, self.trust) = (1.0, 0.0, 1.0);
        }
        // Mientras no hubo nada que mandar, la red siguió vaciando la cola.
        let missed = (since.as_secs_f64() * self.fps - 1.0).max(0.0);
        self.queue = (self.queue - missed * self.share).max(0.0);
        if self.changed == 0.0 {
            return self.polish_to();
        }
        // Lo que cambia cabe en su parte y además va vaciando la cola.
        let share = (self.share - self.queue / 2.0).max(self.share / 4.0);
        let fits = |qp: f64| {
            let moving = self.moving() * scale(qp);
            moving <= share && moving + self.polishing(qp) <= 2.0 * self.share - self.queue
        };
        let mut qp = if keyframe { self.min_qp } else { self.min_qp.max(self.reached() - STEP) };
        while qp < MAX_QP && !fits(qp) {
            qp += 1.0;
        }
        qp as u32
    }

    /// Lo mismo cuando no ha cambiado nada y solo se afina. Corre menos prisa que lo que se mueve: puede dejar
    /// en la cola lo de un cuadro.
    fn polish_to(&self) -> u32 {
        let reached = self.reached();
        let affordable = 2.0 * self.share - self.queue;
        let mut qp = self.min_qp.max(reached - STEP);
        while qp < reached && self.polishing(qp) > affordable {
            qp += 1.0;
        }
        if qp == reached && self.queue == 0.0 {
            // Con poca tasa no cabe ni el paso más pequeño: se da con la red desocupada, y se espera a que salga.
            qp = self.min_qp.max(reached - 1.0);
        }
        qp as u32
    }

    /// El QP que da la calidad con la que se ve ahora.
    fn reached(&self) -> f64 {
        (-6.0 * self.sharpness.log2()).round().clamp(self.min_qp, MAX_QP)
    }

    fn moving(&self) -> f64 {
        if self.changed == 0.0 {
            0.0
        } else {
            self.motion + self.changed * self.whole * self.trust
        }
    }

    fn polishing(&self, qp: f64) -> f64 {
        (scale(qp) - self.sharpness).max(0.0) * (1.0 - self.changed) * self.whole * self.polish
    }

    /// Lo que ocupó, codificado con ese QP.
    pub fn spent(&mut self, bytes: usize, qp: u32, keyframe: bool) {
        let (bits, scale) = (bytes as f64 * 8.0, scale(qp as f64));
        if !keyframe {
            self.learn(bits, qp as f64);
        }
        self.sharpness = self.sharpness.max(scale) * (1.0 - self.changed) + scale * self.changed;
        // De lo que acaba de aparecer no se sabe nada.
        self.polish += (1.0 - self.polish) * self.changed;
        self.queue = (self.queue + bits - self.share).max(0.0);
    }

    /// Reparte lo que costó entre lo que se afinó y lo que cambió, y corrige lo que se suponía de cada cosa.
    fn learn(&mut self, bits: f64, qp: f64) {
        let polishing = self.polishing(qp);
        let moving = self.moving() * scale(qp);
        if polishing > moving {
            // Con cuidado: a veces el codificador deja casi todo sin afinar, y lo que falta va en el siguiente.
            let seen = ((bits - moving) / polishing).clamp(0.5, 2.0);
            self.polish = (self.polish * seen).clamp(0.01, 5.0);
        }
        if self.changed == 0.0 {
            // Lo que se movía ya paró: cuanto más hace, menos dice de lo que venga.
            self.motion *= 0.8;
            self.trust += (1.0 - self.trust) * 0.2;
            return;
        }
        let cost = (bits - polishing).max(bits * 0.1) / scale(qp);
        let supposed = self.changed * self.whole;
        if supposed > self.motion {
            self.trust = (self.trust + ((cost - self.motion) / supposed).clamp(0.02, 3.0)) / 2.0;
        }
        // Lo que se mueve: si pide más se cree enseguida; si pide menos, poco a poco.
        let motion = (cost - supposed * self.trust).max(0.0);
        self.motion = if motion > self.motion { motion } else { self.motion * 0.6 + motion * 0.4 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS: f64 = 1920.0 * 1080.0;
    const FRAME: Duration = Duration::from_micros(16_667);
    /// Lo que le toca a cada cuadro de 20 Mbps a 60 por segundo.
    const SHARE: usize = 20_000_000 / 8 / 60;

    /// Lo que se ve en la pantalla: cuánto cuesta cada píxel y cómo baja al empeorar la calidad. Es lo medido
    /// con tres codificadores de verdad: una página de letra pequeña, una ventana normal y una foto.
    #[derive(Clone, Copy, Debug)]
    struct Picture {
        density: f64,
        text: bool,
    }

    const PAGE: Picture = Picture { density: 52.0, text: true };
    const WINDOW: Picture = Picture { density: 13.0, text: true };
    const PHOTO: Picture = Picture { density: 5.0, text: false };
    const PLAIN: Picture = Picture { density: 0.2, text: false };

    impl Picture {
        /// Bits que ocupa entera.
        fn bits(self, qp: f64) -> f64 {
            // El texto, con buena calidad, cuesta bastante menos de lo que dice la escala.
            let less = if self.text { (1.0 - (40.0 - qp).max(0.0) * 0.035).max(0.28) } else { 1.0 };
            PIXELS * self.density * less * scale(qp)
        }
    }

    /// Un codificador de mentira: lo que no cambia y ya se veía mejor no le cuesta nada, y si la mejora es muy
    /// pequeña la deja para el siguiente.
    struct Fake {
        rate: Rate,
        shown: (Picture, f64),
        frames: Vec<(usize, u32)>,
    }

    impl Fake {
        /// Con la imagen ya en pantalla y afinada.
        fn showing(picture: Picture, bitrate_bps: u32) -> Self {
            let rate = Rate::new(bitrate_bps, 60, PIXELS as u32, 18);
            let mut fake = Self { rate, shown: (picture, 51.0), frames: Vec::new() };
            fake.frame(0.0, 0.0, true);
            fake
        }

        /// `changed`: lo que dice Windows. `found`: qué parte de eso encuentra el codificador desplazada.
        fn frame(&mut self, changed: f32, found: f64, keyframe: bool) {
            let qp = self.rate.choose(changed, keyframe, FRAME);
            let (q, (picture, reached)) = (qp as f64, self.shown);
            let new = if keyframe { 1.0 } else { changed as f64 * (1.0 - found) };
            let done = ((reached - q) / 3.0).clamp(0.2, 1.0);
            let refined = (picture.bits(q) - picture.bits(reached)).max(0.0) * 0.75 * (1.0 - new) * done;
            let bytes = ((picture.bits(q) * new + refined) / 8.0) as usize + 60;
            let still = scale(reached) + (scale(q) - scale(reached)).max(0.0) * done;
            self.shown.1 = -6.0 * (scale(q) * new + still * (1.0 - new)).log2();
            self.rate.spent(bytes, qp, keyframe);
            self.frames.push((bytes, qp));
        }

        fn still(&mut self, frames: usize) {
            (0..frames).for_each(|_| self.frame(0.0, 0.0, false));
        }

        fn switch_to(&mut self, picture: Picture) {
            self.frames.clear();
            self.shown.0 = picture;
            self.frame(1.0, 0.0, false);
        }

        fn largest(&self) -> usize {
            self.frames.iter().map(|(bytes, _)| *bytes).max().unwrap()
        }

        fn mbps(&self) -> f64 {
            let bytes: usize = self.frames.iter().map(|(bytes, _)| *bytes).sum();
            bytes as f64 * 8.0 * 60.0 / self.frames.len() as f64 / 1e6
        }
    }

    #[test]
    fn una_imagen_quieta_se_afina_hasta_el_final_y_deja_de_gastar() {
        for picture in [PAGE, WINDOW, PHOTO, PLAIN] {
            let mut fake = Fake::showing(picture, 20_000_000);
            fake.still(60);
            assert!(fake.largest() < SHARE * 3, "{picture:?}: {:?}", fake.frames);
            assert!(
                fake.frames[45..].iter().all(|(bytes, qp)| *qp == 18 && *bytes < 500),
                "{:?}",
                fake.frames
            );
        }
        // Con diez veces menos tarda más, pero también llega, y sin empeorar nunca por el camino.
        let mut slow = Fake::showing(PAGE, 2_000_000);
        slow.still(400);
        assert_eq!(slow.frames.last().unwrap().1, 18, "{:?}", slow.frames);
        assert!(slow.frames.windows(2).all(|pair| pair[1].1 <= pair[0].1), "{:?}", slow.frames);
        assert!(slow.mbps() < 2.2, "{:.1} Mbps", slow.mbps());
    }

    /// Lo peor es pasar de una ventana casi vacía a otra llena de texto: lo aprendido de la primera daría un
    /// cuadro de más de un mega.
    #[test]
    fn un_cambio_de_ventana_no_ocupa_mas_que_unos_pocos_cuadros() {
        for before in [PAGE, WINDOW, PHOTO, PLAIN] {
            for after in [PAGE, WINDOW, PHOTO, PLAIN] {
                let mut fake = Fake::showing(before, 20_000_000);
                fake.still(60);
                fake.switch_to(after);
                fake.still(60);
                assert!(fake.largest() < SHARE * 3, "de {before:?} a {after:?}: {:?}", fake.frames);
                // Y se tiene que ver bien pronto.
                assert!(fake.frames[15].1 <= 28, "de {before:?} a {after:?}: {:?}", fake.frames);
            }
        }
    }

    #[test]
    fn lo_que_se_mueve_respeta_la_tasa_y_sus_cambios() {
        let mut fake = Fake::showing(PAGE, 20_000_000);
        for mbps in [20, 5, 60, 20] {
            fake.rate.set_bitrate(mbps * 1_000_000);
            (0..30).for_each(|_| fake.frame(1.0, 0.7, false));
            fake.frames.clear();
            (0..60).for_each(|_| fake.frame(1.0, 0.7, false));
            assert!(
                (0.75..1.1).contains(&(fake.mbps() / mbps as f64)),
                "{:.1} en vez de {mbps}",
                fake.mbps()
            );
        }
    }

    /// Al desplazar cambia toda la zona, pero el codificador la encuentra movida: hay que aprenderlo deprisa, o
    /// se vería borroso. Y olvidarlo en cuanto para, porque lo siguiente puede ser otra ventana.
    #[test]
    fn al_desplazar_se_ve_bien_enseguida_y_despues_no_se_da_por_hecho() {
        let mut fake = Fake::showing(PAGE, 20_000_000);
        fake.still(60);
        fake.frames.clear();
        (0..40).for_each(|_| fake.frame(0.8, 0.97, false));
        assert!(fake.frames[5..].iter().all(|(_, qp)| *qp <= 30), "{:?}", fake.frames);
        fake.still(12);
        fake.switch_to(PAGE);
        assert!(fake.largest() < SHARE * 3, "{:?}", fake.frames);

        // Una clave no aprovecha nada de lo anterior, aunque se esté desplazando.
        (0..40).for_each(|_| fake.frame(0.8, 0.97, false));
        fake.frames.clear();
        fake.frame(0.8, 0.97, true);
        assert!(fake.largest() < SHARE * 3, "{:?}", fake.frames);
    }

    /// Tras afinar del todo salen dos cuadros por segundo. Si la cola solo bajara con ellos, la ventana
    /// siguiente saldría borrosa sin motivo.
    #[test]
    fn la_cola_se_vacia_aunque_no_salga_nada() {
        let mut fake = Fake::showing(PAGE, 20_000_000);
        fake.rate.queue = fake.rate.share * 6.0;
        let busy = fake.rate.clone().choose(1.0, false, FRAME);
        let rested = fake.rate.choose(1.0, false, Duration::from_millis(200));
        assert!(busy > rested + 4, "{busy} con la red ocupada y {rested} después de esperar");
    }

    /// Escribir, o el parpadeo de un cursor: con tan poca zona no hay motivo para perder calidad.
    #[test]
    fn un_cambio_pequeno_sale_nitido_a_la_primera() {
        let mut fake = Fake::showing(PAGE, 20_000_000);
        fake.still(60);
        fake.frames.clear();
        (0..30).for_each(|at| fake.frame(if at % 5 == 0 { 0.002 } else { 0.0 }, 0.0, false));
        assert!(fake.frames.iter().all(|(_, qp)| *qp <= 20), "{:?}", fake.frames);
        fake.frame(0.05, 0.0, false);
        assert!(fake.frames.last().unwrap().1 <= 28, "{:?}", fake.frames.last());
    }

    #[test]
    fn soporta_parametros_absurdos() {
        for (bitrate_bps, fps, pixels) in
            [(200_000, 1, 1), (200_000_000, 240, u32::MAX), (200_000, 240, u32::MAX)]
        {
            let mut rate = Rate::new(bitrate_bps, fps, pixels, 18);
            for bytes in [0, usize::MAX >> 8, 1] {
                for (changed, keyframe) in [(0.0, true), (f32::NAN, false), (1e9, false), (-1.0, false)] {
                    let qp = rate.choose(changed, keyframe, Duration::from_secs(bytes as u64));
                    assert!((18..=51).contains(&qp), "{qp}");
                    rate.spent(bytes, qp, keyframe);
                }
            }
        }
    }
}
