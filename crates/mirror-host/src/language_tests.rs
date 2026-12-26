//! Que nada de lo que lee una persona se quede en un solo idioma. Recorre el código de este paquete y busca los textos
//! en español que no llevan al lado el inglés: van con `say!`, `pick` o `both`. Lo que solo va al registro no cuenta.

use std::collections::BTreeSet;
use std::path::Path;

/// Lo que se queda en español, y por qué: el archivo, la función (vacía si es todo el archivo) y el motivo. Al que ya
/// no le haga falta, la prueba lo dice.
const EXCEPTIONS: &[(&str, &str, &str)] = &[
    ("agent/audio.rs", "start", LOGGED),
    ("agent/controls.rs", "describe", LOGGED),
    ("agent/controls.rs", "type_text", LOGGED),
    ("agent/process.rs", "run", LOGGED),
    ("ipc.rs", "read", LOGGED),
    ("service/erase.rs", "run", LOGGED),
    ("service/mod.rs", "run", LOGGED),
    ("service/power.rs", "run", LOGGED),
    ("service/scm.rs", "service_main", LOGGED),
    ("service/store.rs", "load", LOGGED),
    ("service/supervisor.rs", "attend", LOGGED),
    ("service/ui.rs", "check", LOGGED),
    ("service/ui.rs", "admit", LOGGED),
    ("agent/video/synthetic.rs", "", OURS),
    ("agent/video/trial.rs", "run", OURS),
    ("agent/video/trial.rs", "report", OURS),
    ("agent/video/trial.rs", "describe", OURS),
    ("bin/banco.rs", "", OURS),
    ("bin/prueba.rs", "", OURS),
    ("main.rs", "", OURS),
    ("service/development.rs", "", OURS),
];
const LOGGED: &str = "acaba en el registro";
const OURS: &str = "es de quien desarrolla o de sus voluntarios";

const LETTERS: &str = "áéíóúüñÁÉÍÓÚÜÑ¿¡«»";
/// Ninguna es también inglesa. Una sola no dice nada: «es» o «en» son nombres de idioma.
const WORDS: [&str; 24] = [
    "al", "con", "de", "del", "desde", "el", "en", "es", "esta", "este", "hay", "la", "las", "lo", "los",
    "para", "por", "que", "se", "sin", "solo", "su", "un", "una",
];

pub(crate) fn is_spanish(text: &str) -> bool {
    let word = |word: &str| word.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase();
    let words: Vec<_> = text.split_whitespace().map(word).filter(|word| !word.is_empty()).collect();
    !words.is_empty() && text.contains(|letter| LETTERS.contains(letter))
        || words.len() > 1 && words.iter().any(|word| WORDS.contains(&word.as_str()))
}

/// Un texto que debería estar en los dos idiomas, y dónde está.
#[derive(Debug, PartialEq)]
struct Lonely {
    line: usize,
    function: String,
    text: String,
}

/// Lo que hay entre un paréntesis, o una llave, y el que lo cierra.
enum Scope {
    /// Lleva los dos idiomas: el español y el inglés están en `places`. `at`: por dónde va.
    Pair {
        places: (usize, usize),
        at: usize,
    },
    /// Pruebas, registros y lo que se dice al caerse el programa.
    Unseen,
    Function(String),
    Other,
}

/// Lo que se llama justo antes de un paréntesis.
fn scope_of(call: &str) -> Scope {
    const UNSEEN: [&str; 8] =
        ["assert!", "assert_eq!", "assert_ne!", "eprintln!", "expect", "panic!", "println!", "unreachable!"];
    let name = call.rsplit([':', '.']).next().unwrap_or_default();
    match name {
        "say!" => Scope::Pair { places: (1, 2), at: 0 },
        "pick" | "both" => Scope::Pair { places: (0, 1), at: 0 },
        _ if call.starts_with("log::") || UNSEEN.contains(&name) => Scope::Unseen,
        _ => Scope::Other,
    }
}

