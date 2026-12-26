//! Ningún texto se queda en un solo idioma: se busca en el código lo que parece una frase para la persona, y se exige
//! que lleve la suya en inglés justo detrás, como piden `say!`, `Language::pick` y lo demás.

use std::fs;
use std::path::{Path, PathBuf};

/// Donde se le habla a la persona.
const PLACES: [&str; 10] = [
    "crates/mirror-proto/src/ipc.rs",
    "crates/mirror-cable/src",
    "crates/mirror-setup/src/life.rs",
    "crates/mirror-setup/src/setup",
    "crates/mirror-setup/src/setup.rs",
    "crates/mirror-setup/src/shown.rs",
    "crates/mirror-setup/src/system.rs",
    "crates/mirror-setup/src/windows",
    "desktop/instalador/src",
    "desktop/src-tauri/src",
];

/// Lo que lee quien arregla, que se queda en español: el registro, los fallos que no deberían pasar, lo que se le añade a
/// un error al subirlo, por qué se le dice que no a clippy y cómo se llama cada cosa que se deshace.
const FOR_THE_LOG: [&str; 13] = [
    "trace!",
    "debug!",
    "info!",
    "warn!",
    "error!",
    "expect",
    "panic!",
    "unreachable!",
    "context",
    "bail!",
    "allow",
    "push",
    "shift",
];

/// Lo mismo, en frases sueltas que acaban en el registro o en algo que dura un instante. La última no es una frase: así
/// llama Windows a los hilos del sonido.
const ONLY_LOGGED: [&str; 13] = [
    "el servidor no arranca; ver {}",
    "Slipcast: regla por quitar {}-{n}",
    "No se cambió nada.",
    "Lo que había sigue funcionando.",
    "Quedó sin hacer: {}. Vuelve a intentarlo.",
    "tardaba demasiado",
    "aceptó la conexión y no dice nada",
    "ese celular ya no se ve",
    "mensaje demasiado grande",
    "la tubería no es del servicio de Slipcast",
    "el otro extremo se cerró",
    "la persona o el equipo los tienen apagados para Slipcast",
    "Pro Audio",
];

/// Lo que contestan adb y Android, que aquí solo se reconoce.
const FROM_ANDROID: [&str; 8] = [
    "No space left",
    "Successfully paired to ",
    "Wrong password",
    "failed to ",
    "Broadcast completed:",
    "User restriction prevents installing",
    "Uid mode: {op}: ",
    "Low Power Standby Controller:",
];

/// Un texto del código: en qué línea está, dentro de qué llamadas y cuál es el que va justo antes en la misma lista.
#[derive(Debug)]
struct Literal {
    line: usize,
    text: String,
    inside: Vec<String>,
    before: Option<usize>,
}

/// Unos paréntesis abiertos: qué se llama, por cuál de sus partes va y lo que lleva escrito de ella.
#[derive(Default)]
struct Scope {
    call: String,
    part: usize,
    written: String,
    /// El último texto con el que empieza una de sus partes: en cuál, y qué número tiene.
    text: Option<(usize, usize)>,
}

/// Apunta un texto que se acaba de leer. Devuelve el que abre la parte de antes, si este abre la suya. `format!` no
/// cuenta como llamada: `both(format!("…"), format!("…"))` lleva los dos idiomas igual que sin él.
fn opens_a_part(scopes: &mut [Scope], number: usize) -> Option<usize> {
    let mut at = scopes.len() - 1;
    if at > 0 && scopes[at].call == "format!" && scopes[at].part == 0 && scopes[at].written.is_empty() {
        at -= 1;
    }
    let scope = &mut scopes[at];
    if !matches!(scope.written.as_str(), "" | "format!") {
        return None;
    }
    let last = scope.text.replace((scope.part, number));
    last.filter(|(part, _)| part + 1 == scope.part).map(|(_, number)| number)
}

/// Lo que está entre comillas, sin comentarios ni pruebas.
fn literals(code: &str) -> Vec<Literal> {
    let tests =
        ["#[cfg(test)]\nmod ", "#[cfg(test)]\npub mod "].into_iter().filter_map(|start| code.find(start));
    let code = &code[..tests.min().unwrap_or(code.len())];
    let chars: Vec<char> = code.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let (mut found, mut scopes): (Vec<Literal>, _) = (Vec::new(), vec![Scope::default()]);
    let (mut i, mut line, mut word) = (0, 1, String::new());
    while i < chars.len() {
        let c = at(i);
        line += usize::from(c == '\n');
        if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && at(i) != '\n' {
                i += 1;
            }
            continue;
        }
        let hashes = if c == 'r' { (i + 1..).take_while(|&j| at(j) == '#').count() } else { 0 };
        let raw = c == 'r' && at(i + 1 + hashes) == '"' && !at(i.wrapping_sub(1)).is_alphanumeric();
        if c == '"' || raw {
            let start = line;
            let mut text = String::new();
            i += if raw { hashes + 2 } else { 1 };
            let closes = |i: usize| at(i) == '"' && (0..hashes).all(|n| at(i + 1 + n) == '#');
            while i < chars.len() && !closes(i) {
                line += usize::from(at(i) == '\n');
                if at(i) != '\\' || raw {
                    text.push(at(i));
                } else if at(i + 1) == '\n' {
                    // La frase sigue en el renglón de abajo.
                    line += 1;
                    i += 2;
                    while at(i) == ' ' {
                        i += 1;
                    }
                    continue;
                } else {
                    i += 1;
                    text.push(if at(i) == 'n' { ' ' } else { at(i) });
                }
                i += 1;
            }
            i += 1 + hashes;
            let before = opens_a_part(&mut scopes, found.len());
            let inside = scopes.iter().map(|scope| scope.call.clone()).collect();
            found.push(Literal { line: start, text, inside, before });
            scopes.last_mut().unwrap().written.push('"');
            word.clear();
            continue;
        }
        if c == '\'' && (at(i + 2) == '\'' || at(i + 1) == '\\') {
            // Un solo carácter, que puede ser una comilla.
            i += if at(i + 1) == '\\' { 3 } else { 2 };
            while at(i) != '\'' {
                i += 1;
            }
            i += 1;
            scopes.last_mut().unwrap().written.push(c);
            continue;
        }
        if "([{".contains(c) {
            scopes.push(Scope { call: std::mem::take(&mut word), ..Scope::default() });
        } else if ")]}".contains(c) && scopes.len() > 1 {
            scopes.pop();
        } else if c.is_alphanumeric() || "_!".contains(c) {
            word.push(c);
        } else {
            word.clear();
        }
        let scope = scopes.last_mut().unwrap();
        match c {
            ',' => (scope.part, scope.written) = (scope.part + 1, String::new()),
            '(' | '[' | '{' => {}
            _ if c.is_whitespace() => {}
            _ => scope.written.push(c),
        }
        i += 1;
    }
    found
}

