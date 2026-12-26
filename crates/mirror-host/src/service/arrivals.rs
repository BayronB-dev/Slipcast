//! Los archivos que envían los celulares, contados como los ve la persona: cuáles van llegando y, cuando termina la
//! tanda, un solo aviso.
//!
//! Quien los escribe y le contesta al celular es [`mirror_core::files`], en su propio hilo. Aquí solo se decide, como en
//! el resto del estado central: sin tocar el disco ni esperar a nadie.

use super::orders::{Orders, Output};
use super::untold::Arrived;
use mirror_core::files::FileEvent;
use mirror_proto::ipc::UiEvent;
use mirror_proto::session::{BulkMsg, PHONE_TRANSFER};
use mirror_proto::DeviceId;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Sin nada más de ese celular durante este rato, la tanda se da por terminada.
pub const BATCH_OVER: Duration = Duration::from_secs(2);
/// Lo que se espera a que avance. El celular se rinde antes: esto es para uno que se quedó callado sin colgar.
const STALL_PATIENCE: Duration = Duration::from_secs(120);
/// Tras un corte, el celular cancela lo que iba a medias y lo vuelve a ofrecer enseguida. En ese hueco no se cuenta
/// que falló: es el mismo archivo, que empieza otra vez.
const RETURN_PATIENCE: Duration = Duration::from_secs(1);

/// Si habla de algo que envía el celular. Los envíos de cada lado se numeran por separado, y solo se distinguen por
/// esto: `Cancel` vale para los dos.
pub fn is_from_phone(msg: &BulkMsg) -> bool {
    let id = match msg {
        BulkMsg::WantApp => return false,
        BulkMsg::Offer { id, .. }
        | BulkMsg::Accept { id }
        | BulkMsg::Refuse { id }
        | BulkMsg::Chunk { id, .. }
        | BulkMsg::Progress { id, .. }
        | BulkMsg::Done { id }
        | BulkMsg::Cancel { id }
        | BulkMsg::OfferApp { id, .. }
        | BulkMsg::Declined { id, .. }
        | BulkMsg::Text { id, .. } => *id,
    };
    id & PHONE_TRANSFER != 0
}

/// Dónde se está dejando un archivo, y en qué sesión de Windows está la persona a la que se le deja.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub session: u32,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Espera su turno para que se le busque sitio.
    Waiting,
    /// Se está abriendo dónde dejarlo.
    Opening,
    Coming,
    /// Se quedó a medias en ese momento, y quizá el celular lo vuelva a ofrecer.
    Lost(Instant),
}

struct Arrival {
    /// Con el que lo conocen las ventanas. Sale de la misma cuenta que los envíos.
    transfer: u32,
    /// Con el que lo conoce el celular.
    id: u32,
    peer: DeviceId,
    name: String,
    size: u64,
    received: u64,
    stage: Stage,
    /// La sesión de Windows cuyas ventanas ya lo conocen: si se acaba, hay que decírselo. Las demás ni saben que existe,
    /// porque su nombre no es cosa suya.
    session: Option<u32>,
    moved_at: Instant,
    /// Nada hasta que tiene sitio.
    path: Option<PathBuf>,
}

struct Batch {
    /// Los que ya llegaron, y dónde quedó el último.
    count: u32,
    place: Option<Place>,
    /// El número del último que llegó entero.
    last: Option<u32>,
    /// La última vez que pasó algo.
    at: Instant,
    /// La persona canceló uno: no quiere ninguno más.
    stopped: bool,
}

impl Batch {
    /// Lo que hay que contar de ella, si llegó algo, y la deja vacía.
    fn take_news(&mut self, id: DeviceId) -> Option<Arrived> {
        let Place { session, path } = self.place.take()?;
        let (count, path) = (std::mem::take(&mut self.count), path.to_string_lossy().into_owned());
        Some(Arrived { session, event: UiEvent::FilesReceived { id, count, path } })
    }
}

#[derive(Default)]
pub struct Arrivals {
    list: Vec<Arrival>,
    /// Existe desde la primera oferta de ese celular hasta que la tanda termina.
    batches: BTreeMap<DeviceId, Batch>,
    /// Se está abriendo un destino. De uno en uno: así un celular que ofrece y cancela sin parar no llena el PC de hilos
    /// ni de archivos vacíos.
    opening: bool,
    /// Cómo va cada uno, para las ventanas de esa sesión.
    news: Vec<(u32, UiEvent)>,
    /// Las tandas que terminaron, para la ventana de quien las recibió.
    arrived: Vec<Arrived>,
}

