//! Lógica del agente de sesión: conexión, formulario, grabación y reenvíos.
//!
//! No dibuja nada. Quien la use **debe** mostrar un indicador mientras
//! [`Status::recording`] devuelva datos (regla de privacidad de `CLAUDE.md`), y
//! otro mientras [`Status::watched`] o [`Status::controlled`] sean ciertos.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod agent;
mod capture;
mod control;
mod files;
mod link;
mod system;
mod upload;
#[cfg(windows)]
#[path = "windows/input.rs"]
mod windows_input;
#[cfg(windows)]
#[path = "windows/system.rs"]
mod windows_system;

pub use agent::{run, Command, Form, Message, Participant, Recording, Settings, Status};
pub use control::Input;
pub use files::{FileItem, FileState};
pub use system::System;
pub use upload::{Collect, Upload, UploadState};

/// Órdenes sobre este equipo, si están disponibles para este sistema.
#[must_use]
pub fn system_actions() -> Option<std::sync::Arc<dyn System>> {
    #[cfg(windows)]
    return Some(std::sync::Arc::new(windows_system::SystemActions));
    #[cfg(not(windows))]
    None
}

/// Teclado y ratón de este equipo, si hay control remoto para este sistema.
#[must_use]
pub fn system_input() -> Option<std::sync::Arc<dyn Input>> {
    #[cfg(windows)]
    return Some(std::sync::Arc::new(windows_input::SystemInput));
    #[cfg(not(windows))]
    None
}
