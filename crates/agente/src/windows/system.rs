//! Apagado y apertura de programas en Windows, con las herramientas del sistema.
//! Se ejecuta con los permisos del alumno.

use std::io;
use std::path::PathBuf;
use std::process::Command;

use aula_protocolo::v1::power_action::Action;

use crate::system::System;

#[derive(Debug)]
pub struct SystemActions;

/// Ruta completa: así no se ejecuta un programa del mismo nombre puesto en otra parte.
fn system32(file: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(file)
}

impl System for SystemActions {
    fn power(&self, action: Action) -> io::Result<()> {
        let arguments: &[&str] = match action {
            Action::Reboot => &["/r", "/t", "0"],
            Action::Shutdown => &["/s", "/t", "0"],
            Action::Logoff => &["/l"],
            Action::Unspecified => return Ok(()),
        };
        Command::new(system32("shutdown.exe"))
            .args(arguments)
            .spawn()
            .map(drop)
    }

    fn launch(&self, program: &str) -> io::Result<()> {
        Command::new(program).spawn().map(drop)
    }

    fn open_url(&self, url: &str) -> io::Result<()> {
        // Sin pasar por `cmd`: la dirección no se interpreta.
        Command::new(system32("rundll32.exe"))
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .spawn()
            .map(drop)
    }
}
