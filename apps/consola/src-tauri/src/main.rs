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
use aula_protocolo::v1::{self, input_event::Event, pointer_button::Button, power_action::Action};
use aula_seguridad::Identity;
use aula_servidor::deliveries::DeliveryRequest;
use aula_servidor::files::Delivery;
use aula_servidor::net::{CommandError, Hub};
use aula_servidor::sessions::SessionParams;
use aula_servidor::Server;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::{Manager, WindowEvent};
use tauri_plugin_dialog::DialogExt;

const ACTOR: &str = "docente";
const DEFAULT_ADDRESS: &str = "0.0.0.0:9500";
const JPEG_QUALITY: i64 = 70;
const MINUTE_MS: f64 = 60_000.0;
/// Margen para guardar el trabajo y para cancelar una orden de energía.
const POWER_DELAY_S: u32 = 30;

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
    locked: bool,
    delivered: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    port: u16,
    hosts: Vec<HostView>,
    files: Vec<FileView>,
}

#[derive(Serialize)]
struct FileView {
    id: String,
    name: String,
    size: u64,
    delivered: usize,
    failed: usize,
    total: usize,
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
    let files = app
        .hub
        .files()
        .await
        .into_iter()
        .map(|f| {
            let count = |wanted| f.hosts.values().filter(|d| **d == wanted).count();
            FileView {
                delivered: count(Delivery::Delivered),
                failed: count(Delivery::Failed),
                total: f.hosts.len(),
                id: f.info.id,
                name: f.info.name,
                size: f.info.size,
            }
        })
        .collect();
    Ok(Overview {
        port: app.port,
        files,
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
                    locked: h.locked,
                    delivered: h.delivered,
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

/// `text: None` desbloquea.
#[tauri::command]
async fn set_lock(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    text: Option<String>,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.set_lock(&host, text.as_deref()).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn send_message(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    text: String,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.send_message(&host, &text).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

/// `action`: `reboot`, `shutdown`, `logoff` o `cancel`.
#[tauri::command]
async fn power(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    action: String,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let action = match action.as_str() {
        "reboot" => Action::Reboot,
        "shutdown" => Action::Shutdown,
        "logoff" => Action::Logoff,
        "cancel" => Action::Unspecified,
        _ => return Err("orden desconocida".to_owned()),
    };
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.power(&host, action, POWER_DELAY_S).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn wake(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.wake(&host).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

#[tauri::command]
async fn open_url(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    url: String,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.open_url(&host, &url).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

/// Nombres de la lista del aula.
#[tauri::command]
fn programs(shared: tauri::State<'_, Shared>) -> Result<Vec<String>, String> {
    let list = running(&shared)?
        .hub
        .programs()
        .map_err(|e| e.to_string())?;
    Ok(list.into_iter().map(|p| p.name).collect())
}

#[tauri::command]
async fn launch(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    name: String,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        let result = app.hub.launch(&host, &name).await;
        out.push(outcome(host, result));
    }
    Ok(out)
}

/// Miniatura lista para mostrar.
#[derive(Serialize)]
struct Tile {
    host: String,
    image: Option<String>,
}

/// Cada llamada pide una imagen nueva: se repite mientras el docente mira.
#[tauri::command]
async fn view(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    max_width: u32,
) -> Result<Vec<Tile>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        // Un equipo que se acaba de desconectar queda sin imagen.
        let image = app
            .hub
            .view(&host, max_width)
            .await
            .ok()
            .flatten()
            .map(|t| {
                let data = base64::engine::general_purpose::STANDARD.encode(t.jpeg);
                format!("data:image/jpeg;base64,{data}")
            });
        out.push(Tile { host, image });
    }
    Ok(out)
}

/// Ratón o teclado del docente, tal como lo envía la ventana.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum RemoteEvent {
    Move {
        x: f32,
        y: f32,
    },
    Button {
        button: String,
        pressed: bool,
        x: f32,
        y: f32,
    },
    Wheel {
        dx: i32,
        dy: i32,
    },
    Key {
        usage: u32,
        text: String,
        pressed: bool,
    },
}

impl RemoteEvent {
    fn into_message(self) -> Event {
        match self {
            Self::Move { x, y } => Event::Move(v1::PointerMove { x, y }),
            Self::Button {
                button,
                pressed,
                x,
                y,
            } => {
                let button = match button.as_str() {
                    "left" => Button::Left,
                    "middle" => Button::Middle,
                    "right" => Button::Right,
                    _ => Button::Unspecified,
                };
                Event::Button(v1::PointerButton {
                    button: button.into(),
                    pressed,
                    x,
                    y,
                })
            }
            Self::Wheel { dx, dy } => Event::Wheel(v1::Wheel { dx, dy }),
            Self::Key {
                usage,
                text,
                pressed,
            } => Event::Key(v1::Key {
                usb_hid_usage: usage,
                text,
                pressed,
                ctrl_alt_del: false,
            }),
        }
    }
}

#[tauri::command]
async fn control(
    shared: tauri::State<'_, Shared>,
    host: String,
    events: Vec<RemoteEvent>,
) -> Result<(), String> {
    let app = running(&shared)?;
    let events = events.into_iter().map(RemoteEvent::into_message).collect();
    app.hub
        .input(&host, events)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn request_delivery(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    instructions: String,
    extensions: String,
    max_megabytes: u64,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let request = DeliveryRequest {
        instructions,
        extensions: extensions
            .split([',', ' ', ';'])
            .map(str::to_owned)
            .collect(),
        max_total_bytes: max_megabytes.saturating_mul(1024 * 1024),
    };
    let missing = app
        .hub
        .request_delivery(&hosts, request)
        .await
        .map_err(|e| e.to_string())?;
    Ok(hosts
        .into_iter()
        .map(|host| Outcome {
            error: missing
                .contains(&host)
                .then(|| "no está conectado".to_owned()),
            host,
        })
        .collect())
}

#[tauri::command]
async fn close_delivery(
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
) -> Result<Vec<Outcome>, String> {
    let app = running(&shared)?;
    let mut out = Vec::with_capacity(hosts.len());
    for host in hosts {
        app.hub.close_delivery(&host).await;
        out.push(Outcome { host, error: None });
    }
    Ok(out)
}

#[tauri::command]
fn open_deliveries(shared: tauri::State<'_, Shared>) -> Result<(), String> {
    let folder = running(&shared)?.server.data_dir().join("entregas");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    open_folder(&folder)
}

/// El docente elige el archivo en el diálogo del sistema. `None` si lo cancela.
/// `path` solo se admite en compilaciones de depuración, para las pruebas.
#[tauri::command]
async fn send_file(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    hosts: Vec<String>,
    path: Option<PathBuf>,
) -> Result<Option<Vec<Outcome>>, String> {
    let running = running(&shared)?;
    let chosen = match path.filter(|_| cfg!(debug_assertions)) {
        Some(path) => Some(path),
        None => app
            .dialog()
            .file()
            .set_title("Archivo para los alumnos")
            .blocking_pick_file()
            .map(|f| f.into_path().map_err(|e| e.to_string()))
            .transpose()?,
    };
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let (_, missing) = running
        .hub
        .offer_file(&hosts, &chosen)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(
        hosts
            .into_iter()
            .map(|host| Outcome {
                error: missing
                    .contains(&host)
                    .then(|| "no está conectado".to_owned()),
                host,
            })
            .collect(),
    ))
}

#[tauri::command]
fn open_recordings(shared: tauri::State<'_, Shared>) -> Result<(), String> {
    open_folder(&running(&shared)?.recordings)
}

fn open_folder(folder: &std::path::Path) -> Result<(), String> {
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
        .plugin(tauri_plugin_dialog::init())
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
            send_file,
            set_lock,
            view,
            control,
            request_delivery,
            close_delivery,
            open_deliveries,
            send_message,
            power,
            wake,
            open_url,
            programs,
            launch,
            open_recordings
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("no se pudo abrir la consola: {e}");
    }
}
