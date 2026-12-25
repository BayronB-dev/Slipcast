//! La limpieza de los informes que la persona guarda para contar un problema.
//!
//! Llevan registros, y en un registro acaban nombres, direcciones y rutas. Aquí está lo único que los quita:
//! lo usan el servicio, la ventana y el celular. Ante la duda se quita: a un informe le puede faltar una
//! palabra, pero no puede contar quién lo envía.

use crate::DeviceId;
use std::cmp::Reverse;
use std::net::{Ipv4Addr, Ipv6Addr};

const ACCOUNT: &str = "[cuenta]";
const LINK: &str = "[enlace]";
const MAIL: &str = "[correo]";
const MAC: &str = "[MAC]";
const ADDRESS: &str = "[dirección]";
const KEY: &str = "[identificador]";

/// Un texto al azar más corto no basta para señalar a nadie, y se confunde con palabras normales.
const KEY_LEN: usize = 22;
/// Una clave de 32 bytes ocupa 43 letras en base64.
const BASE64_LEN: usize = 40;

/// `names`: cada nombre propio que se conozca, como el de un equipo o el de la cuenta de Windows, y con qué
/// cambiarlo («Celular 1», «Este PC»). Los demás no se pueden reconocer: por eso el informe se deja leer.
pub fn clean(text: &str, names: &[(String, String)]) -> String {
    let text = without_names(text, names);
    let text = without_accounts(&text);
    let text = without_links(&text);
    let text = without_mails(&text);
    let text = without_ipv6(&text);
    let text = without_macs(&text);
    let text = without_ipv4(&text);
    without_keys(&text)
}

/// Cambia cada trozo seguido hecho de letras que cumplen `part`. A `change` le llegan también la letra de
/// antes y la de después; si contesta `None`, el trozo se queda como está.
fn each_run(
    text: &str,
    part: impl Fn(char) -> bool,
    change: impl Fn(Option<char>, &str, Option<char>) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&part) {
        let (before, tail) = rest.split_at(start);
        let (run, after) = tail.split_at(tail.find(|c| !part(c)).unwrap_or(tail.len()));
        out.push_str(before);
        let changed = change(before.chars().next_back(), run, after.chars().next());
        out.push_str(changed.as_deref().unwrap_or(run));
        rest = after;
    }
    out + rest
}

fn is_word(letter: Option<char>) -> bool {
    letter.is_some_and(char::is_alphanumeric)
}

// ---------------------------------------------------------------- Nombres

/// En una sola pasada y del más largo al más corto: así ninguno cambia un trozo de otro, ni lo que se puso en
/// lugar de otro.
fn without_names(text: &str, names: &[(String, String)]) -> String {
    let mut names: Vec<(&str, &str)> = names.iter().map(|(name, other)| (name.trim(), &other[..])).collect();
    names.retain(|(name, _)| !name.is_empty());
    names.sort_by_key(|(name, _)| Reverse(name.len()));
    let mut out = String::with_capacity(text.len());
    let (mut rest, mut before) = (text, None);
    while let Some(letter) = rest.chars().next() {
        let found = names.iter().find_map(|(name, other)| {
            let len = same_start(rest, name)?;
            // «Ana» no está en «Anabel», pero sí en «ana-pc».
            let joined = is_word(before) && is_word(name.chars().next())
                || is_word(name.chars().next_back()) && is_word(rest[len..].chars().next());
            (!joined).then_some((len, *other))
        });
        let (len, other) = found.unwrap_or_else(|| (letter.len_utf8(), &rest[..letter.len_utf8()]));
        out.push_str(other);
        before = rest[..len].chars().next_back();
        rest = &rest[len..];
    }
    out
}

/// Cuánto ocupa `name` al principio de `text`. Windows escribe un mismo nombre con mayúsculas y sin ellas.
fn same_start(text: &str, name: &str) -> Option<usize> {
    let mut letters = text.chars();
    for wanted in name.chars() {
        if !letters.next()?.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    Some(text.len() - letters.as_str().len())
}

/// `C:\Users\Ana Pérez\Documents`, también con las barras dobles de una ruta escrita dentro de otro texto.
fn without_accounts(text: &str) -> String {
    const USERS: &str = "users";
    let slash = |c: char| matches!(c, '\\' | '/');
    // Mide lo mismo que el original: solo cambian las letras de un byte.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    while let Some(found) = lower[done..].find(USERS) {
        let (start, end) = (done + found, done + found + USERS.len());
        let name = text.len() - text[end..].trim_start_matches(slash).len();
        out.push_str(&text[done..name]);
        done = name;
        if text[..start].ends_with(slash) && name > end {
            // Puede llevar espacios. Si la ruta termina en él, llega hasta lo primero que no puede ser suyo.
            let foreign = |c: char| slash(c) || c.is_control() || "\"»:;|=,*?<>".contains(c);
            let len = text[name..].find(foreign).unwrap_or(text.len() - name);
            if len > 0 {
                out.push_str(ACCOUNT);
                done += len;
            }
        }
    }
    out + &text[done..]
}