impl Arrivals {
    /// Ese celular acaba de ofrecer algo. Todavía hay que mirar qué, pero desde ya no se le puede colgar.
    pub fn expect(&mut self, peer: DeviceId, now: Instant) {
        self.batch(peer, now);
    }

    /// Lo que cuenta quien los escribe. `number`: de dónde sale el número de uno nuevo.
    pub fn happened(
        &mut self,
        event: FileEvent,
        number: impl FnOnce() -> u32,
        now: Instant,
        out: &mut Orders,
    ) {
        match event {
            FileEvent::Offered { peer, id, name, size } => {
                if self.batch(peer, now).stopped {
                    return out.push(Output::DropFile { peer, id });
                }
                self.abandon(peer, now, out);
                let again = |arrival: &Arrival| {
                    let lost = matches!(arrival.stage, Stage::Lost(_));
                    lost && (arrival.peer, arrival.size) == (peer, size) && arrival.name == name
                };
                let known = self.list.iter().position(again).map(|at| self.list.remove(at));
                self.list.push(Arrival {
                    session: known.as_ref().and_then(|known| known.session),
                    transfer: known.map_or_else(number, |known| known.transfer),
                    id,
                    peer,
                    name,
                    size,
                    received: 0,
                    stage: Stage::Waiting,
                    moved_at: now,
                    path: None,
                });
                self.open_next(out);
            }
            FileEvent::Progress { peer, id, received, size } => {
                let Some(at) = self.find(peer, id) else { return };
                let arrival = &mut self.list[at];
                (arrival.received, arrival.moved_at) = (received, now);
                // Que ya está lo dice el final, que viene justo detrás.
                if received < size {
                    self.tell(at, false);
                }
            }
            FileEvent::Ended { peer, id, ok } => {
                let Some(at) = self.find(peer, id) else { return };
                self.batch(peer, now);
                if ok {
                    self.list[at].received = self.list[at].size;
                    self.tell(at, false);
                    let Arrival { transfer, session, path, .. } = self.list.remove(at);
                    self.batch(peer, now).last = Some(transfer);
                    if let Some((session, path)) = session.zip(path) {
                        self.received(peer, Place { session, path }, now);
                    }
                } else if self.list[at].session.is_some() {
                    self.list[at].stage = Stage::Lost(now);
                } else {
                    self.list.remove(at);
                }
            }
            // Es para un celular.
            FileEvent::AppOffered { .. } => {}
        }
    }

    /// Contesta a [`Output::SaveFile`]: dónde se está dejando. Si no se pudo, en qué sesión se intentó, si había alguien.
    pub fn landed(
        &mut self,
        peer: DeviceId,
        id: u32,
        place: Result<Place, Option<u32>>,
        now: Instant,
        out: &mut Orders,
    ) {
        self.opening = false;
        let opened = |arrival: &Arrival| arrival.stage == Stage::Opening;
        // Si no está es que el celular lo canceló mientras tanto.
        if let Some(at) = self.find(peer, id).filter(|at| opened(&self.list[*at])) {
            self.batch(peer, now);
            let (session, path) = match place {
                Ok(Place { session, path }) => (Some(session), Some(path)),
                Err(session) => (session, None),
            };
            if self.list[at].session.is_some_and(|before| session != Some(before)) {
                // Empezó otra vez, y mientras tanto se sentó otra persona al PC: a la de antes no le va a llegar.
                self.tell(at, true);
            }
            let arrival = &mut self.list[at];
            (arrival.session, arrival.moved_at) = (session, now);
            if path.is_some() {
                (arrival.stage, arrival.path) = (Stage::Coming, path);
                // Uno vacío parecería terminado antes de estarlo.
                if arrival.size > 0 {
                    self.tell(at, false);
                }
            } else {
                self.fail(at);
            }
        }
        self.open_next(out);
    }

