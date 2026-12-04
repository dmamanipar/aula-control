//! Ventana del alumno. Dueño: `consola-ui`.
//!
//! La ventana cambia según lo que ordene el servidor: espera, formulario a pantalla
//! completa o barra de grabación. Esto se decide aquí y no en la parte web.
//!
//! Límite: un alumno puede terminar el proceso desde el administrador de tareas.
//! Impedirlo corresponde al servicio del sistema (F-002).
//!
//! `aula-alumno [carpeta-del-equipo] [ip:puerto]`. Sin argumentos usa `equipo/` y
//! `servidor.txt` junto al ejecutable.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use aula_agente::{Command, Settings, Status};
use aula_seguridad::Identity;
use serde::Serialize;
use tauri::{LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
use tokio::sync::{mpsc, watch};

struct Shared {
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<Status>,
    error: Option<String>,
}

#[derive(Serialize)]
struct FormView {
    error: String,
    sending: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParticipantView {
    code: String,
    full_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    error: Option<String>,
    connected: bool,
    form: Option<FormView>,
    participant: Option<ParticipantView>,
    remaining_ms: Option<u64>,
}

#[tauri::command]
fn get_status(shared: tauri::State<'_, Shared>) -> View {
    let status = shared.status.borrow().clone();
    View {
        error: shared.error.clone(),
        connected: status.connected,
        form: status.form.map(|f| FormView {
            error: f.error,
            sending: f.sending,
        }),
        participant: status.participant.map(|p| ParticipantView {
            code: p.code,
            full_name: p.full_name,
        }),
        remaining_ms: status.recording.map(|r| {
            let left = r
                .ends_at
                .saturating_duration_since(tokio::time::Instant::now());
            u64::try_from(left.as_millis()).unwrap_or(u64::MAX)
        }),
    }
}

#[tauri::command]
fn submit(shared: tauri::State<'_, Shared>, code: String, full_name: String) {
    // Si la cola está llena ya hay un envío en curso.
    let _ = shared
        .commands
        .try_send(Command::Submit { code, full_name });
}

/// Solo en compilaciones de depuración: ventana normal que se puede cerrar.
fn test_mode() -> bool {
    cfg!(debug_assertions) && std::env::var_os("AULA_PRUEBA").is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Idle,
    Form,
    Recording,
}

fn mode_of(status: &Status) -> Mode {
    if status.form.is_some() {
        Mode::Form
    } else if status.recording.is_some() {
        Mode::Recording
    } else {
        Mode::Idle
    }
}

fn apply(window: &WebviewWindow, mode: Mode) -> tauri::Result<()> {
    let locked = !test_mode();
    window.set_fullscreen(false)?;
    window.set_decorations(mode != Mode::Recording)?;
    window.set_closable(mode == Mode::Idle || !locked)?;
    window.set_minimizable(mode == Mode::Idle || !locked)?;
    window.set_always_on_top(mode != Mode::Idle && locked)?;
    match mode {
        Mode::Idle => {
            window.set_size(LogicalSize::new(440.0, 240.0))?;
            window.center()?;
        }
        Mode::Form => {
            window.unminimize()?;
            window.set_size(LogicalSize::new(640.0, 520.0))?;
            window.center()?;
            window.set_fullscreen(locked)?;
            window.set_focus()?;
        }
        Mode::Recording => {
            window.unminimize()?;
            window.set_size(LogicalSize::new(620.0, 56.0))?;
            if let Some(monitor) = window.current_monitor()? {
                let width = window.outer_size()?.width;
                let x = monitor.position().x
                    + i32::try_from(monitor.size().width.saturating_sub(width) / 2).unwrap_or(0);
                window.set_position(PhysicalPosition::new(x, monitor.position().y))?;
            }
        }
    }
    window.show()
}

/// Impide ocultar el formulario o el indicador de grabación (C1, C11).
fn insist(window: &WebviewWindow, mode: Mode) -> tauri::Result<()> {
    if mode == Mode::Idle || test_mode() {
        return Ok(());
    }
    if window.is_minimized()? || !window.is_visible()? {
        window.unminimize()?;
        window.show()?;
    }
    window.set_always_on_top(true)?;
    if mode == Mode::Form {
        window.set_focus()?;
    }
    Ok(())
}

async fn supervise(window: WebviewWindow, status: watch::Receiver<Status>) {
    let mut current = Mode::Idle;
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tick.tick().await;
        let wanted = mode_of(&status.borrow());
        let result = if wanted == current {
            insist(&window, current)
        } else {
            current = wanted;
            apply(&window, wanted)
        };
        if let Err(e) = result {
            eprintln!("ventana: {e}");
        }
    }
}

fn configuration() -> Result<(PathBuf, SocketAddr), String> {
    let mut args = std::env::args().skip(1);
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default();
    let identity = args
        .next()
        .map_or_else(|| beside.join("equipo"), PathBuf::from);
    let address = match args.next() {
        Some(address) => address,
        None => std::fs::read_to_string(beside.join("servidor.txt"))
            .map_err(|e| format!("falta servidor.txt: {e}"))?,
    };
    let address = address
        .trim()
        .parse()
        .map_err(|_| "la dirección del servidor debe ser ip:puerto".to_owned())?;
    Ok((identity, address))
}

/// Arranca el agente; si falla, la ventana muestra el motivo.
fn start_agent(
    commands: mpsc::Receiver<Command>,
    status: watch::Sender<Status>,
) -> Result<(), String> {
    let (directory, address) = configuration()?;
    let tls = Identity::load(&directory)
        .and_then(|i| i.client_tls())
        .map_err(|e| format!("certificado del equipo ({}): {e}", directory.display()))?;
    let capturer = aula_captura::capturador_del_sistema()
        .map_err(|e| format!("captura de pantalla no disponible: {e:?}"))?;
    tauri::async_runtime::spawn(async move {
        let settings = Settings::new(address);
        if let Err(e) = aula_agente::run(tls, settings, capturer, commands, status).await {
            eprintln!("agente detenido: {e}");
        }
    });
    Ok(())
}

fn main() {
    let (commands, command_rx) = mpsc::channel(1);
    let (status_tx, status) = watch::channel(Status::default());

    let result = tauri::Builder::default()
        .setup(move |app| {
            let error = start_agent(command_rx, status_tx).err();
            app.manage(Shared {
                commands,
                status: status.clone(),
                error,
            });
            if let Some(window) = app.get_webview_window("main") {
                tauri::async_runtime::spawn(supervise(window, status));
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Cerrar no detiene el agente: solo se minimiza si no hay nada que mostrar.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if !test_mode() {
                    api.prevent_close();
                    let idle = mode_of(&window.state::<Shared>().status.borrow()) == Mode::Idle;
                    if idle {
                        let _ = window.minimize();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![get_status, submit])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("no se pudo abrir la ventana: {e}");
    }
}