// ---------------------------------------------------------------- Direcciones

/// Hasta el final, porque detrás del servidor puede ir una clave. La del punto de encuentro lleva el nombre
/// de una cuenta de Cloudflare, y en los errores de conexión sale sin el `https://`.
fn without_links(text: &str) -> String {
    let part = |c: char| !c.is_whitespace() && !"\"«»“”<>".contains(c);
    each_run(text, part, |_, run, _| {
        let at = ["://", ".workers.dev"].iter().filter_map(|mark| run.find(mark)).min()?;
        let start =
            run[..at].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "+.-".contains(c)).len();
        let end = run.trim_end_matches([')', ']', '}', ',', ';', '.', ':', '\'']).len();
        Some(format!("{}{LINK}{}", &run[..start], &run[end..]))
    })
}

fn without_mails(text: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || "@._%+-".contains(c);
    each_run(text, part, |_, run, _| {
        let mail = run.trim_matches('.');
        (mail.contains('@') && mail.contains('.')).then(|| run.replacen(mail, MAIL, 1))
    })
}

fn is_ipv6(text: &str) -> bool {
    text.parse().is_ok_and(|ip: Ipv6Addr| !ip.is_loopback() && !ip.is_unspecified())
}

fn is_ipv4(text: &str) -> bool {
    text.parse().is_ok_and(|ip: Ipv4Addr| !ip.is_loopback() && !ip.is_unspecified())
}

fn without_ipv6(text: &str) -> String {
    // Primero las que llevan sus propios corchetes: `[fe80::1%12]:47820`.
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once('[') {
        out.push_str(before);
        let inside =
            tail.split_once(']').filter(|(inside, _)| is_ipv6(inside.split('%').next().unwrap_or("")));
        rest = match inside {
            Some((_, after)) => {
                out.push_str(ADDRESS);
                let port =
                    after.strip_prefix(':').filter(|port| port.starts_with(|c: char| c.is_ascii_digit()));
                port.map_or(after, |port| port.trim_start_matches(|c: char| c.is_ascii_digit()))
            }
            None => {
                out.push('[');
                tail
            }
        };
    }
    out.push_str(rest);

    each_run(
        &out,
        |c| c.is_ascii_hexdigit() || c == ':' || c == '.',
        |before, run, after| {
            // En «desde:fe80::1», la «de» parece el principio de la dirección.
            let address = if is_word(before) { run.split_once(':')?.1 } else { run };
            let address = if address.starts_with("::") { address } else { address.trim_start_matches(':') };
            let address = address.trim_end_matches('.');
            let address = if address.ends_with("::") { address } else { address.trim_end_matches(':') };
            (is_ipv6(address) && !is_word(after)).then(|| run.replacen(address, ADDRESS, 1))
        },
    )
}

/// Seis pares, separados siempre igual.
fn without_macs(text: &str) -> String {
    const LEN: usize = 6 * 3 - 1;
    let is_mac = |bytes: &[u8]| {
        bytes.chunks(3).all(|pair| {
            let hex = pair[..2].iter().all(u8::is_ascii_hexdigit);
            hex && pair.get(2).is_none_or(|mark| *mark == bytes[2] && !mark.is_ascii_hexdigit())
        })
    };
    each_run(
        text,
        |c| c.is_ascii_hexdigit() || c == ':' || c == '-',
        |_, run, _| {
            // Los seis últimos: en «mac:0a:1b…», la «ac» de delante parece otro par.
            let at = run.as_bytes().windows(LEN).rposition(is_mac)?;
            Some(format!("{}{MAC}{}", &run[..at], &run[at + LEN..]))
        },
    )
}

fn without_ipv4(text: &str) -> String {
    each_run(
        text,
        |c| c.is_ascii_digit() || c == '.' || c == ':',
        |_, run, _| {
            let mut parts: Vec<String> = Vec::new();
            let mut found = false;
            // Detrás de una dirección va su puerto.
            let mut port = false;
            for part in run.split(':') {
                let bare = part.trim_matches('.');
                let is_address = is_ipv4(bare);
                match parts.last_mut() {
                    _ if is_address => parts.push(part.replacen(bare, ADDRESS, 1)),
                    Some(address) if port && !bare.is_empty() => {
                        address.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
                    }
                    _ => parts.push(part.into()),
                }
                port = is_address && part.ends_with(bare);
                found |= is_address;
            }
            found.then(|| parts.join(":"))
        },
    )
}