    /// La persona no lo quiere. `false` si ese número no es de algo que esté llegando.
    pub fn cancel(&mut self, transfer: u32, now: Instant, out: &mut Orders) -> bool {
        let coming = self.list.iter().find(|arrival| arrival.transfer == transfer);
        // Las fotos llegan en un suspiro: la que se veía al pulsar pudo terminar justo antes. Esa se queda.
        let ended = || self.batches.iter().find(|(_, batch)| batch.last == Some(transfer));
        let Some(peer) = coming.map(|arrival| arrival.peer).or_else(|| ended().map(|(peer, _)| *peer)) else {
            return false;
        };
        while let Some(at) = self.list.iter().position(|arrival| arrival.peer == peer) {
            self.drop_one(at, now, out);
        }
        // Los que faltan los ofrecerá uno detrás de otro, en cuanto sepa que este no.
        self.batch(peer, now).stopped = true;
        true
    }

    /// Ese celular ya no es de este PC.
    pub fn forget(&mut self, peer: DeviceId) {
        while let Some(at) = self.list.iter().position(|arrival| arrival.peer == peer) {
            self.fail(at);
        }
        self.batches.remove(&peer);
    }

    /// Si está llegando algo de ese celular, o acaba de llegar y puede venir más.
    pub fn busy(&self, peer: DeviceId) -> bool {
        self.batches.contains_key(&peer)
    }

    pub fn any(&self) -> bool {
        !self.batches.is_empty()
    }

    /// Lo que depende del tiempo. Devuelve los celulares de los que ya no llega nada.
    pub fn review(&mut self, now: Instant, out: &mut Orders) -> Vec<DeviceId> {
        while let Some(at) = self.list.iter().position(|arrival| arrival.expiry().is_some_and(|at| at <= now))
        {
            if let Stage::Lost(_) = self.list[at].stage {
                self.fail(at);
            } else {
                log::info!("un celular dejó a medias lo que enviaba");
                self.drop_one(at, now, out);
            }
        }
        let over: Vec<DeviceId> = self
            .batches
            .keys()
            .filter(|peer| self.over_at(**peer).is_some_and(|at| at <= now))
            .copied()
            .collect();
        for id in &over {
            self.arrived.extend(self.batches.remove(id).and_then(|mut batch| batch.take_news(*id)));
        }
        over
    }

    pub fn deadline(&self) -> Option<Instant> {
        let batches = self.batches.keys().filter_map(|peer| self.over_at(*peer));
        self.list.iter().filter_map(Arrival::expiry).chain(batches).min()
    }

    /// En qué sesión de Windows hay que contarlo, y qué.
    pub fn take_news(&mut self) -> Vec<(u32, UiEvent)> {
        std::mem::take(&mut self.news)
    }

    pub fn take_arrived(&mut self) -> Vec<Arrived> {
        std::mem::take(&mut self.arrived)
    }

    fn find(&self, peer: DeviceId, id: u32) -> Option<usize> {
        let same = |arrival: &Arrival| (arrival.peer, arrival.id) == (peer, id);
        self.list.iter().position(|arrival| same(arrival) && !matches!(arrival.stage, Stage::Lost(_)))
    }

    /// La de ese celular, en la que acaba de pasar algo.
    fn batch(&mut self, peer: DeviceId, now: Instant) -> &mut Batch {
        let new = Batch { count: 0, place: None, last: None, at: now, stopped: false };
        let batch = self.batches.entry(peer).or_insert(new);
        batch.at = now;
        batch
    }

    /// Uno llegó entero. Si a mitad de la tanda se sentó otra persona al PC, cada una se entera de lo suyo.
    fn received(&mut self, peer: DeviceId, place: Place, now: Instant) {
        let batch = self.batch(peer, now);
        let of_another = batch.place.as_ref().is_some_and(|last| last.session != place.session);
        let before = if of_another { batch.take_news(peer) } else { None };
        batch.count += 1;
        batch.place = Some(place);
        self.arrived.extend(before);
    }

    /// Cuándo se dará por terminada la tanda, si no llega nada más. Con algo en camino no se sabe.
    fn over_at(&self, peer: DeviceId) -> Option<Instant> {
        let coming = self.list.iter().any(|arrival| arrival.peer == peer);
        self.batches.get(&peer).filter(|_| !coming).map(|batch| batch.at + BATCH_OVER)
    }

