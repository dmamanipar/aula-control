//! Tipos del contrato `proto/aula/v1`, framing y canales QUIC.
//! Dueño: `seguridad-acceso`.

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod framing;
pub mod names;
pub mod quic;

/// Tipos generados desde `proto/aula/v1/aula.proto`.
#[allow(missing_debug_implementations)]
pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/aula.v1.rs"));
}

pub use framing::{encode, Channel, Decoder, FrameError};

/// Versión del contrato que implementa este crate.
pub const VERSION_CONTRATO: &str = "aula.v1";
