//! Órdenes sobre el equipo (F-009, F-011): abrir cosas y apagar.

use std::fmt;
use std::io;

use aula_protocolo::v1::power_action::Action;

/// Plazo mínimo y máximo entre el aviso al alumno y la ejecución, en segundos.
pub(crate) const MIN_DELAY_S: u32 = 10;
pub(crate) const MAX_DELAY_S: u32 = 600;

/// El sistema operativo del equipo. Ninguna función debe bloquear.
pub trait System: fmt::Debug + Send + Sync {
    fn power(&self, action: Action) -> io::Result<()>;
    /// `program` ya viene validado con `names::program`.
    fn launch(&self, program: &str) -> io::Result<()>;
    /// `url` ya viene validada con `names::web_url`.
    fn open_url(&self, url: &str) -> io::Result<()>;
}

/// Lo que lee el alumno antes de que se cumpla la orden.
pub(crate) fn warning(action: Action, delay_s: u32, notice: &str) -> String {
    let what = match action {
        Action::Reboot => "El equipo se reiniciará",
        Action::Shutdown => "El equipo se apagará",
        Action::Logoff => "Se cerrará su sesión de Windows",
        Action::Unspecified => return "Se canceló la orden del docente.".to_owned(),
    };
    let mut text = format!("{what} en {delay_s} segundos. Guarde su trabajo.");
    if !notice.is_empty() {
        text.push(' ');
        text.push_str(notice);
    }
    text
}