/// Dos palabras seguidas, o una sola con letras del español. Ni órdenes, ni rutas, ni claves del registro.
fn is_for_people(text: &str) -> bool {
    let is_word = |word: &&str| {
        let word = word.trim_matches(|c: char| ".,;:¿?()«»“”".contains(c));
        word.chars().count() > 1 && word.chars().all(|c| c.is_alphabetic() || c == '\'')
    };
    let words = text.split(' ').filter(is_word).count();
    let is_order =
        ["am ", "pm ", "getprop ", "android.", "FLAG_"].iter().any(|start| text.starts_with(start));
    (words >= 2 && !is_order) || has_spanish_letters(text)
}

fn has_spanish_letters(text: &str) -> bool {
    text.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '¿', '¡', '«', '»'])
}

/// Lo que en un código está en un solo idioma, o con el inglés sin traducir.
fn missing(code: &str) -> Vec<(usize, String)> {
    let found = literals(code);
    let mut has_english = vec![false; found.len()];
    let mut wrong = Vec::new();
    for (n, second) in found.iter().enumerate() {
        let Some(first) = second.before.filter(|&first| !has_english[first]) else { continue };
        if is_for_people(&found[first].text) {
            (has_english[first], has_english[n]) = (true, true);
            if has_spanish_letters(&second.text) || found[first].text == second.text {
                wrong.push((second.line, second.text.clone()));
            }
        }
    }
    let alone = found.into_iter().zip(has_english).filter(|(literal, paired)| {
        let logged = literal.inside.iter().any(|call| FOR_THE_LOG.contains(&call.as_str()));
        let known = ONLY_LOGGED.iter().chain(&FROM_ANDROID).any(|known| *known == literal.text);
        !paired && !logged && !known && is_for_people(&literal.text)
    });
    wrong.extend(alone.map(|(literal, _)| (literal.line, literal.text)));
    wrong
}

fn files(place: &Path, into: &mut Vec<PathBuf>) {
    if place.is_file() {
        return into.push(place.to_owned());
    }
    for entry in fs::read_dir(place).unwrap_or_else(|why| panic!("{}: {why}", place.display())) {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() || name.ends_with(".rs") && !name.ends_with("tests.rs") {
            files(&path, into);
        }
    }
}

#[test]
fn ningun_texto_se_queda_en_un_solo_idioma() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut wrong = Vec::new();
    for place in PLACES {
        let mut all = Vec::new();
        files(&root.join(place), &mut all);
        for file in all {
            let code = fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
            let name = file.strip_prefix(&root).unwrap().display().to_string();
            wrong.extend(missing(&code).into_iter().map(|(line, text)| format!("{name}:{line}: {text}")));
        }
    }
    assert!(wrong.is_empty(), "sin su inglés detrás:\n{}", wrong.join("\n"));
}

/// Si no, la prueba de arriba pasaría aunque faltara todo.
#[test]
fn se_nota_lo_que_falta() {
    let good = r##"
        // «Un comentario» no se lee.
        let a = said("No se pudo leer", "It couldn't be read");
        let b = language.pick(
            "Una frase larga que \
             sigue abajo.", // con su nota
            "A long sentence.",
        );
        let c = say!(language, "Faltan {n} MB.", "{n} MB more are needed.");
        let e = both(format!("Faltan {n} MB, {}", why.es), format!("{n} MB are missing, {}", why.en));
        log::info!("se conectó: {}", name);
        let d = ('"', "adb", "devices", r"C:\Program Files", b"x");
#[cfg(test)]
mod tests { const X: &str = "Solo en las pruebas."; }"##;
    assert_eq!(missing(good), []);
    for (bad, line) in [
        ("let a = \"No se pudo leer\";", 1),
        ("\nsay(format!(\"Faltan {n} MB\"))", 2),
        ("let a = [\"Conexión\", TITLE];", 1),
        ("pick(\"Una frase.\", \"Otra más, también en español.\")", 1),
        ("pick(\"Una frase.\", \"Una frase.\")", 1),
        ("both(format!(\"Una frase de {}\", name), name)", 1),
        ("match a { A => \"Una frase.\", B => \"otra\" }", 1),
        // La tercera no tiene pareja.
        ("f(\"Una frase.\", \"One sentence.\", \"Otra frase.\")", 1),
    ] {
        let found = missing(bad);
        assert!(found.len() == 1 && found[0].0 == line, "{bad}: {found:?}");
    }
}
