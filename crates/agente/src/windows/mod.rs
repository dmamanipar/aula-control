//! Servicio de Windows de Aula Control (F-002). Dueño: agente-windows.
//!
//! El servicio corre como `LocalSystem` y mantiene abierta la aplicación del alumno
//! en cada sesión de usuario, con los permisos de ese usuario.

mod install;
mod service;
mod session;
mod supervisor;

use std::process::ExitCode;

const USAGE: &str = "aula-agente (Windows)

  aula-agente instalar      instala el servicio desde esta carpeta (como administrador)
  aula-agente desinstalar   detiene y quita el servicio (como administrador)

La carpeta debe contener aula-agente.exe, aula-alumno.exe, servidor.txt y equipo\\.";

/// Punto de entrada específico de la plataforma.
pub fn ejecutar() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("instalar") => install::install().map(|folder| {
            println!(
                "Servicio instalado y en marcha. Programa en {}",
                folder.display()
            );
        }),
        Some("desinstalar") => install::uninstall().map(|()| {
            println!("Servicio desinstalado.");
        }),
        // Solo lo usa el administrador de servicios de Windows.
        Some("servicio") => service::dispatch(),
        _ => {
            println!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
