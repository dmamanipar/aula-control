//! Servidor de aula: registro, sesiones con reloj autoritativo y evidencias.
//! Dueño: `servidor-sesiones`. Comportamiento de referencia: `prototipo-python/servidor/nucleo.py`.
//!
//! El motor (`sessions`) no conoce la red. `net` identifica cada equipo (`host`)
//! por su certificado TLS, nunca por lo que el agente declare.

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod actions;
pub mod deliveries;
pub mod evidence;
pub mod files;
pub mod keys;
pub mod net;
pub mod registration;
pub mod sessions;

pub use sessions::{Server, ServerError, Session};

/// Hora actual del servidor en milisegundos Unix.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
