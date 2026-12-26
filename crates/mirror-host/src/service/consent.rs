//! Preguntar a quien está delante del PC si un celular puede unirse.
//!
//! Lo pregunta Windows en nombre del servicio, y no la ventana de Slipcast: un programa del usuario puede
//! manejar esa ventana, pero no pulsar un aviso del sistema.

use super::launch::{active_session, is_active, is_admin, user_and_lock};
use crate::win::os_error;
use mirror_proto::{say, DeviceKind, Language};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::System::RemoteDesktop::WTSSendMessageW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Lo que Windows espera a que la persona conteste. El núcleo le da cinco segundos más.
const PATIENCE: Duration = Duration::from_secs(60);
/// Nadie lee la pregunta y contesta tan deprisa: fue una tecla que iba para otra ventana. Se vuelve a
/// preguntar, y si pasa tantas veces es que algo contesta solo.
const REFLEX: Duration = Duration::from_millis(500);
const MAX_SHOWN: u32 = 3;
/// Con un nombre más largo, el resto de la pregunta se quedaría sin sitio.
const MAX_NAME: usize = 40;

const TITLE: &str = "Slipcast";
/// Encima de todo, pero sin quitarle el teclado a la ventana que lo tenga: si no, el Intro que alguien pulse
/// tras escribir el número del celular contestaría que no, y una «s» que iba para otro programa, que sí.
const STYLE: MESSAGEBOX_STYLE =
    MESSAGEBOX_STYLE(MB_YESNO.0 | MB_DEFBUTTON2.0 | MB_ICONWARNING.0 | MB_TOPMOST.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// Se acabó el tiempo.
    Silence,
    /// No se pudo preguntar: no hay nadie en la sesión, está bloqueada o Windows falló.
    Nobody,
    /// No se preguntó, o el sí no vale: la cuenta no es de administrador.
    NotAdmin,
}

/// Quién quiere unirse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Newcomer {
    /// Ya pasado por [`shown_name`].
    pub name: String,
    pub kind: DeviceKind,
    /// Se está preparando desde este PC, con el cable.
    pub by_cable: bool,
    /// El de la ventana desde la que se le abrió la puerta: es la persona a la que se le pregunta.
    pub language: Language,
}

/// Quién le pregunta a la persona si un celular puede unirse.
#[derive(Clone)]
pub enum Consent {
    /// El de verdad: un aviso del sistema en la sesión que se ve en la pantalla del equipo.
    Windows,
    /// Contesta siempre lo mismo, sin molestar a nadie. Para desarrollo y pruebas.
    Always(Answer),
    /// Lo que decida una prueba.
    Someone(Arc<dyn Fn(&Newcomer) -> Answer + Send + Sync>),
}

impl Consent {
    /// Pregunta y espera la respuesta. Puede tardar un minuto: corre en su propio hilo.
    pub fn ask(&self, newcomer: &Newcomer) -> Answer {
        match self {
            Self::Windows => {
                let Some(session) = active_session() else { return Answer::Nobody };
                let text = question(newcomer);
                let objection = || objection(is_attended(session), || is_admin(session));
                ask(objection, || show(session, &text, PATIENCE))
            }
            Self::Always(answer) => *answer,
            Self::Someone(decide) => decide(newcomer),
        }
    }

    /// Si vale la pena que la ventana de esa sesión enseñe un código. Es una cortesía: quien decide es [`Self::ask`].
    pub fn may_begin(&self, session: u32) -> bool {
        match self {
            Self::Windows => is_admin(session),
            Self::Always(answer) => *answer != Answer::NotAdmin,
            Self::Someone(_) => true,
        }
    }

    /// Si en esa sesión se puede enseñar lo que dice una notificación de un celular. Ahora mismo: con Windows bloqueado
    /// la leería cualquiera que pase por delante. Y solo a quien podría unir ese celular, que es quien ya puede verlo
    /// todo en él: en un PC con varias cuentas, los mensajes de uno no son para los demás.
    pub fn may_show(&self, session: u32) -> bool {
        match self {
            Self::Windows => objection(is_attended(session), || is_admin(session)).is_none(),
            Self::Always(answer) => !matches!(answer, Answer::Nobody | Answer::NotAdmin),
            Self::Someone(_) => true,
        }
    }

    /// Si esa sesión es la que alguien tiene delante, aunque esté bloqueada o su cuenta sea corriente. Basta para
    /// contarle que llegó algo suyo de un celular, que no dice qué.
    pub fn is_in_front(&self, session: u32) -> bool {
        match self {
            Self::Windows => is_active(session),
            Self::Always(answer) => *answer != Answer::Nobody,
            Self::Someone(_) => true,
        }
    }
}

