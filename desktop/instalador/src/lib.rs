//! El instalador de Slipcast: un solo ejecutable que hace dos papeles.
//!
//! - [`window`]: sin argumentos, muestra la ventana. Nunca corre como administrador. Antes mira si algo lo
//!   impide ([`obstacle`]).
//! - [`worker`]: con `--instalar` o `--desinstalar`, hace el trabajo sin ventana. La ventana lo abre
//!   como administrador, y este le cuenta cómo va por una tubería ([`channel`]).
//!
//! La ventana elige el idioma y se lo dice a quien hace el trabajo: con permisos puede correr con otra cuenta, y ahí
//! no se sabe cuál es el de la persona.
#![cfg(windows)]

pub mod channel;
pub mod launch;
pub mod obstacle;
pub mod window;
pub mod worker;

/// Lo que se instala. Va dentro del ejecutable, y no a su lado, porque Windows impide cambiar un
/// ejecutable en marcha: nadie puede sustituirlo entre que el usuario da permiso y se usa.
pub static PACKAGE: &[u8] = include_bytes!(env!("MIRROR_PAQUETE"));
