//! `estado.json`: lo que se cuentan el servicio y el programa que cambia la versión.
//!
//! Lo escribe el servicio en marcha; el que hace el cambio, solo con el servicio parado. Lo leen versiones
//! distintas, también más viejas que la que lo escribió: los campos solo se añaden, siempre con su valor de
//! fábrica, y ninguno cambia de tipo ni gana valores.
//!
//! Es lo único que dice que hay una versión a prueba. Si falta o está roto no hay ninguna, y nada de lo que
//! se decide sin él puede dejar el PC sin Slipcast.

use crate::notice::{Key, Notice, Refused};
use crate::windows::files;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mirror_proto::language::{Both, Language};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// Lo que dura la prueba de una versión, en minutos de uso.
pub const TRIAL_MINUTES: u32 = 24 * 60;
/// Con tantos arranques en tan poco tiempo, la versión nueva se cae una y otra vez.
const FALLS: usize = 3;
const FALLS_WITHIN_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub seen: Seen,
    /// Dónde se pregunta desde que un aviso lo cambió; si no, donde diga el programa.
    pub base: Option<String>,
    /// La última vez que se preguntó, hora Unix en milisegundos.
    pub asked_ms: Option<u64>,
    /// El último aviso bueno, tal como llegó y en base64url. Se vuelve a comprobar cada vez que se lee.
    pub notice: Option<String>,
    /// La versión de la que ya se avisó fuera de la ventana.
    pub told: Option<String>,
    /// La versión a la que la persona dijo «Ahora no».
    pub later: Option<String>,
    /// Las que fallaron en este PC: solo se ofrece una mayor.
    pub rejected: Vec<String>,
    /// El cambio en marcha, o el que está a prueba.
    pub change: Option<Change>,
    /// Sesiones de Windows a las que hay que devolverles la bandeja. Tras un reinicio pueden ser ya de otros, o no
    /// estar.
    pub reopen: Vec<u32>,
    pub outcome: Option<Outcome>,
}

impl State {
    /// Lo guardado, o nada si falta o no se entiende.
    pub fn load(file: &Path) -> Self {
        match files::read(file) {
            Ok(Some(bytes)) => Self::parse(&bytes),
            Ok(None) => Self::default(),
            Err(error) => {
                log::error!("no se pudo leer {}: {error}", file.display());
                Self::default()
            }
        }
    }

    pub(crate) fn parse(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_else(|error| {
            log::error!("lo que se recordaba de las versiones no se entiende y se empieza de nuevo: {error}");
            Self::default()
        })
    }

    /// O queda todo lo nuevo o queda todo lo anterior, aunque se corte la luz.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        files::replace(file, &serde_json::to_vec(self)?)
    }

    /// Comprueba un aviso recién llegado y, si es bueno, lo recuerda.
    pub fn take_notice(&mut self, bytes: &[u8], keys: &[Key], now_ms: u64) -> Result<Notice, Refused> {
        let (notice, seen) = Notice::open(bytes, keys, &self.seen, now_ms)?;
        self.seen = seen;
        self.notice = Some(URL_SAFE_NO_PAD.encode(bytes));
        if notice.base.is_some() {
            self.base.clone_from(&notice.base);
        }
        Ok(notice)
    }

    /// El último aviso bueno, comprobado otra vez: pudo caducar, o jubilarse su clave. `None` si nunca hubo.
    pub fn last_notice(&self, keys: &[Key], now_ms: u64) -> Option<Result<Notice, Refused>> {
        let bytes = URL_SAFE_NO_PAD.decode(self.notice.as_ref()?).map_err(|_| Refused::Malformed);
        Some(bytes.and_then(|bytes| Notice::open(&bytes, keys, &self.seen, now_ms)).map(|(notice, _)| notice))
    }

    /// Había una bandeja en esas sesiones, y se cerró para hacer un cambio.
    pub(crate) fn reopen_in(&mut self, sessions: Vec<u32>) {
        self.reopen.extend(sessions);
        self.reopen.sort_unstable();
        self.reopen.dedup();
    }

    /// El cambio no salió y en su sitio está la versión de antes. La que falló no se vuelve a ofrecer; la que
    /// no llegó a probarse, sí.
    pub(crate) fn give_up(&mut self, how: How, why: &Both) {
        let Some(change) = self.change.take() else { return };
        if how == How::Undone && !self.rejected.contains(&change.to) {
            self.rejected.push(change.to.clone());
        }
        let [detail, detail_en] =
            [Language::Es, Language::En].map(|language| Some(why.text(language).into()));
        self.outcome = Some(Outcome { version: change.to, how, detail, told: false, detail_en });
    }
}