    fn open_next(&mut self, out: &mut Orders) {
        if self.opening {
            return;
        }
        let Some(arrival) = self.list.iter_mut().find(|arrival| arrival.stage == Stage::Waiting) else {
            return;
        };
        (arrival.stage, self.opening) = (Stage::Opening, true);
        let Arrival { peer, id, size, .. } = *arrival;
        out.push(Output::SaveFile { peer, id, name: arrival.name.clone(), size });
    }

    /// Un celular envía de uno en uno. Si ofrece otro es que dejó el que estaba llegando, durante un corte o al cerrarse la
    /// app, y no pudo decirlo. Puede ser el mismo, que empieza otra vez.
    fn abandon(&mut self, peer: DeviceId, now: Instant, out: &mut Orders) {
        let coming = |arrival: &&mut Arrival| arrival.peer == peer && arrival.stage == Stage::Coming;
        for arrival in self.list.iter_mut().filter(coming) {
            arrival.stage = Stage::Lost(now);
            out.push(Output::DropFile { peer, id: arrival.id });
        }
    }

    /// Se deja por decisión de este lado: hay que decírselo al celular.
    fn drop_one(&mut self, at: usize, now: Instant, out: &mut Orders) {
        let Arrival { peer, id, .. } = self.list[at];
        self.batch(peer, now);
        out.push(Output::DropFile { peer, id });
        self.fail(at);
    }

    fn fail(&mut self, at: usize) {
        self.tell(at, true);
        self.list.remove(at);
    }

    /// Hasta que se sabe para quién es, no lo ve nadie.
    fn tell(&mut self, at: usize, failed: bool) {
        let arrival = &self.list[at];
        self.news.extend(arrival.session.map(|session| (session, arrival.progress(failed))));
    }
}

impl Arrival {
    fn expiry(&self) -> Option<Instant> {
        match self.stage {
            // Siempre se contesta, aunque una unidad de red apagada tarde medio minuto.
            Stage::Waiting | Stage::Opening => None,
            Stage::Coming => Some(self.moved_at + STALL_PATIENCE),
            Stage::Lost(at) => Some(at + RETURN_PATIENCE),
        }
    }