/// Por qué no puede decidir quien esté en una sesión, si es que no puede. Un celular unido maneja el PC entero, también
/// los avisos de administrador.
fn objection(attended: bool, admin: impl FnOnce() -> bool) -> Option<Answer> {
    if !attended {
        Some(Answer::Nobody)
    } else {
        (!admin()).then_some(Answer::NotAdmin)
    }
}

/// Si hay alguien delante con su sesión abierta.
fn is_attended(session: u32) -> bool {
    let (user, locked) = user_and_lock(session);
    user && !locked && is_active(session)
}

/// `show` dice qué contestaron y cuánto tardaron.
fn ask(
    objection: impl Fn() -> Option<Answer>,
    mut show: impl FnMut() -> io::Result<(Answer, Duration)>,
) -> Answer {
    for _ in 0..MAX_SHOWN {
        if let Some(why) = objection() {
            return why;
        }
        match show() {
            Ok((Answer::Yes | Answer::No, taken)) if taken < REFLEX => {}
            // Se mira otra vez: con la sesión bloqueada, por ejemplo, lo podría haber contestado cualquiera que pasara
            // por delante.
            Ok((Answer::Yes, _)) => return objection().unwrap_or(Answer::Yes),
            Ok((answer, _)) => return answer,
            Err(error) => {
                log::error!("Windows no pudo preguntar: {error}");
                return Answer::Nobody;
            }
        }
    }
    Answer::No
}

fn question(newcomer: &Newcomer) -> String {
    let Newcomer { name, kind, by_cable, language } = newcomer;
    let helper = *kind == DeviceKind::Watcher;
    let gets = if helper {
        language.pick(
            "Podrá encenderlo cuando se lo pida uno de tus celulares.",
            "It will be able to turn the PC on when one of your phones asks.",
        )
    } else {
        language.pick(
            "Podrá ver la pantalla y manejarlo, también desde fuera de casa.",
            "It will be able to see the screen and control the PC, even away from home.",
        )
    };
    // Quien fotografíe el código puede adelantarse con el mismo nombre, y entonces el de la persona sigue
    // esperando. Por cable no hay nada que mirar en él.
    let check = if helper || *by_cable {
        ""
    } else {
        language.pick(
            " Ese celular debe decir ahora que falta aceptar.",
            " That phone should now say it's waiting for you to accept.",
        )
    };
    say!(
        language,
        "“{name}” quiere unirse a este PC.\n\n{gets}\n\nAcepta solo si lo acabas de pedir tú.{check}",
        "“{name}” wants to pair with this PC.\n\n{gets}\n\nAccept only if you just asked for this.{check}"
    )
}

/// Muestra el aviso y espera. Quien no conteste a tiempo lo ve desaparecer.
fn show(session: u32, text: &str, patience: Duration) -> io::Result<(Answer, Duration)> {
    let (title, text) = (HSTRING::from(TITLE), HSTRING::from(text));
    // Windows los quiere en bytes, no en letras.
    let size = |text: &HSTRING| (text.len() * size_of::<u16>()) as u32;
    let mut pressed = MESSAGEBOX_RESULT::default();
    let start = Instant::now();
    unsafe {
        let (title_size, text_size, seconds) = (size(&title), size(&text), patience.as_secs() as u32);
        WTSSendMessageW(
            None,
            session,
            &title,
            title_size,
            &text,
            text_size,
            STYLE,
            seconds,
            &mut pressed,
            true,
        )
    }
    .map_err(os_error)?;
    let answer = match pressed {
        IDYES => Answer::Yes,
        IDNO => Answer::No,
        IDTIMEOUT => Answer::Silence,
        // La sesión se cerró con la pregunta a la vista.
        _ => Answer::Nobody,
    };
    Ok((answer, start.elapsed()))
}

/// El nombre de un celular, listo para citarlo entre comillas. Lo escribe el otro equipo: no debe poder
/// cerrarlas, seguir la frase en otra línea ni empujar el resto fuera de la vista. Lo que no se ve ya lo quitó
/// el núcleo.
pub fn shown_name(name: &str, language: Language) -> String {
    let plain = |c: &char| c.is_alphanumeric() || c.is_whitespace() || ".,-_+()&'’/#".contains(*c);
    let clean: String = name.chars().filter(plain).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return language.pick("Celular", "Phone").into();
    }
    if clean.chars().count() <= MAX_NAME {
        return clean;
    }
    let short: String = clean.chars().take(MAX_NAME - 1).collect();
    format!("{}…", short.trim_end())
}

