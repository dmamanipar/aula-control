//! Lógica del agente de sesión: conexión, formulario, grabación y reenvíos.
//!
//! No dibuja nada. Quien la use **debe** mostrar un indicador mientras
//! [`Status::recording`] devuelva datos (regla de privacidad de `CLAUDE.md`).

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod agent;
mod capture;
mod files;
mod link;
mod upload;

pub use agent::{run, Command, Form, Message, Participant, Recording, Settings, Status};
pub use files::{FileItem, FileState};
pub use upload::{Collect, Upload, UploadState};