    fn progress(&self, failed: bool) -> UiEvent {
        UiEvent::FileProgress {
            transfer: self.transfer,
            id: self.peer,
            name: self.name.clone(),
            sent: self.received,
            size: self.size,
            failed,
            incoming: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::session::Declined;

    const PHONE: DeviceId = DeviceId([1; 16]);
    const OTHER: DeviceId = DeviceId([2; 16]);

    /// Quien escribe los archivos y las ventanas, de mentira.
    struct Bench {
        arrivals: Arrivals,
        now: Instant,
        numbers: u32,
        saves: Vec<(DeviceId, u32, String)>,
        drops: Vec<u32>,
        news: Vec<(u32, UiEvent)>,
        arrived: Vec<Arrived>,
        /// La sesión de quien está delante, si hay alguien.
        session: Option<u32>,
    }

    impl Bench {
        fn new() -> Self {
            Self {
                arrivals: Arrivals::default(),
                now: Instant::now(),
                numbers: 40,
                saves: Vec::new(),
                drops: Vec::new(),
                news: Vec::new(),
                arrived: Vec::new(),
                session: Some(1),
            }
        }

        fn act(&mut self, step: impl FnOnce(&mut Arrivals, &mut u32, Instant, &mut Orders)) {
            let mut orders = Orders::default();
            step(&mut self.arrivals, &mut self.numbers, self.now, &mut orders);
            for output in orders.take() {
                match output {
                    Output::SaveFile { peer, id, name, .. } => self.saves.push((peer, id, name)),
                    Output::DropFile { id, .. } => self.drops.push(id),
                    _ => panic!("orden inesperada"),
                }
            }
            self.news.extend(self.arrivals.take_news());
            self.arrived.extend(self.arrivals.take_arrived());
        }

        fn tell(&mut self, event: FileEvent) {
            self.act(|arrivals, numbers, now, out| {
                let number = || {
                    *numbers += 1;
                    *numbers
                };
                arrivals.happened(event, number, now, out);
            });
        }

        fn offer(&mut self, peer: DeviceId, id: u32, name: &str, size: u64) {
            self.act(|arrivals, _, now, _| arrivals.expect(peer, now));
            self.tell(FileEvent::Offered { peer, id, name: name.into(), size });
        }

        /// Se abrió su sitio, o no.
        fn land(&mut self, peer: DeviceId, id: u32, ok: bool) {
            let path = format!(r"D:\Descargas\Slipcast\{id}.jpg").into();
            let session = self.session;
            let place = if ok { Ok(Place { session: session.unwrap(), path }) } else { Err(session) };
            self.act(|arrivals, _, now, out| arrivals.landed(peer, id, place, now, out));
        }

        /// En qué sesión hay que contarlo, cuántos y el último, de lo que terminó.
        fn batches(&mut self) -> Vec<(u32, u32, String)> {
            let told = std::mem::take(&mut self.arrived).into_iter().map(|arrived| match arrived.event {
                UiEvent::FilesReceived { id: PHONE, count, path } => (arrived.session, count, path),
                other => panic!("{other:?}"),
            });
            told.collect()
        }

        fn end(&mut self, peer: DeviceId, id: u32, ok: bool) {
            self.tell(FileEvent::Ended { peer, id, ok });
        }

        fn pass(&mut self, time: Duration) -> Vec<DeviceId> {
            let (end, mut free) = (self.now + time, Vec::new());
            while let Some(due) = self.arrivals.deadline().filter(|due| *due <= end) {
                self.now = due;
                self.act(|arrivals, _, now, out| free.extend(arrivals.review(now, out)));
                assert_ne!(self.arrivals.deadline(), Some(due), "un plazo sin atender haría girar el hilo");
            }
            self.now = end;
            free
        }

        /// (número, bytes, falló) de cada avance contado a las ventanas.
        fn told(&mut self) -> Vec<(u32, u64, bool)> {
            self.told_in().into_iter().map(|(_, what)| what).collect()
        }

        /// Lo mismo, y en qué sesión.
        fn told_in(&mut self) -> Vec<(u32, (u32, u64, bool))> {
            let told = std::mem::take(&mut self.news).into_iter().map(|(session, event)| match event {
                UiEvent::FileProgress { transfer, sent, failed, incoming: true, .. } => {
                    (session, (transfer, sent, failed))
                }
                other => panic!("{other:?}"),
            });
            told.collect()
        }
    }

    #[test]
    fn se_cuenta_como_llega_y_un_solo_aviso_por_tanda() {
        let mut bench = Bench::new();
        for id in 1..=3 {
            bench.offer(PHONE, id, "foto.jpg", 10);
            assert!(bench.told().is_empty(), "todavía no se sabe si cabe");
            bench.land(PHONE, id, true);
            bench.tell(FileEvent::Progress { peer: PHONE, id, received: 4, size: 10 });
            bench.tell(FileEvent::Progress { peer: PHONE, id, received: 10, size: 10 });
            bench.end(PHONE, id, true);
            let n = 40 + id;
            assert_eq!(bench.told(), [(n, 0, false), (n, 4, false), (n, 10, false)]);
            // Entre uno y otro puede pasar un rato.
            assert!(bench.pass(BATCH_OVER - Duration::from_millis(1)).is_empty());
            assert!(bench.arrivals.busy(PHONE) && bench.arrived.is_empty(), "puede venir otro");
        }
        assert_eq!(bench.pass(Duration::from_millis(1)), [PHONE]);
        assert!(bench.news.is_empty(), "la ruta no es para todas las ventanas");
        assert_eq!(bench.batches(), [(1, 3, r"D:\Descargas\Slipcast\3.jpg".to_owned())]);
        assert!(!bench.arrivals.any() && bench.arrivals.deadline().is_none());
    }

    /// Lo que quedó en la carpeta de una cuenta no se le cuenta a la otra.
    #[test]
    fn si_a_mitad_de_la_tanda_se_sienta_otra_persona_cada_una_se_entera_de_lo_suyo() {
        let mut bench = Bench::new();
        for (id, session) in [(1, 1), (2, 1), (3, 2)] {
            bench.session = Some(session);
            bench.offer(PHONE, id, "foto.jpg", 10);
            bench.land(PHONE, id, true);
            bench.end(PHONE, id, true);
        }
        bench.pass(BATCH_OVER);
        let path = |id| format!(r"D:\Descargas\Slipcast\{id}.jpg");
        assert_eq!(bench.batches(), [(1, 2, path(2)), (2, 1, path(3))]);
    }

    /// El nombre de un archivo ya dice mucho: «informe médico.pdf» no es para la ventana de otra cuenta.
    #[test]
    fn como_va_un_archivo_solo_se_cuenta_en_la_sesion_donde_se_guarda() {
        let (ana, luis) = (1, 2);
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "informe médico.pdf", 10);
        bench.land(PHONE, 1, true);
        // Aunque se cambie de cuenta a mitad: la ventana de Ana tiene que enterarse de cómo acabó.
        bench.session = Some(luis);
        bench.tell(FileEvent::Progress { peer: PHONE, id: 1, received: 4, size: 10 });
        bench.end(PHONE, 1, true);
        let told = [(41, 0, false), (41, 4, false), (41, 10, false)];
        assert_eq!(bench.told_in(), told.map(|what| (ana, what)));

        bench.offer(PHONE, 2, "grande.iso", 10);
        bench.land(PHONE, 2, false);
        assert_eq!(bench.told_in(), [(luis, (42, 0, true))], "también de quién era lo que no cupo");

        // Se cortó con uno delante, y vuelve a empezar con el otro.
        bench.offer(PHONE, 3, "video.mp4", 10);
        bench.land(PHONE, 3, true);
        bench.end(PHONE, 3, false);
        bench.session = Some(ana);
        bench.offer(PHONE, 4, "video.mp4", 10);
        bench.land(PHONE, 4, true);
        let told = [(luis, (43, 0, false)), (luis, (43, 0, true)), (ana, (43, 0, false))];
        assert_eq!(bench.told_in(), told);

        // Los dos dejaron la sesión abierta, pero en la pantalla está la de entrar.
        bench.end(PHONE, 4, false);
        bench.session = None;
        bench.offer(PHONE, 5, "video.mp4", 10);
        bench.land(PHONE, 5, false);
        assert_eq!(bench.told_in(), [(ana, (43, 0, true))]);
        bench.offer(PHONE, 6, "otro.mp4", 10);
        bench.land(PHONE, 6, false);
        assert_eq!(bench.told_in(), [], "no hay a quién contárselo");
    }

    #[test]
    fn el_sitio_se_busca_de_uno_en_uno() {
        let mut bench = Bench::new();
        (1..=3).for_each(|id| bench.offer(PHONE, id, "a", 5));
        bench.offer(OTHER, 1, "b", 5);
        assert_eq!(bench.saves.len(), 1);
        // Lo que se cancela mientras espera no llega a abrirse, y lo que se estaba abriendo contesta igual.
        bench.end(PHONE, 1, false);
        bench.end(PHONE, 2, false);
        assert_eq!(bench.saves.len(), 1);
        bench.land(PHONE, 1, true);
        bench.land(PHONE, 3, true);
        let order: Vec<_> = bench.saves.iter().map(|(peer, id, _)| (*peer, *id)).collect();
        assert_eq!(order, [(PHONE, 1), (PHONE, 3), (OTHER, 1)]);
        assert_eq!(bench.told(), [(43, 0, false)], "de los cancelados nadie supo nada");
    }

    /// Para la persona es el mismo archivo, que empieza otra vez.
    #[test]
    fn tras_un_corte_sigue_siendo_el_mismo() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "video.mp4", 10);
        bench.land(PHONE, 1, true);
        bench.tell(FileEvent::Progress { peer: PHONE, id: 1, received: 6, size: 10 });
        bench.end(PHONE, 1, false);
        bench.offer(PHONE, 2, "video.mp4", 10);
        bench.land(PHONE, 2, true);
        bench.pass(RETURN_PATIENCE * 2);
        assert_eq!(bench.told(), [(41, 0, false), (41, 6, false), (41, 0, false)]);

