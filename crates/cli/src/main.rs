//! Herramienta de administración `aula`. Dueño: `servidor-sesiones`.

use std::path::Path;

use std::process::ExitCode;

use aula_seguridad::{Ca, PkiError};
use aula_servidor::{evidence, keys};

const USAGE: &str = "uso:
  aula evidencias verificar <carpeta> --clave <clave_servidor.pub>
  aula pki crear <carpeta-pki>            CA del aula y certificado del servidor
  aula pki alta <carpeta-pki> <equipo>    certificado de un equipo";

fn create_pki(dir: &Path) -> Result<(), PkiError> {
    let ca = Ca::create(dir)?;
    ca.issue_server()?.save(&dir.join("servidor"))
}

fn enroll(dir: &Path, host: &str) -> Result<(), PkiError> {
    aula_seguridad::check_host_name(host)?;
    let target = dir.join("equipos").join(host);
    Ca::load(dir)?.issue_agent(host)?.save(&target)?;
    println!("Copie al equipo, por un medio seguro: {}", target.display());
    Ok(())
}

fn report_pki(result: Result<(), PkiError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn verify(folder: &str, key: &str) -> std::io::Result<bool> {
    let key = keys::read_public(Path::new(key))?;
    let report = evidence::verify(Path::new(folder), &key)?;
    println!(
        "capturas: {}  huecos: {}  diferidas: {}",
        report.captures, report.gaps, report.deferred
    );
    for problem in &report.problems {
        println!("PROBLEMA: {problem}");
    }
    Ok(report.problems.is_empty())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (folder, key) = match args[..] {
        ["evidencias", "verificar", folder, "--clave", key] => (folder, key),
        ["pki", "crear", dir] => return report_pki(create_pki(Path::new(dir))),
        ["pki", "alta", dir, host] => return report_pki(enroll(Path::new(dir), host)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match verify(folder, key) {
        Ok(true) => {
            println!("Evidencia íntegra.");
            ExitCode::SUCCESS
        }
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("no se pudo verificar: {e}");
            ExitCode::from(2)
        }
    }
}
