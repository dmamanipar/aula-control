//! El servicio en sí: responde al administrador de servicios y vigila las sesiones.

use std::ffi::OsString;
use std::io::{self, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

use super::session::Desktop;
use super::supervisor::Supervisor;

pub const NAME: &str = "AulaControlAgente";
pub const APP: &str = "aula-alumno.exe";
const PERIOD: Duration = Duration::from_secs(2);
const LOG_LIMIT: u64 = 1024 * 1024;

define_windows_service!(entry, main);

pub fn dispatch() -> io::Result<()> {
    service_dispatcher::start(NAME, entry).map_err(io::Error::other)
}

/// Registro junto al programa: un servicio no tiene consola donde avisar.
fn log(message: &str) {
    let Some(path) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("servicio.log"))
    else {
        return;
    };
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!full)
        .truncate(full)
        .open(path);
    if let Ok(mut file) = file {
        let seconds = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |elapsed| elapsed.as_secs());
        let _ = writeln!(file, "{seconds} {message}");
    }
}

fn status(state: ServiceState) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

fn serve() -> windows_service::Result<()> {
    let (stop, stopped) = mpsc::channel();
    let handle = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    handle.set_service_status(status(ServiceState::Running))?;

    let app = std::env::current_exe()
        .map(|exe| exe.with_file_name(APP))
        .unwrap_or_default();
    let mut supervisor = Supervisor::new(Desktop { app });
    log("servicio en marcha");
    let mut last_error = String::new();
    while stopped.recv_timeout(PERIOD) == Err(RecvTimeoutError::Timeout) {
        for error in supervisor.step(Instant::now()) {
            // El mismo fallo repetido se anota una sola vez.
            let text = error.to_string();
            if text != last_error {
                log(&format!("no se pudo abrir el programa del alumno: {text}"));
                last_error = text;
            }
        }
    }
    supervisor.stop();
    log("servicio detenido");
    handle.set_service_status(status(ServiceState::Stopped))
}

fn main(_arguments: Vec<OsString>) {
    if let Err(e) = serve() {
        log(&format!("el servicio falló: {e}"));
    }
}