        // Si no lo vuelve a ofrecer, es que falló. Otro archivo no ocupa su lugar.
        bench.end(PHONE, 2, false);
        bench.offer(PHONE, 3, "otro.mp4", 10);
        bench.pass(RETURN_PATIENCE);
        assert_eq!(bench.told(), [(41, 0, true)]);
        bench.end(PHONE, 3, false);
        assert_eq!(bench.pass(BATCH_OVER), [PHONE]);
        assert!(bench.arrived.is_empty(), "no llegó ninguno: no hay nada que celebrar");
    }

    /// Las ventanas lo vieron la primera vez: si la segunda no llega ni a empezar, no se quedan esperándolo.
    #[test]
    fn el_que_empieza_otra_vez_y_se_cancela_tambien_termina() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "video.mp4", 10);
        bench.land(PHONE, 1, true);
        bench.end(PHONE, 1, false);
        bench.offer(PHONE, 2, "video.mp4", 10);
        bench.end(PHONE, 2, false);
        bench.land(PHONE, 2, true);
        assert_eq!(bench.pass(BATCH_OVER), [PHONE]);
        assert_eq!(bench.told(), [(41, 0, false), (41, 0, true)]);
    }

    #[test]
    fn lo_que_no_tiene_sitio_falla_a_la_vista() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "grande.iso", 10);
        bench.land(PHONE, 1, false);
        // Quien los escribe también lo cuenta, después.
        bench.end(PHONE, 1, false);
        assert_eq!(bench.told(), [(41, 0, true)]);
        assert_eq!(bench.pass(BATCH_OVER), [PHONE]);
    }

    #[test]
    fn la_persona_puede_cancelarlo() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 7, "a", 10);
        bench.land(PHONE, 7, true);
        bench.told();
        let mut ours = false;
        bench.act(|arrivals, _, now, out| ours = arrivals.cancel(41, now, out));
        assert!(ours);
        bench.end(PHONE, 7, false);
        assert_eq!((bench.drops.clone(), bench.told()), (vec![7], vec![(41, 0, true)]));
        bench.act(|arrivals, _, now, out| ours = arrivals.cancel(41, now, out));
        assert!(!ours, "ya no está");
    }

    /// Quien pulsa «Cancelar» al ver llegar quinientas fotos no habla solo de la que iba en ese instante.
    #[test]
    fn cancelar_una_detiene_las_que_faltan() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "foto.jpg", 10);
        bench.land(PHONE, 1, true);
        bench.end(PHONE, 1, true);
        bench.offer(PHONE, 2, "foto.jpg", 10);
        bench.land(PHONE, 2, true);
        bench.told();
        bench.act(|arrivals, _, now, out| assert!(arrivals.cancel(42, now, out)));
        bench.end(PHONE, 2, false);
        // Cada vez que se le dice que no, el celular ofrece la siguiente.
        for id in 3..=9 {
            bench.offer(PHONE, id, "foto.jpg", 10);
            assert!(bench.pass(BATCH_OVER / 2).is_empty());
        }
        assert_eq!(bench.drops, (2..=9).collect::<Vec<_>>());
        assert_eq!(bench.told(), [(42, 0, true)], "de las demás no se ve nada");
        assert_eq!(bench.saves.len(), 2, "ni se les busca sitio");
        assert_eq!(bench.pass(BATCH_OVER), [PHONE]);
        assert_eq!(bench.batches(), [(1, 1, r"D:\Descargas\Slipcast\1.jpg".to_owned())]);

        // Lo que se comparta después es otra cosa.
        bench.offer(PHONE, 10, "foto.jpg", 10);
        assert_eq!((bench.saves.len(), bench.drops.len()), (3, 8));
    }

    /// Una foto tarda menos en llegar que una persona en soltar el botón.
    #[test]
    fn cancelar_la_que_acaba_de_llegar_tambien_detiene_las_que_faltan() {
        for next_is_coming in [false, true] {
            let mut bench = Bench::new();
            bench.offer(PHONE, 1, "foto.jpg", 10);
            bench.land(PHONE, 1, true);
            bench.end(PHONE, 1, true);
            if next_is_coming {
                bench.offer(PHONE, 2, "foto.jpg", 10);
                bench.land(PHONE, 2, true);
            }
            bench.act(|arrivals, _, now, out| assert!(arrivals.cancel(41, now, out)));
            bench.offer(PHONE, 3, "foto.jpg", 10);
            assert_eq!(bench.drops, if next_is_coming { vec![2, 3] } else { vec![3] });
            assert_eq!(bench.pass(BATCH_OVER), [PHONE]);
            assert_eq!(bench.batches(), [(1, 1, r"D:\Descargas\Slipcast\1.jpg".to_owned())], "esa ya está");
            // La tanda terminó: ese número ya no dice nada.
            bench.act(|arrivals, _, now, out| assert!(!arrivals.cancel(41, now, out)));
        }
    }

    /// Lo que se le da al núcleo del celular durante un corte se pierde. Si la app se cerró, ni siquiera hubo quien lo
    /// dijera. Pero envía de uno en uno: si ofrece otro es que dejó aquel.
    #[test]
    fn lo_que_el_celular_dejo_sin_decirlo_no_se_queda_a_medias() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 5, "video.mp4", 10);
        bench.land(PHONE, 5, true);
        bench.offer(OTHER, 1, "de otro.jpg", 10);
        bench.land(OTHER, 1, true);
        bench.told();
        bench.offer(PHONE, 6, "foto.jpg", 10);
        assert_eq!(bench.drops, [5], "que se borre lo que se llevaba escrito");
        bench.land(PHONE, 6, true);
        bench.end(PHONE, 6, true);
        assert_eq!(bench.pass(BATCH_OVER), [PHONE], "el aviso no espera a lo que ya no viene");
        assert_eq!(bench.told(), [(43, 0, false), (43, 10, false), (41, 0, true)]);
        assert_eq!(bench.batches().len(), 1);
        assert!(bench.arrivals.busy(OTHER));

        // Si es el mismo, para la persona sigue siendo uno.
        bench.offer(PHONE, 7, "video.mp4", 10);
        bench.land(PHONE, 7, true);
        bench.offer(PHONE, 1, "video.mp4", 10);
        bench.land(PHONE, 1, true);
        bench.pass(RETURN_PATIENCE * 2);
        assert_eq!(bench.told(), [(44, 0, false); 2]);
        assert_eq!(bench.drops, [5, 7]);
    }

    #[test]
    fn uno_que_se_queda_callado_no_se_espera_para_siempre() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 7, "a", 10);
        bench.land(PHONE, 7, true);
        bench.pass(STALL_PATIENCE / 2);
        bench.tell(FileEvent::Progress { peer: PHONE, id: 7, received: 1, size: 10 });
        assert!(bench.pass(STALL_PATIENCE - Duration::from_millis(1)).is_empty());
        assert!(bench.drops.is_empty() && bench.arrivals.busy(PHONE));
        assert_eq!(bench.pass(BATCH_OVER * 2), [PHONE]);
        assert_eq!((bench.drops.clone(), bench.told().pop()), (vec![7], Some((41, 1, true))));
    }

    #[test]
    fn uno_vacio_no_parece_terminado_antes_de_estarlo() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "vacio.txt", 0);
        bench.land(PHONE, 1, true);
        assert!(bench.told().is_empty());
        bench.end(PHONE, 1, true);
        assert_eq!(bench.told(), [(41, 0, false)]);
    }

    #[test]
    fn olvidar_el_celular_no_deja_nada_a_medias() {
        let mut bench = Bench::new();
        bench.offer(PHONE, 1, "a", 10);
        bench.land(PHONE, 1, true);
        bench.told();
        bench.act(|arrivals, _, _, _| arrivals.forget(PHONE));
        assert_eq!(bench.told(), [(41, 0, true)]);
        assert!(!bench.arrivals.any() && bench.arrivals.deadline().is_none());
        // Lo que siguiera de camino ya no cuenta.
        bench.end(PHONE, 1, false);
        assert!(!bench.arrivals.any());
    }

    #[test]
    fn se_distingue_quien_envia() {
        let phone = PHONE_TRANSFER | 1;
        for id in [phone, 1] {
            for msg in [
                BulkMsg::Offer { id, name: "a".into(), size: 1 },
                BulkMsg::Chunk { id, offset: 0, data: vec![1] },
                BulkMsg::Done { id },
                BulkMsg::Cancel { id },
                BulkMsg::Text { id, text: "a".into() },
                BulkMsg::Declined { id, why: Declined::NoSpace },
            ] {
                assert_eq!(is_from_phone(&msg), id == phone, "{msg:?}");
            }
        }
        assert!(!is_from_phone(&BulkMsg::WantApp));
    }
}