#[cfg(test)]
mod tests {
    use super::super::launch::session_of;
    use super::*;
    use std::cell::Cell;

    #[test]
    fn un_nombre_no_puede_reescribir_la_pregunta() {
        for (given, shown) in [
            ("moto g(60)", "moto g(60)"),
            ("Celular de José, nº 2", "Celular de José, nº 2"),
            ("Ana's Galaxy S24+", "Ana's Galaxy S24+"),
            // Cierra las comillas y sigue por su cuenta.
            ("Ana” ya está unido. “Windows", "Ana ya está unido. Windows"),
            ("x\" y «z»", "x y z"),
            ("Ana’s Galaxy", "Ana’s Galaxy"),
            ("uno\r\n\r\ndos\ttres", "uno dos tres"),
            ("a\u{2028}b\u{202E}c\u{200B}d\u{0}e", "a bcde"),
            ("   mucho          aire   ", "mucho aire"),
            ("📱 de Ana", "de Ana"),
            ("📱", "Celular"),
            ("", "Celular"),
        ] {
            assert_eq!(shown_name(given, Language::Es), shown, "{given:?}");
        }
        assert_eq!(shown_name("📱", Language::En), "Phone");
        let long = shown_name(&"Samsung Galaxy ".repeat(20), Language::Es);
        assert_eq!(long.chars().count(), MAX_NAME);
        assert!(long.starts_with("Samsung Galaxy Samsung") && long.ends_with('…'), "{long}");
        // Acortarlo no deja un espacio colgando delante de los puntos.
        let tight = format!("{} bcd", "a".repeat(MAX_NAME - 2));
        assert!(shown_name(&tight, Language::Es).ends_with("a…"));
    }

    #[test]
    fn la_pregunta_dice_quien_y_a_que_da_permiso() {
        let asked = |kind, by_cable| {
            let language = Language::Es;
            question(&Newcomer { name: "moto g(60)".into(), kind, by_cable, language })
        };
        let cable = asked(DeviceKind::Phone, true);
        assert_eq!(
            cable.replace("\n\n", " "),
            "“moto g(60)” quiere unirse a este PC. Podrá ver la pantalla y manejarlo, también desde fuera de \
             casa. Acepta solo si lo acabas de pedir tú."
        );
        // Si otro se adelantó con el mismo nombre, el celular de la persona no lo dirá.
        let code = asked(DeviceKind::Phone, false);
        assert_eq!(code, format!("{cable} Ese celular debe decir ahora que falta aceptar."));
        // Un ayudante no ve ni maneja nada: decir otra cosa asustaría sin motivo.
        let helper = asked(DeviceKind::Watcher, false);
        assert!(helper.contains("encenderlo") && !helper.contains("pantalla"), "{helper}");
        assert!(helper.ends_with("Acepta solo si lo acabas de pedir tú."));
    }

    /// Quien lee inglés tiene que saber igual de bien qué está aceptando.
    #[test]
    fn la_pregunta_se_hace_en_el_idioma_de_la_ventana() {
        let asked = |kind, by_cable| {
            let language = Language::En;
            question(&Newcomer { name: "moto g(60)".into(), kind, by_cable, language }).replace("\n\n", " ")
        };
        let cable =
            "“moto g(60)” wants to pair with this PC. It will be able to see the screen and control the PC, \
                     even away from home. Accept only if you just asked for this.";
        assert_eq!(asked(DeviceKind::Phone, true), cable);
        let code = asked(DeviceKind::Phone, false);
        assert_eq!(code, format!("{cable} That phone should now say it's waiting for you to accept."));
        let helper = asked(DeviceKind::Watcher, false);
        assert!(helper.contains("turn the PC on") && !helper.contains("screen"), "{helper}");
        assert!(helper.ends_with("Accept only if you just asked for this."));
    }

    /// Pregunta a alguien que contesta lo siguiente de la lista tras esos milisegundos. Devuelve también
    /// cuántas veces vio el aviso.
    fn asked(objection: impl Fn() -> Option<Answer>, answers: &[(Answer, u64)]) -> (Answer, usize) {
        let mut shown = 0;
        let answer = ask(objection, || {
            let (answer, ms) = answers[shown];
            shown += 1;
            Ok((answer, Duration::from_millis(ms)))
        });
        (answer, shown)
    }