/// Lee el código lo justo para saber qué textos lleva y dentro de qué está cada uno.
fn lonely_texts(code: &str) -> Vec<Lonely> {
    const TESTS: &str = "#[cfg(test)]";
    let letters: Vec<char> = code.chars().collect();
    let here = |at: usize, text: &str| text.chars().enumerate().all(|(n, c)| letters.get(at + n) == Some(&c));
    let (mut found, mut scopes) = (Vec::new(), Vec::new());
    // La palabra que se está leyendo y la anterior; la función que empieza en la próxima llave, o si son pruebas.
    let (mut word, mut before) = (String::new(), String::new());
    let (mut function, mut tests) = (None, false);
    let (mut at, mut line) = (0, 1);
    while let Some(&letter) = letters.get(at) {
        let start = at;
        if here(at, "//") {
            at += letters[at..].iter().take_while(|c| **c != '\n').count();
        } else if here(at, TESTS) {
            tests = true;
            at += TESTS.len();
        } else if let Some(marks) = raw_marks(&letters[at..]).filter(|_| word.is_empty()) {
            let end = format!("\"{}", "#".repeat(marks));
            let open = at + letters[at..].iter().position(|c| *c == '"').unwrap() + 1;
            let len = (open..).find(|at| here(*at, &end) || *at >= letters.len()).unwrap() - open;
            check(&letters[open..open + len], line, &scopes, &mut found);
            at = open + len + end.len();
        } else if letter == '"' {
            let mut end = at + 1;
            while letters.get(end).is_some_and(|c| *c != '"') {
                end += if letters[end] == '\\' { 2 } else { 1 };
            }
            check(&letters[at + 1..end], line, &scopes, &mut found);
            at = end + 1;
        } else if letter == '\'' {
            // Una letra suelta; si no se cierra, era el nombre de una vida.
            let len = if letters.get(at + 1) == Some(&'\\') {
                letters[at + 3..].iter().position(|c| *c == '\'').map(|end| end + 4)
            } else {
                (letters.get(at + 2) == Some(&'\'')).then_some(3)
            };
            at += len.unwrap_or(1);
        } else if letter.is_alphanumeric() || "_:.!".contains(letter) {
            word.push(letter);
            at += 1;
            continue;
        } else {
            if before == "fn" && !word.is_empty() {
                function = Some(word.clone());
            }
            match letter {
                '(' | '[' => scopes.push(scope_of(&word)),
                '{' if std::mem::take(&mut tests) => scopes.push(Scope::Unseen),
                '{' => scopes.push(function.take().map_or(Scope::Other, Scope::Function)),
                ')' | ']' | '}' => _ = scopes.pop(),
                ',' => {
                    if let Some(Scope::Pair { at, .. }) = scopes.last_mut() {
                        *at += 1;
                    }
                }
                ';' if !matches!(scopes.last(), Some(Scope::Other)) => (function, tests) = (None, false),
                _ => {}
            }
            at += 1;
        }
        line += letters[start..at.min(letters.len())].iter().filter(|c| **c == '\n').count();
        if !word.is_empty() {
            before = std::mem::take(&mut word);
        }
    }
    found
}

/// `r"`, `r#"`, `br"`…: cuántas almohadillas lleva.
fn raw_marks(code: &[char]) -> Option<usize> {
    let code = code.strip_prefix(&['b']).unwrap_or(code).strip_prefix(&['r'])?;
    let marks = code.iter().take_while(|c| **c == '#').count();
    (code.get(marks) == Some(&'"')).then_some(marks)
}

fn check(literal: &[char], line: usize, scopes: &[Scope], found: &mut Vec<Lonely>) {
    let text = readable(literal);
    if !is_spanish(&text) || scopes.iter().any(|scope| matches!(scope, Scope::Unseen)) {
        return;
    }
    let pair = scopes.iter().rev().find_map(|scope| match scope {
        Scope::Pair { places: (spanish, _), at } => Some(at == spanish),
        _ => None,
    });
    if pair != Some(true) {
        let function = scopes.iter().rev().find_map(|scope| match scope {
            Scope::Function(name) => Some(name.clone()),
            _ => None,
        });
        found.push(Lonely { line, function: function.unwrap_or_default(), text });
    }
}

