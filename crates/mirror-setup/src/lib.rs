//! Instala, actualiza y desinstala Slipcast en Windows.
//!
//! - [`setup`]: instalar y quitar. Dan los pasos en orden y los deshacen si algo falla.
//! - [`change`]: cambiar de versión sin nadie delante, y volver a la anterior si hace falta.
//! - [`system`]: lo que todo eso necesita de Windows.
//! - [`Windows`]: el de verdad.
//! - [`names`]: servicio, carpetas y argumentos.
//! - [`shown`]: lo que Windows enseña de Slipcast a todas las cuentas.
//! - [`package`]: los archivos que lleva dentro el instalador, y lo que se descarga.
//! - [`commands`]: las órdenes de `slipcast-host.exe` con las que una versión pone otra.
//!
//! De dónde sale una versión nueva: [`notice`] es el aviso firmado, [`keys`], quién puede firmarlo y [`fetch`],
//! la descarga. Lo que el servicio y el programa que hace el cambio se cuentan va en [`state`], que entienden
//! todas las versiones, y en [`life`], que es de una sola.
//!
//! Lo que le toca al servicio instalado, y nunca al de la consola de desarrollo, que cambiaría el Slipcast de este
//! PC:
//!
//! 1. Al arrancar, antes que nada, [`change::started`]. Desde ahí [`state::State`] lo lleva él, y lo guarda cada
//!    vez que lo cambia.
//! 2. Si `change.trial`, contar cómo está con [`life::Life::tell`] en [`names::Paths::life`], y otra vez cada
//!    vez que cambie, hasta que termine bien el punto 3.
//! 3. A los pocos segundos, en un hilo aparte, [`change::tidy`], y repetirlo mientras conteste
//!    [`setup::SetupError::Busy`]. Lo mismo cuando termina un programa que él lanzó para cambiarlo.
//! 4. Devolver la bandeja a las sesiones de `reopen` que sigan ahí, y vaciarla.
//! 5. Si `change.failed`, porque lo dijo `tidy` o porque su agente se cierra solo una y otra vez, lanzar
//!    [`names::Paths::previous_host`] con [`names::GO_BACK_ARG`].
//! 6. Sumar `change.minutes` y, a los [`state::TRIAL_MINUTES`], [`change::settle`].
//! 7. Para dejar su sitio a otra: bajarla a [`names::Paths::download`], [`prepare::prepare`], copiar sus datos en
//!    [`names::Paths::kept_data`], anotar `change` con `trial` en falso y lanzar el encargo. El que lance aquí o
//!    en el punto 5 tiene que sobrevivirle.
#![cfg(windows)]

pub mod commands;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod fetch;
pub mod keys;
pub mod life;
pub mod names;
pub mod notice;
pub mod package;
pub mod prepare;
pub mod setup;
pub mod shown;
pub mod state;
pub mod system;
pub mod version;
pub mod windows;

pub use setup::{change, install, next_action, status, uninstall};
pub use windows::Windows;
