//! Lo que Windows enseña de Slipcast a todas las cuentas de este PC. Va dentro de `slipcast-host.exe`, y en Windows solo
//! queda apuntado dónde está: así cada cuenta lo lee en su idioma, y no en el del Windows que se instaló un día. Lo mismo
//! hace Windows con lo suyo.
//!
//! Lo compila también `mirror-host/build.rs`, que lo mete en el programa: aquí no puede hacer falta nada de fuera.

pub struct Shown {
    /// Windows se acuerda de lo que leyó con cada número y no lo vuelve a mirar: si cambia la frase, tiene que cambiar el
    /// número, por uno que no se haya usado nunca.
    pub number: u16,
    /// En español y en inglés.
    pub text: (&'static str, &'static str),
}

/// La descripción del servicio.
pub const SERVICE: Shown = Shown {
    number: 101,
    text: (
        "Mantiene este PC disponible para los celulares unidos a él.",
        "Keeps this PC available to the phones paired with it.",
    ),
};

/// Lo que sale al pasar por encima de los accesos directos.
pub const SHORTCUT: Shown = Shown {
    number: 102,
    text: (
        "Tu PC y tu celular, cada uno en la pantalla del otro",
        "Your PC and your phone, each on the other's screen",
    ),
};

pub const ALL: [Shown; 2] = [SERVICE, SHORTCUT];
