//! Las claves que pueden firmar una versión nueva.
//!
//! Aquí solo están las públicas, en hexadecimal. Las secretas las crea y las guarda el autor, y
//! `scripts/claves.sh` escribe aquí las otras. Mientras una esté vacía no se le acepta nada; sin ninguna, la app
//! no puede actualizarse.

use crate::notice::Key;

/// La principal y la de repuesto. Un número no se repite nunca: firmar con una jubila a las anteriores.
pub const KEYS: [Key; 2] = [
    Key::new(1, "02b22599b3f2ff3c61e7cf09010019c872c5bdf713c0365d8d86260e0bc802de"),
    Key::new(2, "daf36843c9c2092b3bb049744a13e6d94066feecc2c0510b9ffc6620453a7140"),
];