/// Sin lo que se escribe con barra ni lo que se sustituye, que va entre llaves.
fn readable(literal: &[char]) -> String {
    let (mut text, mut depth, mut letters) = (String::new(), 0, literal.iter());
    while let Some(letter) = letters.next() {
        match letter {
            '\\' => {
                letters.next();
                text.push(' ');
            }
            '{' => depth += 1,
            '}' => depth = (depth - 1i32).max(0),
            letter if depth == 0 => text.push(*letter),
            _ => {}
        }
    }
    text
}

/// Todos los archivos de código, menos los que son solo pruebas: su ruta desde `src` y lo que dicen.
fn sources(folder: &Path, root: &Path, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            sources(&path, root, found);
        } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") {
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn lo_que_lee_una_persona_esta_en_los_dos_idiomas() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &root, &mut files);
    assert!(files.len() > 40, "{}", files.len());
    let (mut lonely, mut needed) = (Vec::new(), BTreeSet::new());
    for (file, code) in files {
        for Lonely { line, function, text } in lonely_texts(&code) {
            let excused = EXCEPTIONS.iter().position(|(excused, inside, _)| {
                *excused == file && (inside.is_empty() || *inside == function)
            });
            match excused {
                Some(at) => _ = needed.insert(at),
                None => lonely.push(format!("{file}:{line}, en `{function}`: {text}")),
            }
        }
    }
    assert!(
        lonely.is_empty(),
        "Esto lo puede leer alguien que no sabe español. Ponlo en los dos idiomas con `say!`, `pick` o `both`; si \
         nadie lo lee, añádelo a EXCEPTIONS con el motivo:\n{}",
        lonely.join("\n")
    );
    let spare: Vec<_> =
        (0..EXCEPTIONS.len()).filter(|at| !needed.contains(at)).map(|at| EXCEPTIONS[at]).collect();
    assert!(spare.is_empty(), "ya no hacen falta en EXCEPTIONS: {spare:?}");
}

/// Si el que busca se quedara ciego, la prueba de arriba pasaría siempre.
#[test]
fn se_encuentra_lo_que_falta_por_traducir() {
    let code = r###"
        //! «Un comentario» no cuenta.
        const TITLE: &str = "Diagnóstico";
        #[error("el celular no contesta")]
        fn good(language: Language, name: &str) -> String {
            log::info!("«{name}» quiere unirse: {}", "se le pregunta");
            let quote = '"';
            let text = say!(language, "No se pudo enviar «{name}»", "Couldn't send “{name}”", name = name);
            let other = language.pick(["sí", "no se sabe"], ["yes", "not known"]);
            both(format!("la tarjeta {name}"), format!("card {name}"))
        }
        fn bad<'a>(language: Language) -> &'a str {
            let short = "es";
            if true { return "no existe el archivo"; }
            let swapped = both("the card", "la tarjeta");
            let raw = r#"¿"seguro"?"#;
            say!(language, "Faltan {}", "{} left", "tres de cinco")
        }
        #[cfg(test)]
        use std::io;
        fn after() { bail!("está apagada") }
        #[cfg(test)]
        mod tests {
            fn inside() { let text = "ya no está"; }
        }
    "###;
    let found = lonely_texts(code);
    let found: Vec<_> = found.iter().map(|it| (it.line, it.function.as_str(), it.text.as_str())).collect();
    assert_eq!(
        found,
        [
            (3, "", "Diagnóstico"),
            (4, "", "el celular no contesta"),
            (14, "bad", "no existe el archivo"),
            (15, "bad", "la tarjeta"),
            (16, "bad", "¿\"seguro\"?"),
            (17, "bad", "tres de cinco"),
            (21, "after", "está apagada"),
        ]
    );
}
