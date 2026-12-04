//! Consola del docente. Dueño: `consola-ui`.
//!
//! Por ahora el servidor de aula corre **dentro** de esta aplicación (ADR-0002 pide
//! un servicio aparte con API; pendiente). Por eso, con sesiones en curso, cerrar la
//! ventana solo la minimiza.
//!
//! `aula-consola [carpeta-datos] [carpeta-pki-del-servidor] [ip:puerto]`. Sin
//! argumentos usa `datos/` y `pki/servidor/` junto al ejecutable.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use aula_protocolo::quic;
use aula_seguridad::Identity;
use aula_servidor::net::{CommandError, Hub};
use aula_servidor::sessions::SessionParams;
use aula_servidor::Server;
use serde::Serialize;
use tauri::{Manager, WindowEvent};

const ACTOR: &str = "docente";
const DEFAULT_ADDRESS: &str = "0.0.0.0:9500";
const JPEG_QUALITY: i64 = 70;
const MINUTE_MS: f64 = 60_000.0;

struct Running {
    hub: Arc<Hub>,
    server: Arc<Server>,
    recordings: PathBuf,
    port: u16,
}

/// El motivo del fallo de arranque se muestra en la ventana.
struct Shared(Result<Running, String>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostView {
    host: String,
    connected: bool,
    pending_form: bool,
    code: Option<String>,
    full_name: Option<String>,
    remaining_ms: Option<i64>,
    captures: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    port: u16,
    hosts: Vec<HostView>,
}

/// Resultado de una orden aplicada a un equipo.
#[derive(Serialize)]
struct Outcome {
    host: String,
    error: Option<String>,
}

fn running<'a>(shared: &'a tauri::State<'_, Shared>) -> Result<&'a Running, String> {
    shared.inner().0.as_ref().map_err(Clone::clone)
}

#[tauri::command]
async fn overview(shared: tauri::State<'_, Shared>) -> Result<Overview, String> {
    let app = running(&shared)?;
    let hosts = app.hub.hosts().await.map_err(|e| e.to_string())?;
    Ok(Overview {
        port: app.port,
        hosts: hosts
            .into_iter()
            .map(|h| {
                let (code, full_name) = h.participant.map(|p| (p.code, p.full_name)).unzip();
                HostView {
                    host: h.host,
                    connected: h.connected,
                    pending_form: h.pending_form,
                    code,
                    full_name,
                    remaining_ms: h.remaining_ms,
                    captures: h.captures,
                }
            })
            .collect(),
    })
}

fn outcome<T>(host: String, result: Result<T, CommandError>) -> Outcome {
    Outcome {
        host,
        error: result.err().map(|e| e.to_string()),
    }
}

fn minutes_to_ms(minutes: f64) -> Result<i64, String> {
    if minutes.is_finite() && (0.1..=1440.0).contains(&minutes) {
        Ok((minutes * MINUTE_MS) as i64)
    } else {
        Err("Indique los minutos (entre 0,1 y 1440).".to_owned())
    }
}

// Cada orden se aplica equipo por equipo: el fallo de uno no detiene a los demás.

#[tauri::command]
async fn request_form(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.request_registration(&host).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn start_sessions(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    minutes: f64,
    interval_seconds: i64,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    if !(1..=3600).contains(&interval_seconds) {
        return Err("El intervalo debe estar entre 1 y 3600 segundos.".to_owned());
    }
    let params = SessionParams {
        duration_ms: minutes_to_ms(minutes)?,
        capture_interval_ms: interval_seconds * 1_000,
        jpeg_quality: JPEG_QUALITY,
    };
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.start_session(&host, params, ACTOR).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn extend_sessions(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    minutes: f64,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let extra = minutes_to_ms(minutes)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.extend(&host, extra, ACTOR).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn stop_sessions(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.stop(&host, ACTOR).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
fn open_recordings(shared: tauri::State<'_, Shared>) -> Result<(), String> {
    let folder = &running(&shared)?.recordings;
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("no se pudo abrir {}: {e}", folder.display()))
}

async fn start() -> Result<Running, String> {
    let mut args = std::env::args().skip(1);
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default();
    let data = args
        .next()
        .map_or_else(|| beside.join("datos"), PathBuf::from);
    let pki = args
        .next()
        .map_or_else(|| beside.join("pki").join("servidor"), PathBuf::from);
    let address: SocketAddr = args
        .next()
        .as_deref()
        .unwrap_or(DEFAULT_ADDRESS)
        .parse()
        .map_err(|_| "la dirección debe ser ip:puerto".to_owned())?;

    let tls = Identity::load(&pki)
        .and_then(|i| i.server_tls())
        .map_err(|e| format!("certificados del servidor ({}): {e}", pki.display()))?;
    std::fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
    // El puerto primero: si hay otro servidor abierto no se toca la base de datos.
    let endpoint = quic::server_endpoint(tls, address).map_err(|e| {
        format!("no se pudo usar el puerto {address} (¿hay otro servidor abierto?): {e}")
    })?;
    let port = endpoint.local_addr().map_err(|e| e.to_string())?.port();
    let server = Arc::new(Server::open(&data).await.map_err(|e| e.to_string())?);
    let hub = Hub::new(server.clone(), "aula-consola".to_owned(), String::new());
    tauri::async_runtime::spawn(hub.clone().serve(endpoint));
    Ok(Running {
        hub,
        server,
        recordings: data.join("grabaciones"),
        port,
    })
}

fn has_live_sessions(shared: &Shared) -> bool {
    shared.0.as_ref().is_ok_and(|app| {
        tauri::async_runtime::block_on(app.server.live_sessions())
            .map_or(true, |sessions| !sessions.is_empty())
    })
}

fn main() {
    let result = tauri::Builder::default()
        .setup(|app| {
            // `quinn` necesita estar dentro del entorno asíncrono al crear el puerto.
            let started = tauri::async_runtime::block_on(start());
            app.manage(Shared(started));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if has_live_sessions(&window.state::<Shared>()) {
                    api.prevent_close();
                    let _ = window.minimize();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            request_form,
            start_sessions,
            extend_sessions,
            stop_sessions,
            open_recordings
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("no se pudo abrir la consola: {e}");
    }
}
