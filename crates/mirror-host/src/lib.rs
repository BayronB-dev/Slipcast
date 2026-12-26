//! Lado Windows de Slipcast.
//!
//! - [`agent`]: corre en la sesión del usuario; captura, codifica e inyecta.
//! - [`ipc`]: tuberías entre procesos.
//! - [`service`]: mantiene la conexión y vigila al agente.
#![cfg(windows)]

pub mod agent;
pub mod ipc;
pub mod journal;
pub mod service;
pub mod win;

#[cfg(test)]
mod language_tests;