/// Lo que hay que recordar del último aviso bueno. Ni uno anterior ni uno de una clave jubilada vale ya.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub series: u64,
    pub digest: String,
    pub key: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub from: String,
    pub to: String,
    /// El identificador de este PC y cuántos dispositivos tenía unidos. Una versión que los pierda no vale.
    pub id: String,
    pub peers: usize,
    /// Antes del cambio, el agente estaba listo.
    pub agent: bool,
    /// Y la ventana, abierta.
    pub window: bool,
    /// Cuándo empezó, hora Unix en milisegundos.
    pub at_ms: u64,
    /// La versión nueva está puesta y a prueba. No basta: además debe existir
    /// `Slipcast.anterior\slipcast-host.exe`.
    pub trial: bool,
    /// Lo que lleva a prueba, en minutos de uso.
    pub minutes: u32,
    /// Las últimas veces que arrancó el servicio de la versión nueva.
    pub starts: Vec<u64>,
    /// Su agente se cierra solo una y otra vez, y con la anterior no pasaba.
    pub failed: bool,
}

impl Change {
    /// Arrancó el servicio de la versión que está a prueba.
    pub(crate) fn started(&mut self, now_ms: u64) {
        self.starts.push(now_ms);
        let old = self.starts.len().saturating_sub(FALLS);
        self.starts.drain(..old);
    }

    /// La versión a prueba ya dio motivos para volver a la de antes. No basta con que Windows la llame: su
    /// cuenta de caídas incluye las de la versión vieja y los fallos a propósito del rescate.
    pub(crate) fn failing(&self, now_ms: u64) -> bool {
        let recent = |at: &u64| now_ms.abs_diff(*at) <= FALLS_WITHIN_MS;
        self.trial && (self.failed || (self.starts.len() >= FALLS && self.starts.iter().all(recent)))
    }

    /// Lo mismo, para quien llega cuando ya se estaba volviendo atrás y no sabe cuánto hace.
    pub(crate) fn was_failing(&self) -> bool {
        self.trial && (self.failed || self.starts.len() >= FALLS)
    }
}

