//! Núcleo de Slipcast, compartido por el PC y el celular.
//!
//! Quien lo usa solo necesita [`api`]: crea un [`Endpoint`], le envía
//! [`Command`] y recibe [`Event`].

pub mod api;
pub mod clock;
pub mod endpoint;
pub mod files;
pub mod sending;

// Tarea C1
pub mod cloud;
pub mod crypto;
pub mod identity;
pub(crate) mod pairing;
pub mod stun;
pub mod upnp;

// Tarea C2
pub mod input;
pub mod session;
pub mod sync;
pub mod video;

// Tarea C3
pub(crate) mod net;

pub use api::*;
pub use cloud::erase_cloud;
pub use endpoint::Endpoint;
pub use mirror_proto as proto;
