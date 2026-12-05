//! Ventana del alumno. Dueño: `consola-ui`.
//!
//! La ventana cambia según lo que ordene el servidor: espera, formulario o bloqueo a
//! pantalla completa, o franja de aviso (grabación, docente mirando o controlando) que se despliega para
//! mostrar archivos y mensajes. Al terminar una sesión se oculta sola; el agente sigue
//! conectado y la vuelve a mostrar cuando el docente pida algo. Esto se decide aquí y no en la parte web.
//!
//! Límite: un alumno puede terminar el proceso desde el administrador de tareas.
//! Impedirlo corresponde al servicio del sistema (F-002).
//!
//! `aula-alumno [carpeta-del-equipo] [ip:puerto]`. Sin argumentos usa `equipo/` y
//! `servidor.txt` junto al ejecutable. Con `--servicio` (así la abre el servicio de
//! Windows) arranca sin mostrar la ventana.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aula_agente::{Command, FileState, Settings, Status, UploadState};
use aula_seguridad::Identity;
use serde::Serialize;
use tauri::{LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::{mpsc, watch};

struct Shared {
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<Status>,
    error: Option<String>,
    downloads: PathBuf,
    /// Lista de archivos desplegada bajo la franja de grabación.
    panel: AtomicBool,
}

#[derive(Serialize)]
struct FileView {
    id: String,
    name: String,
    size: u64,
    state: &'static str,
    received: u64,
    detail: String,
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
    files: Vec<FileView>,
    panel: bool,
    lock: Option<String>,
    messages: Vec<MessageView>,
    collect: Option<CollectView>,
    uploads: Vec<UploadView>,
    watched: bool,
    controlled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CollectView {
    instructions: String,
    extensions: Vec<String>,
    max_total_bytes: u64,
}

#[derive(Serialize)]
struct UploadView {
    id: String,
    name: String,
    size: u64,
    state: &'static str,
    sent: u64,
    detail: String,
}

#[derive(Serialize)]
struct MessageView {
    id: u64,
    text: String,
}

#[tauri::command]
fn get_status(shared: tauri::State<'_, Shared>) -> View {
    let status = shared.status.borrow().clone();
    let files = status
        .files
        .into_iter()
        .map(|f| {
            let (state, received, detail) = match f.state {
                FileState::Available => ("available", 0, String::new()),
                FileState::Downloading { received } => ("downloading", received, String::new()),
                FileState::Done { path } => {
                    let saved = path.file_name().unwrap_or_default().to_string_lossy();
                    ("done", f.size, saved.into_owned())
                }
                FileState::Failed { reason } => ("failed", 0, reason),
            };
            FileView {
                id: f.id,
                name: f.name,
                size: f.size,
                state,
                received,
                detail,
            }
        })
        .collect();
    let uploads = status
        .uploads
        .into_iter()
        .map(|u| {
            let (state, sent, detail) = match u.state {
                UploadState::Sending { sent } => ("sending", sent, String::new()),
                UploadState::Done => ("done", u.size, String::new()),
                UploadState::Failed { reason } => ("failed", 0, reason),
            };
            UploadView {
                id: u.id,
                name: u.name,
                size: u.size,
                state,
                sent,
                detail,
            }
        })
        .collect();
    View {
        watched: status.watched,
        controlled: status.controlled,
        uploads,
        collect: status.collect.map(|c| CollectView {
            instructions: c.instructions,
            extensions: c.extensions,
            max_total_bytes: c.max_total_bytes,
        }),
        lock: status.lock,
        messages: status
            .messages
            .into_iter()
            .map(|m| MessageView {
                id: m.id,
                text: m.text,
            })
            .collect(),
        files,
        panel: shared.panel.load(Ordering::Relaxed),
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

#[tauri::command]
fn download(shared: tauri::State<'_, Shared>, file_id: String) {
    let _ = shared.commands.try_send(Command::Download { file_id });
}

/// El alumno elige qué entregar en el diálogo del sistema; nada sale sin elegirlo.
/// `paths` solo se admite en compilaciones de depuración, para las pruebas.
#[tauri::command]
async fn deliver(
    window: WebviewWindow,
    shared: tauri::State<'_, Shared>,
    paths: Option<Vec<PathBuf>>,
) -> Result<(), String> {
    let paths = match paths.filter(|_| cfg!(debug_assertions)) {
        Some(paths) => paths,
        None => window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Archivos para entregar")
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| f.into_path().ok())
            .collect(),
    };
    if paths.is_empty() {
        return Ok(());
    }
    shared
        .commands
        .send(Command::Deliver { paths })
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn dismiss(shared: tauri::State<'_, Shared>, message_id: u64) {
    let _ = shared.commands.try_send(Command::Dismiss { message_id });
}

#[tauri::command]
fn set_panel(shared: tauri::State<'_, Shared>, open: bool) {
    shared.panel.store(open, Ordering::Relaxed);
}

/// Solo abre la carpeta: lo descargado nunca se ejecuta desde aquí.
#[tauri::command]
fn open_downloads(shared: tauri::State<'_, Shared>) -> Result<(), String> {
    std::fs::create_dir_all(&shared.downloads).map_err(|e| e.to_string())?;
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(&shared.downloads)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Permite arrastrar la franja de grabación para que no tape lo que el alumno usa.
#[tauri::command]
fn drag(window: WebviewWindow) {
    let _ = window.start_dragging();
}

/// Rectángulo en píxeles físicos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

/// Posición más cercana en la que `bar` queda entera dentro de un monitor.
/// El indicador de grabación se puede mover, pero no sacar de la pantalla.
fn keep_visible(bar: Rect, monitors: &[Rect]) -> (i32, i32) {
    monitors
        .iter()
        .map(|m| {
            let x = bar.x.min(m.x + m.width - bar.width).max(m.x);
            let y = bar.y.min(m.y + m.height - bar.height).max(m.y);
            let distance = i64::from(x - bar.x).pow(2) + i64::from(y - bar.y).pow(2);
            (distance, (x, y))
        })
        .min_by_key(|(distance, _)| *distance)
        .map_or((bar.x, bar.y), |(_, position)| position)
}

fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn bar_rect(window: &WebviewWindow) -> tauri::Result<Rect> {
    let position = window.outer_position()?;
    let size = window.outer_size()?;
    Ok(Rect {
        x: position.x,
        y: position.y,
        width: signed(size.width),
        height: signed(size.height),
    })
}

/// Devuelve la franja a la pantalla. Solo actúa cuando ya está quieta, para no
/// pelear con el arrastre.
fn recover_bar(window: &WebviewWindow, previous: &mut Option<Rect>) -> tauri::Result<()> {
    let bar = bar_rect(window)?;
    if previous.replace(bar) != Some(bar) {
        return Ok(());
    }
    let monitors: Vec<Rect> = window
        .available_monitors()?
        .iter()
        .map(|m| Rect {
            x: m.position().x,
            y: m.position().y,
            width: signed(m.size().width),
            height: signed(m.size().height),
        })
        .collect();
    let (x, y) = keep_visible(bar, &monitors);
    if (x, y) != (bar.x, bar.y) {
        window.set_position(PhysicalPosition::new(x, y))?;
    }
    Ok(())
}

/// Solo en compilaciones de depuración: ventana normal que se puede cerrar.
fn test_mode() -> bool {
    cfg!(debug_assertions) && std::env::var_os("AULA_PRUEBA").is_some()
}

/// Tiempo que se muestra el aviso de fin antes de ocultar la ventana.
const FAREWELL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Idle,
    Form,
    Locked,
    Recording,
    /// Sin grabar, pero el docente está mirando o controlando.
    Watched,
}

impl Mode {
    /// Franja pequeña que no se puede ocultar mientras dure.
    fn is_bar(self) -> bool {
        matches!(self, Mode::Recording | Mode::Watched)
    }
}

fn mode_of(status: &Status) -> Mode {
    if status.lock.is_some() {
        Mode::Locked
    } else if status.form.is_some() {
        Mode::Form
    } else if status.recording.is_some() {
        Mode::Recording
    } else if status.watched || status.controlled {
        Mode::Watched
    } else {
        Mode::Idle
    }
}

/// Tamaño de la ventana en espera y en grabación, según haya archivos que mostrar.
fn size_of(mode: Mode, files: bool, panel: bool) -> LogicalSize<f64> {
    match mode {
        Mode::Idle if files => LogicalSize::new(480.0, 460.0),
        Mode::Idle => LogicalSize::new(440.0, 240.0),
        Mode::Form | Mode::Locked => LogicalSize::new(640.0, 520.0),
        Mode::Recording | Mode::Watched if panel => LogicalSize::new(620.0, 420.0),
        Mode::Recording | Mode::Watched => LogicalSize::new(620.0, 56.0),
    }
}

fn apply(
    window: &WebviewWindow,
    mode: Mode,
    chosen: Option<(i32, i32)>,
    files: bool,
) -> tauri::Result<()> {
    let locked = !test_mode();
    window.set_fullscreen(false)?;
    window.set_decorations(!mode.is_bar())?;
    window.set_resizable(!mode.is_bar())?;
    window.set_closable(mode == Mode::Idle || !locked)?;
    window.set_minimizable(mode == Mode::Idle || !locked)?;
    window.set_always_on_top(mode != Mode::Idle && locked)?;
    match mode {
        Mode::Idle => {
            window.set_size(size_of(mode, files, false))?;
            window.center()?;
        }
        Mode::Form | Mode::Locked => {
            window.unminimize()?;
            window.set_size(size_of(mode, files, false))?;
            window.center()?;
            window.set_fullscreen(locked)?;
            window.set_focus()?;
        }
        Mode::Recording | Mode::Watched => {
            window.unminimize()?;
            window.set_size(size_of(mode, files, false))?;
            if let Some((x, y)) = chosen {
                // Donde la dejó el alumno la última vez.
                window.set_position(PhysicalPosition::new(x, y))?;
            } else if let Some(monitor) = window.current_monitor()? {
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
    if matches!(mode, Mode::Form | Mode::Locked) {
        window.set_focus()?;
    }
    Ok(())
}

async fn supervise(window: WebviewWindow, status: watch::Receiver<Status>) {
    let mut current = Mode::Idle;
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    let mut chosen = None;
    let mut previous = None;
    let mut hide_at: Option<tokio::time::Instant> = None;
    let mut offered = 0;
    let mut last_message = 0;
    let mut last_collect = String::new();
    // Si estaba oculta antes del bloqueo, vuelve a ocultarse al desbloquear.
    let mut was_hidden = false;
    let mut expanded = false;
    loop {
        tick.tick().await;
        let (wanted, count, unread, newest, collect) = {
            let status = status.borrow();
            let unread = status
                .files
                .iter()
                .any(|f| !matches!(f.state, FileState::Done { .. }));
            let newest = status.messages.last().map_or(0, |m| m.id);
            // Una entrega abierta sin nada recibido, o a medias, sigue pendiente.
            let sending = status
                .uploads
                .iter()
                .any(|u| matches!(u.state, UploadState::Sending { .. }));
            let nothing = !status.uploads.iter().any(|u| u.state == UploadState::Done);
            let owed = status.collect.is_some() && (sending || nothing);
            let unread = unread || owed || !status.messages.is_empty();
            let collect = status.collect.as_ref().map(|c| c.id.clone());
            // Para el tamaño, una entrega ocupa sitio como un archivo.
            let listed = status.files.len() + usize::from(collect.is_some());
            (mode_of(&status), listed, unread, newest, collect)
        };
        let requested = collect.as_ref().is_some_and(|id| *id != last_collect);
        if let Some(id) = collect {
            last_collect = id;
        }
        let message = requested || newest > last_message;
        last_message = last_message.max(newest);
        let arrived = count > offered;
        offered = count;
        let panel = &window.state::<Shared>().inner().panel;
        let result = if wanted == current {
            let recovered = if current.is_bar() && !expanded {
                recover_bar(&window, &mut previous).map(|()| {
                    chosen = previous.map(|bar| (bar.x, bar.y));
                })
            } else {
                Ok(())
            };
            recovered.and_then(|()| insist(&window, current))
        } else {
            if matches!(wanted, Mode::Locked | Mode::Watched) {
                // Al volver a la espera, ocultar si antes ya no se veía o iba a ocultarse.
                was_hidden = current == Mode::Recording
                    || hide_at.is_some()
                    || !window.is_visible().unwrap_or(true);
            }
            let finished = wanted == Mode::Idle
                && (current == Mode::Recording
                    || (matches!(current, Mode::Locked | Mode::Watched) && was_hidden));
            // Tras mirar no hay nada que avisar: se oculta enseguida.
            let farewell = if current == Mode::Watched {
                Duration::ZERO
            } else {
                FAREWELL
            };
            hide_at = finished.then(|| tokio::time::Instant::now() + farewell);
            let previous_mode = current;
            current = wanted;
            previous = None;
            // Entre dos franjas la lista desplegada se conserva.
            if !(current.is_bar() && previous_mode.is_bar()) {
                panel.store(false, Ordering::Relaxed);
            }
            expanded = false;
            apply(&window, wanted, chosen, count > 0)
        };
        // Desplegar o recoger la lista bajo la franja, y avisar de archivos nuevos.
        let result = result.and_then(|()| {
            // Un mensaje nuevo se muestra sin que el alumno tenga que buscarlo.
            if message && current.is_bar() {
                panel.store(true, Ordering::Relaxed);
            }
            let open = current.is_bar() && panel.load(Ordering::Relaxed);
            if open != expanded {
                expanded = open;
                previous = None;
                window.set_size(size_of(current, count > 0, open))?;
                if let (false, Some((x, y))) = (open, chosen) {
                    window.set_position(PhysicalPosition::new(x, y))?;
                }
            }
            if (arrived || message) && current == Mode::Idle {
                // Si estaba oculta (o por ocultarse), volverá a ocultarse tras atenderlo.
                if hide_at.is_some() || !window.is_visible()? {
                    hide_at = Some(tokio::time::Instant::now() + FAREWELL);
                }
                window.set_size(size_of(current, true, false))?;
                window.unminimize()?;
                window.show()?;
            }
            Ok(())
        });
        // Solo sin grabación ni formulario: el indicador nunca se oculta mientras se graba.
        let result = result.and_then(|()| {
            // Con archivos sin descargar la ventana sigue a la vista; el plazo vuelve
            // a contar desde la última descarga.
            if unread && hide_at.is_some() {
                hide_at = Some(tokio::time::Instant::now() + FAREWELL);
            }
            if hide_at.is_some_and(|at| tokio::time::Instant::now() >= at) {
                hide_at = None;
                window.hide()?;
            }
            Ok(())
        });
        if let Err(e) = result {
            eprintln!("ventana: {e}");
        }
    }
}

fn configuration() -> Result<(PathBuf, SocketAddr), String> {
    let mut args = std::env::args().skip(1).filter(|a| !a.starts_with("--"));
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

/// Argumento que añade el servicio de Windows (F-002).
const BY_SERVICE: &str = "--servicio";

/// Arranca el agente; si falla, la ventana muestra el motivo.
fn start_agent(
    commands: mpsc::Receiver<Command>,
    status: watch::Sender<Status>,
    downloads: PathBuf,
) -> Result<(), String> {
    let (directory, address) = configuration()?;
    let tls = Identity::load(&directory)
        .and_then(|i| i.client_tls())
        .map_err(|e| format!("certificado del equipo ({}): {e}", directory.display()))?;
    let capturer = aula_captura::capturador_del_sistema()
        .map_err(|e| format!("captura de pantalla no disponible: {e:?}"))?;
    tauri::async_runtime::spawn(async move {
        let mut settings = Settings::new(address);
        settings.downloads = Some(downloads);
        settings.input = aula_agente::system_input();
        settings.system = aula_agente::system_actions();
        if let Err(e) = aula_agente::run(tls, settings, capturer, commands, status).await {
            eprintln!("agente detenido: {e}");
        }
    });
    Ok(())
}

fn main() {
    let (commands, command_rx) = mpsc::channel(8);
    let (status_tx, status) = watch::channel(Status::default());

    let mut builder = tauri::Builder::default();
    // Con la ventana oculta, volver a abrir el programa la muestra en lugar de crear
    // una segunda copia. En modo de prueba se permiten varias.
    builder = builder.plugin(tauri_plugin_dialog::init());
    if !test_mode() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _dir| {
            // El servicio reintenta solo; eso no debe sacar la ventana.
            if args.iter().any(|a| a == BY_SERVICE) {
                return;
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }
    let result = builder
        .setup(move |app| {
            let downloads = std::env::var_os("AULA_DESCARGAS")
                .filter(|_| test_mode())
                .map(PathBuf::from)
                .unwrap_or(app.path().download_dir()?.join("Aula Control"));
            let error = start_agent(command_rx, status_tx, downloads.clone()).err();
            app.manage(Shared {
                commands,
                status: status.clone(),
                error,
                downloads,
                panel: AtomicBool::new(false),
            });
            if let Some(window) = app.get_webview_window("main") {
                // Abierta por el servicio, aparece cuando haya algo que mostrar. Si no
                // pudo arrancar, la ventana se queda para explicar el motivo.
                let quiet = std::env::args().any(|a| a == BY_SERVICE);
                if quiet && window.state::<Shared>().error.is_none() {
                    window.hide()?;
                }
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
        .invoke_handler(tauri::generate_handler![
            get_status,
            submit,
            drag,
            download,
            dismiss,
            deliver,
            set_panel,
            open_downloads
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("no se pudo abrir la ventana: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{keep_visible, Rect};

    const fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_bar_cannot_leave_the_screens() {
        let screens = [rect(0, 0, 1920, 1080), rect(1920, 0, 1920, 1080)];
        let at = |x, y| keep_visible(rect(x, y, 620, 56), &screens);
        assert_eq!(at(300, 500), (300, 500));
        assert_eq!(at(2500, 900), (2500, 900));
        assert_eq!(at(-500, -40), (0, 0));
        assert_eq!(at(3700, 2000), (3220, 1024));
    }
}