/// Cómo acabó el último cambio.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// La que se intentó poner.
    pub version: String,
    pub how: How,
    /// Por qué, para el registro y el informe. En español.
    #[serde(default)]
    pub detail: Option<String>,
    /// La persona ya lo sabe.
    #[serde(default)]
    pub told: bool,
    /// Lo mismo que `detail`, en inglés. Una versión anterior a la 0.5.0 solo escribe el otro.
    #[serde(default)]
    pub detail_en: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Installed,
    /// No se llegó a tocar nada.
    NotStarted,
    /// Se puso y volvió la de antes.
    Undone,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mirror_proto::language::both;
    use serde_json::json;

    #[test]
    fn el_archivo_se_escribe_como_se_acordo() {
        let state = State {
            seen: Seen { series: 12, digest: "ab".repeat(32), key: 1 },
            base: Some("https://otra.ejemplo.app".into()),
            asked_ms: Some(1_798_060_115_682),
            notice: Some("TUlSUk9S".into()),
            told: Some("0.5.0".into()),
            later: Some("0.5.0".into()),
            rejected: vec!["0.4.9".into()],
            change: Some(Change {
                from: "0.4.0".into(),
                to: "0.5.0".into(),
                id: "gr2q7gf5lh6pzfdnurnkvputhm".into(),
                peers: 2,
                agent: true,
                window: false,
                at_ms: 1_798_060_200_000,
                trial: true,
                minutes: 75,
                starts: vec![1_798_060_201_000],
                failed: false,
            }),
            reopen: vec![1, 3],
            outcome: Some(Outcome {
                version: "0.4.9".into(),
                how: How::Undone,
                detail: Some("no dio señales de vida".into()),
                told: true,
                detail_en: Some("it gave no signs of life".into()),
            }),
        };
        let json = json!({
            "seen": { "series": 12, "digest": "ab".repeat(32), "key": 1 },
            "base": "https://otra.ejemplo.app",
            "asked_ms": 1_798_060_115_682_u64,
            "notice": "TUlSUk9S",
            "told": "0.5.0",
            "later": "0.5.0",
            "rejected": ["0.4.9"],
            "change": {
                "from": "0.4.0", "to": "0.5.0", "id": "gr2q7gf5lh6pzfdnurnkvputhm", "peers": 2, "agent": true,
                "window": false, "at_ms": 1_798_060_200_000_u64, "trial": true, "minutes": 75,
                "starts": [1_798_060_201_000_u64], "failed": false
            },
            "reopen": [1, 3],
            "outcome": {
                "version": "0.4.9", "how": "undone", "detail": "no dio señales de vida", "told": true,
                "detail_en": "it gave no signs of life"
            }
        });
        assert_eq!(serde_json::to_value(&state).unwrap(), json);
        assert_eq!(serde_json::from_value::<State>(json).unwrap(), state);
        for (how, name) in
            [(How::Installed, "installed"), (How::NotStarted, "not_started"), (How::Undone, "undone")]
        {
            assert_eq!(serde_json::to_value(how).unwrap(), name);
        }
    }

    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mirror-estado-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn on_trial(starts: &[u64]) -> Change {
        Change { to: "0.5.0".into(), trial: true, starts: starts.into(), ..Change::default() }
    }

    #[test]
    fn se_guarda_y_se_lee() {
        let temp = Temp::new("guardar");
        let file = temp.0.join("actualizacion").join("estado.json");
        assert_eq!(State::load(&file), State::default(), "la primera vez no hay nada");
        let state =
            State { rejected: vec!["0.4.9".into()], change: Some(on_trial(&[1])), ..State::default() };
        state.save(&file).unwrap();
        assert_eq!(State::load(&file), state);
        State::default().save(&file).unwrap();
        assert_eq!(State::load(&file), State::default(), "el nuevo ocupa el sitio del anterior");
        let names: Vec<_> =
            file.parent().unwrap().read_dir().unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["estado.json"], "sin borradores");
    }

    /// Creada desde aquí nacería con los permisos de ProgramData, y ahí escribe cualquiera.
    #[test]
    fn no_crea_la_carpeta_de_datos() {
        let temp = Temp::new("datos");
        let data = temp.0.join("Slipcast");
        assert!(State::default().save(&data.join("actualizacion").join("estado.json")).is_err());
        assert!(!data.exists());
    }

    #[test]
    fn roto_o_a_medias_es_como_si_no_estuviera() {
        let temp = Temp::new("roto");
        let file = temp.0.join("estado.json");
        let state = State { change: Some(on_trial(&[1, 2, 3])), ..State::default() };
        state.save(&file).unwrap();
        // Se fue la luz mientras se escribía el siguiente.
        std::fs::write(temp.0.join("estado.nuevo"), b"{\"change\":").unwrap();
        assert_eq!(State::load(&file), state);
        state.save(&file).expect("un borrador viejo no estorba");
        let whole = std::fs::read(&file).unwrap();
        for len in 0..whole.len() {
            std::fs::write(&file, &whole[..len]).unwrap();
            assert_eq!(State::load(&file), State::default(), "cortado en {len}");
        }
        for bad in [&b"[]"[..], b"null", b"{\"change\":7}", b"\xFF\x00", &[0; 4096]] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(State::load(&file), State::default());
        }
    }

    /// Un antivirus puede tenerlo abierto un instante. Darlo por perdido terminaría la prueba antes de tiempo.
    #[test]
    fn espera_a_que_lo_suelten() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = Temp::new("ocupado");
        let file = temp.0.join("estado.json");
        let state = State { told: Some("0.5.0".into()), ..State::default() };
        state.save(&file).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            drop(held);
        });
        assert_eq!(State::load(&file), state);
        release.join().unwrap();
    }

    #[test]
    fn el_ultimo_aviso_se_recuerda_y_se_vuelve_a_comprobar() {
        use crate::notice::tests::{keys, notice, sign, DAY, NOW};
        let mut state = State::default();
        assert!(state.last_notice(&keys(), NOW).is_none());
        let moved = Notice { base: Some("https://otra.ejemplo.app".into()), ..notice(7, &["0.5.0"]) };
        assert_eq!(state.take_notice(&sign(&moved, 1), &keys(), NOW), Ok(moved.clone()));
        assert_eq!((state.seen.series, state.base.as_deref()), (7, Some("https://otra.ejemplo.app")));
        assert_eq!(state.last_notice(&keys(), NOW), Some(Ok(moved.clone())));

        // Lo que no vale no cambia nada de lo que se recordaba.
        let before = state.clone();
        let old = sign(&notice(6, &["0.6.0"]), 1);
        assert_eq!(state.take_notice(&old, &keys(), NOW), Err(Refused::Older));
        assert_eq!(state, before);
        assert_eq!(state.last_notice(&keys(), NOW + 61 * DAY), Some(Err(Refused::Expired)));
        assert_eq!(state.last_notice(&[], NOW), Some(Err(Refused::UnknownKey)));
        state.notice = Some("esto no es base64".into());
        assert_eq!(state.last_notice(&keys(), NOW), Some(Err(Refused::Malformed)));

        // Uno sin dirección no devuelve a la de antes.
        state.take_notice(&sign(&notice(8, &["0.5.0"]), 2), &keys(), NOW).unwrap();
        assert_eq!((state.seen.key, state.base.as_deref()), (2, Some("https://otra.ejemplo.app")));
    }

    #[test]
    fn tres_arranques_en_diez_minutos_son_un_fallo() {
        const MINUTE: u64 = 60 * 1000;
        let now = 1_798_060_000_000;
        let mut change = on_trial(&[]);
        for ago in [30, 9, 5] {
            change.started(now - ago * MINUTE);
            assert!(!change.failing(now), "{change:?}");
        }
        change.started(now);
        assert_eq!(change.starts.len(), 3, "solo hacen falta los últimos");
        assert!(change.failing(now) && change.was_failing());
        assert!(!change.failing(now + 11 * MINUTE), "ya no son seguidos");
        assert!(!Change { trial: false, ..change.clone() }.failing(now), "no está a prueba");
        // El reloj se corrigió entre un arranque y otro: no se sabe cuánto pasó, así que no cuenta.
        assert!(!on_trial(&[now + 300 * MINUTE, now, now]).failing(now));
        assert!(Change { failed: true, ..on_trial(&[]) }.failing(now), "lo dijo el servicio");
    }

    #[test]
    fn la_que_fallo_no_se_vuelve_a_ofrecer_y_la_que_no_se_probo_si() {
        let mut state = State { change: Some(on_trial(&[])), ..State::default() };
        state.give_up(How::NotStarted, &both("se fue la luz", "the power went out"));
        assert!(state.rejected.is_empty() && state.change.is_none());
        let outcome = state.outcome.clone().unwrap();
        assert_eq!(outcome.how, How::NotStarted);
        let told = (outcome.detail.as_deref(), outcome.detail_en.as_deref());
        assert_eq!(told, (Some("se fue la luz"), Some("the power went out")));
        for _ in 0..2 {
            state.change = Some(on_trial(&[]));
            state.give_up(How::Undone, &both("se caía", "it crashed"));
            assert_eq!(state.rejected, ["0.5.0"]);
        }
        let before = state.clone();
        state.give_up(How::Undone, &both("sin ningún cambio en marcha", "with no change under way"));
        assert_eq!(state, before);
    }

    /// Tras volver atrás, la versión vieja lee lo que dejó la nueva; y a un archivo viejo le faltan campos.
    #[test]
    fn otra_version_lo_puede_leer() {
        assert_eq!(serde_json::from_str::<State>("{}").unwrap(), State::default());
        let newer = json!({
            "algo_nuevo": 1,
            "seen": { "series": 12, "otro": true },
            "change": { "to": "0.6.0", "mas": [] },
            "outcome": { "version": "0.6.0", "how": "installed", "extra": null }
        });
        let read: State = serde_json::from_value(newer).unwrap();
        assert_eq!((read.seen.series, read.change.unwrap().to.as_str()), (12, "0.6.0"));
        assert_eq!(read.outcome.unwrap().how, How::Installed);
    }
}