// ---------------------------------------------------------------- Claves e identificadores

fn without_keys(text: &str) -> String {
    let is_mixed = |run: &str| {
        run.contains(|c: char| c.is_ascii_alphabetic()) && run.contains(|c: char| c.is_ascii_digit())
    };
    // Primero la base64 con «+» y «/», que partirían la clave en trozos demasiado cortos para reconocerlos.
    let text = each_run(
        text,
        |c| c.is_ascii_alphanumeric() || c == '+' || c == '/',
        |_, run, _| (run.len() >= BASE64_LEN && is_mixed(run)).then(|| KEY.into()),
    );
    each_run(
        &text,
        |c| c.is_ascii_alphanumeric() || c == '-' || c == '_',
        |_, run, _| {
            // El identificador de un equipo puede salir sin ningún número.
            let is_key = run.len() >= KEY_LEN && is_mixed(run) || run.parse::<DeviceId>().is_ok();
            is_key.then(|| KEY.into())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<(String, String)> {
        let names = [
            ("moto", "Celular 2"),
            ("moto g(60)", "Celular 1"),
            ("Celular de Ana", "Celular 3"),
            ("PC-DE-ANA", "Este PC"),
            ("Ana Pérez", "Cuenta"),
            ("Casa_Pérez 5G", "Wi-Fi"),
            ("  ", "nada"),
        ];
        names.map(|(name, other)| (name.into(), other.into())).into()
    }

    /// Lo que no puede salir, escrito como sale en un registro. Cada uno se pone detrás en todos los sitios
    /// donde suele aparecer.
    const BAITS: [&str; 22] = [
        "moto g(60)",
        "MOTO G(60)",
        "Celular de Ana",
        "PC-DE-ANA",
        "pc-de-ana",
        "Ana Pérez",
        "Casa_Pérez 5G",
        "192.168.1.10",
        "203.0.113.7",
        "2001:db8:1234:5678:9abc:def0:1234:56ab",
        "fe80::1c2d:3e4f",
        "::ffff:192.168.1.20",
        "0a:1b:2c:3d:4e:5f",
        "0A-1B-2C-3D-4E-5F",
        "ana.perez+casa@ejemplo.com",
        "https://mirror-encuentro.ana.workers.dev/Clave_Secreta-1",
        "wss://otro.sitio:8443/x?token=abc,def",
        "mirror-encuentro.ana.workers.dev",
        "ni4ahvpqlgicuhdnv66jxjdssi",
        "aeaqcaibaeaqcaibaeaqcaibae",
        "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w",
        "q83vEjRW/JCr+e8SNF9kKvN7xI0Vn/Qq83vEjRWeJA=",
    ];

    #[test]
    fn ningun_cebo_sobrevive() {
        let around = [
            ("", ""),
            ("conectado con ", ", y ya"),
            ("«", "» conectado (Local)"),
            ("error en ", "."),
            ("addr=", ";"),
            ("desde:", " no contesta"),
            ("Some(", ")"),
            ("[", "]"),
            ("{\"donde\":\"", "\"}"),
            ("[\"", "\", 7]"),
            ("ruta ", "\r\n2026-12-23 15:42:01.123 INFO  hub: sigue"),
        ];
        for bait in BAITS {
            for (before, after) in around {
                let text = clean(&format!("{before}{bait}{after}"), &names());
                let left = text.to_lowercase();
                // Ni entero ni un trozo que diga algo.
                for piece in bait.to_lowercase().split([' ', '/', '+', '?', '=', '@']) {
                    let telling = piece.chars().count() >= 4 && !["celular", "https:"].contains(&piece);
                    assert!(!telling || !left.contains(piece), "«{piece}» de «{bait}» sigue en «{text}»");
                }
                let kept = before.trim_end_matches(['"', '«', '[', '(', ':', '=']);
                assert!(text.starts_with(kept), "se perdió lo de antes: «{text}»");
                let kept = after.trim_start_matches(['"', '»', ']', ')', ',', ';', '.']);
                assert!(text.ends_with(kept), "se perdió lo de después: «{text}»");
                assert_eq!(clean(&text, &names()), text, "limpiar otra vez no cambia nada");
            }
        }
    }

    #[test]
    fn cada_cosa_se_cambia_por_lo_que_es() {
        let line =
            r"moto g(60) en 192.168.1.10:47820, su MAC es 0a:1b:2c:3d:4e:5f; moto en [fe80::1%12]:47820.";
        assert_eq!(
            clean(line, &names()),
            "Celular 1 en [dirección], su MAC es [MAC]; Celular 2 en [dirección]."
        );
        assert_eq!(
            clean("ver https://a.app/x, escribir a ana@a.app o usar gTl3Dqh9F19Wo1Rmw0x-zMuNipG07jei", &[]),
            "ver [enlace], escribir a [correo] o usar [identificador]"
        );
        assert_eq!(clean("mac:0a:1b:2c:3d:4e:5f desde:fe80::1", &[]), "mac:[MAC] desde:[dirección]");
        assert_eq!(
            clean("[192.168.1.10:47820, [2001:db8::1]:47820]", &[]),
            "[[dirección], [dirección]]",
            "una lista de direcciones"
        );
    }

    #[test]
    fn la_carpeta_de_la_cuenta_se_oculta_y_el_resto_de_la_ruta_no() {
        for (path, clean_path) in [
            (r"C:\Users\Ana María\Documents\x.txt", r"C:\Users\[cuenta]\Documents\x.txt"),
            (r"c:\users\ANA~1\AppData\Local", r"c:\users\[cuenta]\AppData\Local"),
            (r#""C:\\Users\\Ana\\Desktop""#, r#""C:\\Users\\[cuenta]\\Desktop""#),
            ("file:/C:/Users/Ana/x", "file:/C:/Users/[cuenta]/x"),
            (
                r"no se pudo abrir C:\Users\Ana: acceso denegado",
                r"no se pudo abrir C:\Users\[cuenta]: acceso denegado",
            ),
            ("no se pudo abrir C:\\Users\\Ana\nsigue", "no se pudo abrir C:\\Users\\[cuenta]\nsigue"),
            (r"C:\Users\", r"C:\Users\"),
            ("Users pueden entrar", "Users pueden entrar"),
        ] {
            assert_eq!(clean(path, &[]), clean_path);
        }
    }

    /// Lo que hace falta para entender un problema tiene que seguir ahí.
    #[test]
    fn lo_que_no_dice_nada_de_nadie_se_queda() {
        for text in [
            "2026-12-23 15:42:01.123 INFO  hub: video: hasta 1920x1080 a 60 cuadros por segundo y 20000 kbps",
            "Slipcast 0.4.0, Windows 10.0.26200.7462, controlador 32.0.101.5762, WebView2 159.0.4402.78",
            "escucha en 127.0.0.1:8797, 0.0.0.0:47820, [::1]:47820 y [::]:47820",
            "mirror_core::endpoint::hub: STUN sin respuesta; core::fmt std::io::Error",
            "la captura falla: 0x887A0004 (DXGI_ERROR_UNSUPPORTED), MF_E_TRANSFORM_STREAM_CHANGE",
            "OMX.qcom.video.decoder.avc.low_latency, c2.android.hevc.decoder en android.media.MediaCodec",
            r"C:\Program Files\Slipcast\slipcast-host.exe agente --evitar nvenc:hevc,vendor:h264",
            "a las 15:42:01, 4,2 ms de ida y vuelta; 1.234.567 bytes; 50 % de 3/4; electroencefalografistas",
            "Anabel y motores no son nombres suyos",
        ] {
            assert_eq!(clean(text, &names()), text);
        }
    }

    #[test]
    fn un_nombre_no_estropea_a_otro() {
        let names = [("Celular", "Celular 2"), ("moto", "Celular 1"), ("ñandú", "Celular 3")];
        let names = names.map(|(name, other)| (name.to_owned(), other.to_owned()));
        assert_eq!(clean("moto, Celular y ÑANDÚ.", &names), "Celular 1, Celular 2 y Celular 3.");
        assert_eq!(clean("moto_1 x-moto motos", &names), "Celular 1_1 x-Celular 1 motos");
        assert_eq!(clean("", &names), "");
    }

    /// Un registro puede traer cualquier cosa.
    #[test]
    fn ningun_texto_lo_hace_fallar() {
        let pieces = [
            "[",
            "]",
            ":",
            "::",
            ".",
            "..",
            "@",
            "://",
            "\\",
            "\\Users\\",
            "Users",
            "%",
            "-",
            "ñ",
            "🙂",
            " ",
            "a",
            "f",
            "0",
            "9",
            "255",
            " 192.168.1.10 ",
            "fe80",
            "0a",
            "\n",
            "/",
            "+",
            "=",
            "workers",
            ".workers.dev",
        ];
        let mut state = 7u64;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..12 {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                text.push_str(pieces[(state >> 40) as usize % pieces.len()]);
            }
            let clean = clean(&text, &names());
            assert!(!clean.contains("192.168.1.10"), "«{text}» quedó en «{clean}»");
        }
    }
}
