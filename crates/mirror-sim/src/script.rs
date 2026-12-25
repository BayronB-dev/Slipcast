//! Guion de lo que hace el usuario del celular simulado.
//!
//! Una instrucción por línea; lo que sigue a `#` se ignora:
//!
//! ```text
//! esperar 500              milisegundos
//! puntero 0.5 0.25         posición de 0 a 1 en cada eje
//! pulsar izquierdo         en la última posición del puntero
//! soltar izquierdo
//! clic derecho
//! rueda 0 -120             1/120 de muesca
//! bajar 0x1D               pulsa una tecla por su scancode
//! subir 0x1D
//! tecla 0x1C               pulsa y suelta
//! texto hola, ñandú
//! cortar 2000              milisegundos sin red; el guion sigue mientras tanto
//! ```
//!
//! Lo que se pulse se ejecuta de verdad en el PC que esté al otro lado.

use anyhow::{bail, Context, Result};
use mirror_proto::session::{InputEvent, KeyCode, MouseButton, Point};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Pointer(Point),
    Input(Vec<InputEvent>),
    Cut(bool),
}

/// Qué se hace y cuándo, contado desde que conecta.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub at: Duration,
    pub action: Action,
}

/// Lee un guion.
pub fn parse(text: &str) -> Result<Vec<Step>> {
    let mut writer = Writer::default();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if !line.is_empty() {
            writer.add(line).with_context(|| format!("línea {}: «{line}»", number + 1))?;
        }
    }
    writer.steps.sort_by_key(|step| step.at);
    Ok(writer.steps)
}

#[derive(Default)]
struct Writer {
    now: Duration,
    pos: Point,
    steps: Vec<Step>,
}

impl Writer {
    fn push(&mut self, action: Action) {
        self.steps.push(Step { at: self.now, action });
    }

    fn add(&mut self, line: &str) -> Result<()> {
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let mut rest = rest.trim();
        if word == "texto" {
            self.push(Action::Input(vec![InputEvent::Text(rest.to_owned())]));
            return Ok(());
        }
        let mut next = || {
            let (value, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            rest = tail.trim();
            value
        };
        match word {
            "esperar" => self.now += Duration::from_millis(next().parse()?),
            "puntero" => {
                self.pos = Point { x: position(next())?, y: position(next())? };
                self.push(Action::Pointer(self.pos));
            }
            "pulsar" | "soltar" | "clic" => {
                let button = button(next())?;
                let pos = self.pos;
                let event = |down| InputEvent::Button { button, down, pos };
                self.push(Action::Input(pair(word, "pulsar", "soltar", event)));
            }
            "bajar" | "subir" | "tecla" => {
                let code = key(next())?;
                let event = |down| InputEvent::Key { code, down };
                self.push(Action::Input(pair(word, "bajar", "subir", event)));
            }
            "rueda" => {
                let (dx, dy) = (next().parse()?, next().parse()?);
                self.push(Action::Input(vec![InputEvent::Wheel { dx, dy }]));
            }
            "cortar" => {
                let time = Duration::from_millis(next().parse()?);
                self.push(Action::Cut(true));
                self.steps.push(Step { at: self.now + time, action: Action::Cut(false) });
            }
            _ => bail!("no se conoce esa instrucción"),
        }
        if !rest.is_empty() {
            bail!("sobra «{rest}»");
        }
        Ok(())
    }
}

/// Solo pulsar, solo soltar, o las dos cosas.
fn pair(word: &str, down: &str, up: &str, event: impl Fn(bool) -> InputEvent) -> Vec<InputEvent> {
    [true, false].into_iter().filter(|d| word != if *d { up } else { down }).map(event).collect()
}

fn position(text: &str) -> Result<u16> {
    let value: f64 = text.parse()?;
    if !(0.0..=1.0).contains(&value) {
        bail!("la posición va de 0 a 1");
    }
    Ok((value * 65_535.0).round() as u16)
}

fn button(text: &str) -> Result<MouseButton> {
    Ok(match text {
        "izquierdo" => MouseButton::Left,
        "derecho" => MouseButton::Right,
        "central" => MouseButton::Middle,
        "atras" => MouseButton::Back,
        "adelante" => MouseButton::Forward,
        _ => bail!("botón desconocido"),
    })
}

fn key(text: &str) -> Result<KeyCode> {
    let hex = text.strip_prefix("0x").context("el scancode va en hexadecimal, por ejemplo 0x1C")?;
    Ok(KeyCode(u16::from_str_radix(hex, 16)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_guion_se_convierte_en_pasos() {
        let steps = parse(
            "# prueba\nesperar 100\npuntero 0 1\nclic izquierdo # doble no\n\nesperar 50\nbajar 0x1D\n\
             cortar 1000\nesperar 10\ntexto  hola, ñandú \nrueda 0 -120\nsubir 0x1D",
        )
        .unwrap();
        let pos = Point { x: 0, y: 65_535 };
        let at = Duration::from_millis;
        let button = |down| InputEvent::Button { button: MouseButton::Left, down, pos };
        let key = |down| InputEvent::Key { code: KeyCode(0x1D), down };
        let expected = [
            (100, Action::Pointer(pos)),
            (100, Action::Input(vec![button(true), button(false)])),
            (150, Action::Input(vec![key(true)])),
            (150, Action::Cut(true)),
            (160, Action::Input(vec![InputEvent::Text("hola, ñandú".into())])),
            (160, Action::Input(vec![InputEvent::Wheel { dx: 0, dy: -120 }])),
            (160, Action::Input(vec![key(false)])),
            (1_150, Action::Cut(false)),
        ];
        assert_eq!(steps, expected.map(|(ms, action)| Step { at: at(ms), action }));
    }

    #[test]
    fn los_errores_dicen_en_que_linea() {
        for bad in ["saltar", "esperar", "puntero 0.5", "puntero 2 0", "clic rojo", "tecla 28", "rueda 1 2 3"]
        {
            let error = parse(&format!("esperar 1\n{bad}")).unwrap_err();
            assert!(format!("{error:#}").contains("línea 2"), "{bad}: {error:#}");
        }
    }
}
