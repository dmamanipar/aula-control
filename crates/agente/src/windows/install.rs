//! Instalación y desinstalación del servicio. Se ejecutan como administrador.
//!
//! El programa se copia a `Archivos de programa`, donde un alumno sin privilegios no
//! puede cambiarlo, y el servicio apunta a esa copia.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl,
    ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState,
    ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use super::service::{APP, NAME};

const AGENT: &str = "aula-agente.exe";
/// Lo que se copia, relativo a la carpeta del paquete.
const FILES: [&str; 6] = [
    AGENT,
    APP,
    "servidor.txt",
    "equipo/ca.pem",
    "equipo/cert.pem",
    "equipo/key.pem",
];

fn manager(access: ServiceManagerAccess) -> io::Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
        .map_err(|_| io::Error::other("hace falta una consola abierta como administrador"))
}

fn access() -> ServiceAccess {
    ServiceAccess::QUERY_STATUS
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::DELETE
}

fn target() -> io::Result<PathBuf> {
    std::env::var_os("ProgramFiles")
        .map(|root| PathBuf::from(root).join("Aula Control"))
        .ok_or_else(|| io::Error::other("no se encontró la carpeta Archivos de programa"))
}

fn text(error: windows_service::Error) -> io::Error {
    match error {
        windows_service::Error::Winapi(inner) => inner,
        other => io::Error::other(other),
    }
}

/// Detiene el servicio y espera a que termine.
fn stop(service: &Service) -> io::Result<()> {
    if service.query_status().map_err(text)?.current_state == ServiceState::Stopped {
        return Ok(());
    }
    // Puede estar ya deteniéndose: se comprueba abajo.
    let _ = service.stop();
    for _ in 0..60 {
        if service.query_status().map_err(text)?.current_state == ServiceState::Stopped {
            return Ok(());
        }
        sleep(Duration::from_millis(250));
    }
    Err(io::Error::other("el servicio no se detuvo"))
}

/// Un programa que acaba de cerrarse tarda un momento en soltar su archivo.
fn retry<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..20 {
        if let Ok(value) = action() {
            return Ok(value);
        }
        sleep(Duration::from_millis(250));
    }
    action()
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    for file in FILES {
        let destination = to.join(file);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        retry(|| std::fs::copy(from.join(file), &destination))
            .map_err(|e| io::Error::other(format!("no se pudo copiar {file}: {e}")))?;
    }
    Ok(())
}

pub fn install() -> io::Result<PathBuf> {
    let source = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    if let Some(missing) = FILES.iter().find(|f| !source.join(f).is_file()) {
        return Err(io::Error::other(format!(
            "falta {missing} en {}",
            source.display()
        )));
    }
    let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let existing = manager.open_service(NAME, access()).ok();
    if let Some(service) = &existing {
        stop(service)?;
    }

    let folder = target()?;
    if source != folder {
        copy(&source, &folder)?;
    }

    let info = ServiceInfo {
        name: OsString::from(NAME),
        display_name: OsString::from("Aula Control · Agente"),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: folder.join(AGENT),
        launch_arguments: vec![OsString::from("servicio")],
        dependencies: Vec::new(),
        account_name: None, // LocalSystem
        account_password: None,
    };
    let service = match existing {
        Some(service) => {
            service.change_config(&info).map_err(text)?;
            service
        }
        None => manager.create_service(&info, access()).map_err(text)?,
    };
    service
        .set_description("Mantiene abierto el programa de Aula Control para el alumno.")
        .map_err(text)?;
    // Si el propio servicio se cae, Windows lo vuelve a arrancar.
    let restart = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(5),
    };
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(3600)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![restart.clone(), restart.clone(), restart]),
        })
        .map_err(text)?;
    service.start::<&OsStr>(&[]).map_err(text)?;
    Ok(folder)
}

pub fn uninstall() -> io::Result<()> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(NAME, access()).map_err(|_| {
        io::Error::other("el servicio no está instalado o la consola no es de administrador")
    })?;
    stop(&service)?;
    service.delete().map_err(text)?;

    let folder = target()?;
    let running = std::env::current_exe()?;
    // Solo se borra lo que puso la instalación.
    for file in FILES.iter().chain(["servicio.log"].iter()) {
        let path = folder.join(file);
        if path == running || !path.exists() {
            continue;
        }
        retry(|| std::fs::remove_file(&path))
            .map_err(|e| io::Error::other(format!("no se pudo borrar {file}: {e}")))?;
    }
    // Solo si quedaron vacías.
    let _ = std::fs::remove_dir(folder.join("equipo"));
    let _ = std::fs::remove_dir(&folder);
    Ok(())
}