    #[test]
    fn se_hace_lo_que_diga_la_persona() {
        for answer in [Answer::Yes, Answer::No, Answer::Silence] {
            assert_eq!(asked(|| None, &[(answer, 2_000)]), (answer, 1));
        }
    }

    /// Con la sesión bloqueada, el aviso lo podría contestar cualquiera que pase por delante. Y quien no es
    /// administrador no puede dar un permiso que no tiene.
    #[test]
    fn donde_no_vale_ni_se_pregunta_ni_cuenta_el_si() {
        for why in [Answer::Nobody, Answer::NotAdmin] {
            assert_eq!(asked(|| Some(why), &[(Answer::Yes, 2_000)]), (why, 0), "no debe ni aparecer");
            // Dejó de valer con la pregunta a la vista.
            for (answer, valid) in [(Answer::Yes, why), (Answer::No, Answer::No)] {
                let looks = Cell::new(0);
                let not_at_first = || (looks.replace(looks.get() + 1) > 0).then_some(why);
                assert_eq!(asked(not_at_first, &[(answer, 2_000)]), (valid, 1));
            }
        }
    }

    #[test]
    fn solo_decide_un_administrador_que_este_delante() {
        assert_eq!(objection(true, || true), None);
        assert_eq!(objection(true, || false), Some(Answer::NotAdmin));
        // Sin nadie delante no hay cuenta que mirar: decir que falta un administrador confundiría.
        assert_eq!(objection(false, || unreachable!()), Some(Answer::Nobody));
        // De una sesión que no existe, Windows no dice nada: es que no.
        assert!(!is_admin(9_999));
        assert!(!Consent::Windows.may_begin(9_999));
        // Quien ejecuta la prueba sí lo es.
        assert!(Consent::Windows.may_begin(session_of(std::process::id()).unwrap()));
    }

    /// En desarrollo contesta lo que se le diga, sea quien sea la cuenta.
    #[test]
    fn solo_el_de_verdad_mira_la_cuenta() {
        assert!(Consent::Always(Answer::No).may_begin(9_999));
        assert!(Consent::Someone(Arc::new(|_| Answer::NotAdmin)).may_begin(9_999));
        assert!(!Consent::Always(Answer::NotAdmin).may_begin(9_999), "hace de cuenta corriente");
    }

    #[test]
    fn lo_que_dice_una_notificacion_solo_lo_ve_un_administrador_que_este_delante() {
        assert!(!Consent::Windows.may_show(9_999), "en esa sesión no hay nadie");
        // La cero es la de los servicios: siempre está, y nunca hay una persona en ella.
        assert!(!Consent::Windows.may_show(0));
        for (answer, shown) in
            [(Answer::Yes, true), (Answer::No, true), (Answer::Nobody, false), (Answer::NotAdmin, false)]
        {
            assert_eq!(Consent::Always(answer).may_show(9_999), shown, "{answer:?}");
        }
    }

    /// La pregunta puede aparecer mientras alguien escribe: esa tecla no es una respuesta.
    #[test]
    fn una_tecla_que_iba_para_otro_sitio_no_contesta() {
        let answers = [(Answer::Yes, 0), (Answer::No, 499), (Answer::No, 500)];
        assert_eq!(asked(|| None, &answers), (Answer::No, 3));
        // Pero no se insiste para siempre, y ante la duda es que no.
        let (answer, shown) = asked(|| None, &[(Answer::Yes, 0); 9]);
        assert!(answer == Answer::No && shown <= 4, "{answer:?} {shown}");
    }

    /// Pulsar Intro es decir que no, y nadie lo pulsa por error porque el teclado sigue donde estaba. El
    /// núcleo le da 65 s: si Windows esperara más, la persona podría decir que sí cuando ya no vale.
    #[test]
    fn el_aviso_no_acepta_por_descuido() {
        assert_eq!(STYLE.0 & 0xF, MB_YESNO.0);
        assert_eq!(STYLE.0 & 0xF00, MB_DEFBUTTON2.0);
        assert_eq!(STYLE.0 & (MB_TOPMOST.0 | MB_SYSTEMMODAL.0 | MB_SETFOREGROUND.0), MB_TOPMOST.0);
        assert_eq!(PATIENCE.as_secs(), 60);
    }

    #[test]
    fn si_windows_no_puede_preguntar_no_entra_nadie() {
        assert_eq!(ask(|| None, || Err(io::Error::other("sin permiso"))), Answer::Nobody);
        // Una sesión que no existe.
        assert!(show(9_999, "no se ve", Duration::from_secs(1)).is_err());
    }
}
