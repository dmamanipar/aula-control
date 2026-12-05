//! Estado del agente. El servidor manda; el reloj local solo detiene la grabación
//! si deja de llegar el aviso (F-001, C10).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aula_captura::Capturador;
use aula_protocolo::names;
use aula_protocolo::quic::FramedRecv;
use aula_protocolo::v1::{self, capture_gap::Cause, envelope::Body};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tracing::warn;

use crate::capture::{self, now_ms, Shot, Taken};
use crate::control::{Held, Input};
use crate::files::{self, Expected, FileItem, FileState, Update};
use crate::link::{self, Event, Outbox};
use crate::system::{self, System};
use crate::upload::{self, Collect, Upload, UploadState};

/// Margen sobre el reloj local para que el aviso del servidor llegue antes (máx. 5 s).
const DEADLINE_GRACE: Duration = Duration::from_secs(3);
const RESEND_AFTER: Duration = Duration::from_secs(30);
const HOUSEKEEPING: Duration = Duration::from_millis(250);
/// Mensajes sin leer que se conservan, y longitud máxima que se muestra.
const MAX_MESSAGES: usize = 20;
/// Sin nuevas peticiones durante este tiempo, se da por cerrada la vista del docente.
const WATCH_TIMEOUT: Duration = Duration::from_secs(6);
/// Sin señales del docente durante este tiempo, se da por soltado el control.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(4);
/// El aviso se muestra este tiempo antes de obedecer o de enviar una imagen.
const NOTICE: Duration = Duration::from_secs(1);
const MAX_TEXT_CHARS: usize = 500;

#[derive(Debug, Clone)]
pub struct Settings {
    pub server: SocketAddr,
    /// Carpeta donde se guardan los archivos que el alumno descarga.
    pub downloads: Option<PathBuf>,
    /// Sin servidor durante este tiempo, el equipo se desbloquea solo.
    pub lock_grace: Duration,
    /// Capturas sin acuse que se conservan en memoria durante un corte.
    pub max_pending: usize,
    pub max_pending_bytes: usize,
    /// Teclado y ratón para el control remoto. `None`: no se admite.
    pub input: Option<Arc<dyn Input>>,
    /// Apagado y apertura de programas y webs. `None`: no se admiten.
    pub system: Option<Arc<dyn System>>,
}

impl Settings {
    pub fn new(server: SocketAddr) -> Self {
        Self {
            server,
            downloads: None,
            lock_grace: Duration::from_secs(120),
            max_pending: 120,
            max_pending_bytes: 96 * 1024 * 1024,
            input: None,
            system: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    pub code: String,
    pub full_name: String,
}

/// Formulario abierto por orden del servidor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Form {
    /// Motivo del último rechazo.
    pub error: String,
    /// Enviado y a la espera de respuesta.
    pub sending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub session_id: String,
    /// Cuenta regresiva que se muestra; la hora válida es la del servidor.
    pub ends_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Creciente mientras el agente esté en marcha.
    pub id: u64,
    pub text: String,
}

/// Lo que la ventana del alumno necesita saber.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub connected: bool,
    pub form: Option<Form>,
    pub participant: Option<Participant>,
    pub recording: Option<Recording>,
    /// En orden de llegada.
    pub files: Vec<FileItem>,
    /// Texto de la pantalla de bloqueo, si está bloqueado.
    pub lock: Option<String>,
    /// Mensajes del docente sin leer.
    pub messages: Vec<Message>,
    /// Entrega abierta por el docente.
    pub collect: Option<Collect>,
    /// Lo que el alumno ha enviado a esa entrega.
    pub uploads: Vec<Upload>,
    /// El docente está viendo la pantalla: **debe** indicarse, se grabe o no.
    pub watched: bool,
    /// El docente maneja el teclado y el ratón: **debe** indicarse siempre.
    pub controlled: bool,
}

#[derive(Debug, Clone)]
pub enum Command {
    Submit {
        code: String,
        full_name: String,
    },
    /// El alumno pide un archivo de la lista.
    Download {
        file_id: String,
    },
    /// El alumno marca un mensaje como leído.
    Dismiss {
        message_id: u64,
    },
    /// El alumno entrega los archivos que eligió.
    Deliver {
        paths: Vec<PathBuf>,
    },
}

struct Session {
    id: String,
    interval: Duration,
    quality: u8,
    ends_at: Instant,
    next_capture: Instant,
}

struct Pending {
    capture: v1::Capture,
    sent: Option<Instant>,
}

struct Gap {
    session_id: String,
    from_ms: i64,
    cause: Cause,
    detail: String,
}

fn interrupted() -> FileState {
    FileState::Failed {
        reason: "Se interrumpió. Vuelva a pulsar Descargar.".to_owned(),
    }
}

fn clipped(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

struct Control {
    obeys_from: Instant,
    until: Instant,
    held: Held,
}

struct Agent {
    settings: Settings,
    status: watch::Sender<Status>,
    outbox: Option<Outbox>,
    session: Option<Session>,
    /// Sobrevive a la reconexión: no se repiten números dentro de una sesión.
    numbering: Option<(String, u64)>,
    pending: VecDeque<Pending>,
    open_gap: Option<Gap>,
    /// Huecos cerrados que esperan conexión.
    gaps: Vec<v1::CaptureGap>,
    offers: HashMap<String, Expected>,
    progress: mpsc::Sender<(String, Update)>,
    last_message: u64,
    watched_until: Option<Instant>,
    /// Antes de este momento no se toma ninguna imagen.
    shows_from: Instant,
    control_session: Option<Control>,
    /// Orden de energía avisada y aún sin cumplir.
    power: Option<(v1::power_action::Action, Instant)>,
    /// Miniatura pedida y aún sin tomar.
    wanted_width: Option<u32>,
    /// Entrega a la que pertenece la lista de enviados.
    uploads_of: String,
    /// Elegidos por el alumno y aún sin aceptar por el servidor.
    chosen: HashMap<String, PathBuf>,
    upload_events: mpsc::Sender<upload::Event>,
    /// Desde cuándo no hay conexión.
    lost_at: Option<Instant>,
}

impl Agent {
    fn control(&self, body: Body) -> bool {
        self.outbox
            .as_ref()
            .is_some_and(|o| o.control.send(body).is_ok())
    }

    fn publish_recording(&self) {
        let recording = self.session.as_ref().map(|s| Recording {
            session_id: s.id.clone(),
            ends_at: s.ends_at,
        });
        self.status.send_modify(|st| st.recording = recording);
    }

    fn follow(&mut self, start: &v1::SessionStart) {
        let ends_at = Instant::now() + millis(start.remaining_ms);
        match self.session.as_mut() {
            Some(s) if s.id == start.session_id => s.ends_at = ends_at,
            _ => {
                self.stop_recording();
                if self.numbering.as_ref().map(|n| &n.0) != Some(&start.session_id) {
                    self.numbering = Some((start.session_id.clone(), 0));
                }
                self.session = Some(Session {
                    id: start.session_id.clone(),
                    interval: millis(i64::from(start.capture_interval_ms).max(1_000)),
                    quality: u8::try_from(start.jpeg_quality).unwrap_or(70),
                    ends_at,
                    next_capture: Instant::now(),
                });
            }
        }
        self.publish_recording();
    }

    fn stop_recording(&mut self) {
        self.close_gap();
        self.session = None;
        self.publish_recording();
        self.flush_gaps();
    }

    fn close_gap(&mut self) {
        if let Some(gap) = self.open_gap.take() {
            self.add_gap(gap, now_ms());
        }
    }

    fn add_gap(&mut self, gap: Gap, to_ms: i64) {
        self.gaps.push(v1::CaptureGap {
            session_id: gap.session_id,
            from_client_ms: gap.from_ms,
            to_client_ms: to_ms,
            cause: gap.cause.into(),
            detail: gap.detail,
        });
    }

    fn flush_gaps(&mut self) {
        while let Some(gap) = self.gaps.first() {
            if !self.control(Body::CaptureGap(gap.clone())) {
                break;
            }
            self.gaps.remove(0);
        }
    }

    fn send_pending(&mut self, only_stale: bool) {
        let Some(outbox) = &self.outbox else { return };
        let now = Instant::now();
        for item in &mut self.pending {
            let due = match item.sent {
                None => true,
                Some(sent) => !only_stale || now.duration_since(sent) >= RESEND_AFTER,
            };
            if due
                && outbox
                    .media
                    .send(Body::Capture(item.capture.clone()))
                    .is_ok()
            {
                item.sent = Some(now);
            }
        }
    }

    /// Descarta las más antiguas si el corte es demasiado largo, y lo deja anotado.
    fn trim_pending(&mut self) {
        let mut bytes: usize = self.pending.iter().map(|p| p.capture.data.len()).sum();
        while self.pending.len() > self.settings.max_pending
            || bytes > self.settings.max_pending_bytes
        {
            let Some(lost) = self.pending.pop_front() else {
                break;
            };
            bytes -= lost.capture.data.len();
            let gap = Gap {
                session_id: lost.capture.session_id,
                from_ms: lost.capture.captured_at_client_ms,
                cause: Cause::BufferOverflow,
                detail: format!("captura {} descartada", lost.capture.seq),
            };
            let to = gap.from_ms;
            self.add_gap(gap, to);
        }
    }

    fn on_shot(&mut self, shot: Shot) {
        // Una captura que termina tras el fin de la sesión se descarta.
        if self.session.as_ref().map(|s| &s.id) != Some(&shot.session_id) {
            return;
        }
        match shot.result {
            Ok(image) => {
                self.close_gap();
                let Some((_, last)) = self.numbering.as_mut() else {
                    return;
                };
                *last += 1;
                let capture = v1::Capture {
                    session_id: shot.session_id,
                    seq: *last,
                    captured_at_client_ms: shot.taken_at_ms,
                    width: image.width,
                    height: image.height,
                    format: v1::ImageFormat::Jpeg.into(),
                    data: image.jpeg,
                    deferred: self.outbox.is_none(),
                };
                self.pending.push_back(Pending {
                    capture,
                    sent: None,
                });
                self.trim_pending();
                self.send_pending(true);
            }
            Err((cause, detail)) => {
                if self.open_gap.is_none() {
                    warn!("no se puede capturar: {cause:?} {detail}");
                    self.open_gap = Some(Gap {
                        session_id: shot.session_id,
                        from_ms: shot.taken_at_ms,
                        cause,
                        detail,
                    });
                }
            }
        }
        self.flush_gaps();
    }

    fn on_input(&mut self, message: v1::InputEvent) {
        let Some(input) = &self.settings.input else {
            return;
        };
        let now = Instant::now();
        let Some(control) = self.control_session.as_mut() else {
            // Primero se avisa al alumno; lo que llegue antes se descarta.
            self.control_session = Some(Control {
                obeys_from: now + NOTICE,
                until: now + CONTROL_TIMEOUT,
                held: Held::default(),
            });
            self.status.send_modify(|st| st.controlled = true);
            return;
        };
        control.until = now + CONTROL_TIMEOUT;
        if now < control.obeys_from {
            return;
        }
        if let Some(event) = message.event.and_then(|e| control.held.accept(e)) {
            input.inject(&event);
        }
    }

    fn stop_control(&mut self) {
        if let Some(mut control) = self.control_session.take() {
            if let Some(input) = &self.settings.input {
                for event in control.held.release() {
                    input.inject(&event);
                }
            }
            self.status.send_modify(|st| st.controlled = false);
        }
    }

    fn on_message(&mut self, body: Body) {
        match body {
            Body::ServerWelcome(welcome) => {
                self.stop_control();
                // El servidor vuelve a enviar las ofertas vigentes tras la bienvenida.
                self.status.send_modify(|st| {
                    st.files
                        .retain(|f| matches!(f.state, FileState::Done { .. }));
                    // Si el bloqueo sigue vigente, llega justo después.
                    st.lock = None;
                    st.collect = None;
                });
                let participant = welcome.participant.map(|p| Participant {
                    code: p.code,
                    full_name: p.full_name,
                });
                self.status.send_modify(|st| {
                    st.connected = true;
                    // Si sigue pendiente, el servidor lo vuelve a pedir enseguida.
                    st.form = None;
                    st.participant = participant;
                });
                match welcome.active_session {
                    Some(start) => self.follow(&start),
                    None => self.stop_recording(),
                }
                // Lo que quedó sin acuse sale ahora, marcado como diferido.
                for item in &mut self.pending {
                    item.capture.deferred = true;
                }
                self.send_pending(false);
                self.flush_gaps();
            }
            Body::RegistrationRequest(request) => self.status.send_modify(|st| {
                st.form = Some(Form {
                    error: request.error,
                    sending: false,
                });
            }),
            Body::RegistrationResult(result) => self.status.send_modify(|st| {
                if result.accepted {
                    st.form = None;
                    st.participant = result.participant.map(|p| Participant {
                        code: p.code,
                        full_name: p.full_name,
                    });
                } else if let Some(form) = st.form.as_mut() {
                    form.error = result.reason;
                    form.sending = false;
                }
            }),
            Body::SessionStart(start) => self.follow(&start),
            Body::SessionTime(time) => {
                if let Some(s) = self.session.as_mut() {
                    if s.id == time.session_id {
                        s.ends_at = Instant::now() + millis(time.remaining_ms);
                        self.publish_recording();
                    }
                }
            }
            Body::SessionEnd(end) => {
                if self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.id == end.session_id)
                {
                    self.stop_recording();
                }
            }
            // Aceptada o rechazada de forma definitiva: en ambos casos se suelta.
            Body::CaptureAck(ack) => {
                if !ack.rejected_reason.is_empty() {
                    warn!(seq = ack.seq, "captura rechazada: {}", ack.rejected_reason);
                }
                self.pending
                    .retain(|p| p.capture.seq != ack.seq || p.capture.session_id != ack.session_id);
            }
            Body::Lock(lock) => {
                let text = lock.active.then(|| clipped(&lock.text));
                self.status.send_modify(|st| st.lock = text);
            }
            Body::TextMessage(message) => self.show_message(&message.text),
            Body::PowerAction(order) => self.on_power(&order),
            Body::OpenUrl(order) => self.act("abrir la página", |system| {
                names::web_url(&order.url).map(|url| system.open_url(url))
            }),
            Body::LaunchApp(order) => self.act("abrir el programa", |system| {
                names::program(&order.program).map(|path| system.launch(path))
            }),
            Body::ThumbnailRequest(request) => self.on_view(request.max_width),
            Body::InputEvent(event) => self.on_input(event),
            Body::FileCollectRequest(request) => self.on_collect(request),
            // El servidor acepta un archivo que anunciamos.
            Body::FileRequest(request) => self.start_upload(&request.file_id),
            Body::FileOffer(offer) => self.on_offer(offer),
            Body::FileError(error) => {
                self.chosen.remove(&error.file_id);
                self.set_upload(
                    &error.file_id,
                    UploadState::Failed {
                        reason: error.reason.clone(),
                    },
                );
                let reason = error.reason;
                self.set_file(&error.file_id, FileState::Failed { reason });
            }
            _ => {}
        }
    }

    fn show_message(&mut self, text: &str) {
        self.last_message += 1;
        let message = Message {
            id: self.last_message,
            text: clipped(text),
        };
        self.status.send_modify(|st| {
            st.messages.push(message);
            if st.messages.len() > MAX_MESSAGES {
                st.messages.remove(0);
            }
        });
    }

    /// `action` devuelve `None` si lo pedido no es válido.
    fn act(&self, what: &str, action: impl FnOnce(&dyn System) -> Option<std::io::Result<()>>) {
        let Some(system) = &self.settings.system else {
            return;
        };
        match action(system.as_ref()) {
            Some(Ok(())) => {}
            Some(Err(e)) => warn!("no se pudo {what}: {e}"),
            None => warn!("orden rechazada: no se puede {what}"),
        }
    }

    /// Avisa al alumno y programa la orden; `Unspecified` cancela la pendiente.
    fn on_power(&mut self, order: &v1::PowerAction) {
        use v1::power_action::Action;
        if self.settings.system.is_none() {
            return;
        }
        let Ok(action) = Action::try_from(order.action) else {
            return;
        };
        if action == Action::Unspecified {
            if self.power.take().is_some() {
                self.show_message(&system::warning(action, 0, ""));
            }
            return;
        }
        let delay = order
            .delay_s
            .clamp(system::MIN_DELAY_S, system::MAX_DELAY_S);
        self.power = Some((action, Instant::now() + Duration::from_secs(delay.into())));
        self.show_message(&system::warning(action, delay, order.notice.trim()));
    }

    fn run_power(&mut self) {
        if let Some((action, _)) = self.power.take_if(|(_, at)| Instant::now() >= *at) {
            self.act("cumplir la orden de energía", |system| {
                Some(system.power(action))
            });
        }
    }

    fn on_view(&mut self, max_width: u32) {
        let already = self.watched_until.is_some();
        let now = Instant::now();
        self.watched_until = Some(now + WATCH_TIMEOUT);
        if !already {
            // Primero se avisa al alumno, y el aviso necesita un momento para verse.
            self.shows_from = now + NOTICE;
            self.status.send_modify(|st| st.watched = true);
        } else if now >= self.shows_from {
            self.wanted_width = Some(max_width.clamp(64, 1920));
        }
    }

    fn stop_watching(&mut self) {
        self.watched_until = None;
        self.wanted_width = None;
        self.status
            .send_if_modified(|st| std::mem::take(&mut st.watched));
    }

    fn on_thumbnail(&self, image: Option<capture::Image>) {
        let (Some(image), Some(outbox), Some(_)) = (image, &self.outbox, self.watched_until) else {
            return;
        };
        let _ = outbox.media.send(Body::Thumbnail(v1::Thumbnail {
            width: image.width,
            height: image.height,
            format: v1::ImageFormat::Jpeg.into(),
            data: image.jpeg,
        }));
    }

    fn on_collect(&mut self, request: v1::FileCollectRequest) {
        // Sin identificador: el docente cerró la entrega.
        if request.collect_id.is_empty() {
            self.chosen.clear();
            self.status.send_modify(|st| {
                st.collect = None;
                st.uploads.clear();
            });
            return;
        }
        let new = self.uploads_of != request.collect_id;
        if new {
            self.uploads_of.clone_from(&request.collect_id);
            self.chosen.clear();
        }
        let collect = Collect {
            id: request.collect_id,
            instructions: clipped(&request.instructions),
            extensions: request.allowed_extensions,
            max_total_bytes: request.max_total_bytes,
        };
        self.status.send_modify(|st| {
            st.collect = Some(collect);
            if new {
                st.uploads.clear();
            }
        });
    }

    fn set_upload(&mut self, id: &str, state: UploadState) {
        self.status.send_modify(|st| {
            if let Some(upload) = st.uploads.iter_mut().find(|u| u.id == id) {
                if upload.state != UploadState::Done {
                    upload.state = state;
                }
            }
        });
    }

    fn deliver(&mut self, paths: Vec<PathBuf>) {
        if self.status.borrow().collect.is_none() {
            return;
        }
        for path in paths {
            let id = uuid::Uuid::new_v4().to_string();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let size = std::fs::metadata(&path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|m| m.len());
            let state = match size {
                Some(_) if names::safe_name(&name).is_some() => UploadState::Sending { sent: 0 },
                _ => UploadState::Failed {
                    reason: "Ese archivo no se puede enviar".to_owned(),
                },
            };
            if let (UploadState::Sending { .. }, Some(size)) = (&state, size) {
                self.chosen.insert(id.clone(), path.clone());
                upload::prepare(id.clone(), path, size, self.upload_events.clone());
            }
            let upload = Upload {
                id,
                name,
                size: size.unwrap_or(0),
                state,
            };
            self.status.send_modify(|st| st.uploads.push(upload));
        }
    }

    fn item(&self, id: &str) -> Option<(String, u64)> {
        self.status
            .borrow()
            .uploads
            .iter()
            .find(|u| u.id == id && matches!(u.state, UploadState::Sending { .. }))
            .map(|u| (u.name.clone(), u.size))
    }

    fn start_upload(&mut self, id: &str) {
        let (Some((_, size)), Some(outbox)) = (self.item(id), &self.outbox) else {
            return;
        };
        let connection = outbox.connection.clone();
        let Some(path) = self.chosen.remove(id) else {
            return;
        };
        let events = self.upload_events.clone();
        tokio::spawn(upload::send(connection, id.to_owned(), path, size, events));
    }

    fn on_upload(&mut self, event: upload::Event) {
        match event {
            upload::Event::Ready { id, sha256 } => {
                let Some((name, size)) = self.item(&id) else {
                    return;
                };
                let offer = v1::FileOffer {
                    file_id: id.clone(),
                    name,
                    size,
                    sha256,
                };
                if !self.control(Body::FileOffer(offer)) {
                    let reason = "Sin conexión con el servidor".to_owned();
                    self.set_upload(&id, UploadState::Failed { reason });
                }
            }
            upload::Event::Done { id } => self.set_upload(&id, UploadState::Done),
            // Lo que cuenta el envío solo vale mientras siga en curso: no debe
            // tapar el motivo que ya haya dado el servidor.
            upload::Event::Sent { id, sent } => {
                if self.item(&id).is_some() {
                    self.set_upload(&id, UploadState::Sending { sent });
                }
            }
            upload::Event::Failed { id, reason } => {
                if self.item(&id).is_some() {
                    self.set_upload(&id, UploadState::Failed { reason });
                }
            }
        }
    }

    fn on_offer(&mut self, offer: v1::FileOffer) {
        let Some(name) = names::safe_name(&offer.name).map(str::to_owned) else {
            warn!("archivo con nombre no admitido: {:?}", offer.name);
            return;
        };
        if !names::valid_id(&offer.file_id) {
            return;
        }
        let expected = Expected {
            name: name.clone(),
            size: offer.size,
            sha256: offer.sha256,
        };
        self.offers.insert(offer.file_id.clone(), expected);
        self.status.send_modify(|st| {
            if !st.files.iter().any(|f| f.id == offer.file_id) {
                st.files.push(FileItem {
                    id: offer.file_id,
                    name,
                    size: offer.size,
                    state: FileState::Available,
                });
            }
        });
    }

    fn set_file(&mut self, id: &str, state: FileState) {
        self.status.send_modify(|st| {
            if let Some(file) = st.files.iter_mut().find(|f| f.id == id) {
                // Un aviso atrasado no deshace una descarga terminada.
                if !matches!(file.state, FileState::Done { .. }) {
                    file.state = state;
                }
            }
        });
    }

    fn download(&mut self, id: String) {
        let idle = self.status.borrow().files.iter().any(|f| {
            f.id == id && matches!(f.state, FileState::Available | FileState::Failed { .. })
        });
        let (true, Some(expected)) = (idle, self.offers.get(&id)) else {
            return;
        };
        let Some(folder) = &self.settings.downloads else {
            let reason = "No hay carpeta de descargas".to_owned();
            self.set_file(&id, FileState::Failed { reason });
            return;
        };
        let offset = files::resume_offset(folder, &id, expected.size);
        let request = v1::FileRequest {
            file_id: id.clone(),
            offset,
        };
        let state = if self.control(Body::FileRequest(request)) {
            FileState::Downloading { received: offset }
        } else {
            FileState::Failed {
                reason: "Sin conexión con el servidor".to_owned(),
            }
        };
        self.set_file(&id, state);
    }

    fn on_file_stream(&self, recv: FramedRecv) {
        let Some(folder) = self.settings.downloads.clone() else {
            return;
        };
        let wanted: HashMap<String, Expected> = self
            .status
            .borrow()
            .files
            .iter()
            .filter(|f| matches!(f.state, FileState::Downloading { .. }))
            .filter_map(|f| Some((f.id.clone(), self.offers.get(&f.id)?.clone())))
            .collect();
        tokio::spawn(files::receive(recv, wanted, folder, self.progress.clone()));
    }

    fn on_progress(&mut self, id: &str, update: Update) {
        let state = match update {
            Update::Received(received) => FileState::Downloading { received },
            Update::Done(path) => FileState::Done { path },
            Update::Interrupted => interrupted(),
            Update::Rejected(reason) => {
                self.control(Body::FileError(v1::FileError {
                    file_id: id.to_owned(),
                    reason: reason.clone(),
                }));
                FileState::Failed { reason }
            }
        };
        self.set_file(id, state);
    }

    fn on_command(&mut self, command: Command) {
        let (code, full_name) = match command {
            Command::Submit { code, full_name } => (code, full_name),
            Command::Download { file_id } => return self.download(file_id),
            Command::Deliver { paths } => return self.deliver(paths),
            Command::Dismiss { message_id } => {
                self.status
                    .send_modify(|st| st.messages.retain(|m| m.id != message_id));
                return;
            }
        };
        if self.status.borrow().form.is_none() {
            return;
        }
        let body = Body::RegistrationSubmit(v1::RegistrationSubmit { code, full_name });
        let sent = self.control(body);
        self.status.send_modify(|st| {
            if let Some(form) = st.form.as_mut() {
                form.sending = sent;
                form.error = if sent {
                    String::new()
                } else {
                    "Sin conexión con el servidor. Inténtelo de nuevo.".to_owned()
                };
            }
        });
    }

    fn on_link(&mut self, event: Event) {
        match event {
            Event::Connected(outbox) => {
                self.outbox = Some(outbox);
                self.lost_at = None;
            }
            Event::File(recv) => self.on_file_stream(recv),
            Event::Message(message) => {
                if let Some(body) = message.body {
                    self.on_message(body);
                }
            }
            Event::Disconnected => {
                self.outbox = None;
                self.stop_watching();
                self.stop_control();
                // Cada reintento fallido vuelve a avisar: cuenta desde el primero.
                self.lost_at.get_or_insert_with(Instant::now);
                self.status.send_modify(|st| {
                    st.connected = false;
                    for upload in &mut st.uploads {
                        if matches!(upload.state, UploadState::Sending { .. }) {
                            let reason = "Se interrumpió. Vuelva a entregarlo.".to_owned();
                            upload.state = UploadState::Failed { reason };
                        }
                    }
                    for file in &mut st.files {
                        if matches!(file.state, FileState::Downloading { .. }) {
                            file.state = interrupted();
                        }
                    }
                    if let Some(form) = st.form.as_mut() {
                        form.sending = false;
                    }
                });
            }
        }
    }
}

/// Ejecuta el agente hasta que se cierre el canal de órdenes.
pub async fn run(
    tls: rustls::ClientConfig,
    settings: Settings,
    capturer: Box<dyn Capturador>,
    mut commands: mpsc::Receiver<Command>,
    status: watch::Sender<Status>,
) -> std::io::Result<()> {
    let (requests, mut shots) = capture::spawn(capturer)?;
    let (events_tx, mut events) = mpsc::channel(16);
    let link = tokio::spawn(link::maintain(tls, settings.server, events_tx));
    let (progress, mut downloads) = mpsc::channel(32);
    let (upload_events, mut uploads) = mpsc::channel(32);
    let mut agent = Agent {
        settings,
        status,
        outbox: None,
        session: None,
        numbering: None,
        pending: VecDeque::new(),
        open_gap: None,
        gaps: Vec::new(),
        offers: HashMap::new(),
        progress,
        last_message: 0,
        watched_until: None,
        shows_from: Instant::now(),
        control_session: None,
        power: None,
        wanted_width: None,
        uploads_of: String::new(),
        chosen: HashMap::new(),
        upload_events,
        lost_at: None,
    };
    let mut housekeeping = tokio::time::interval(HOUSEKEEPING);

    loop {
        // Solo con el hilo libre, para no retrasar las evidencias.
        if requests.capacity() == requests.max_capacity() {
            if let Some(max_width) = agent.wanted_width.take() {
                let _ = requests.try_send(capture::Request::Thumbnail { max_width });
            }
        }
        let next = agent.session.as_ref().map(|s| s.next_capture);
        tokio::select! {
            command = commands.recv() => match command {
                Some(command) => agent.on_command(command),
                None => break,
            },
            Some(event) = events.recv() => agent.on_link(event),
            Some((id, update)) = downloads.recv() => agent.on_progress(&id, update),
            Some(event) = uploads.recv() => agent.on_upload(event),
            Some(taken) = shots.recv() => match taken {
                Taken::Evidence(shot) => agent.on_shot(shot),
                Taken::Thumbnail(image) => agent.on_thumbnail(image),
            },
            () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                if let Some(s) = agent.session.as_mut() {
                    s.next_capture += s.interval;
                    // Si hay una captura en curso, esta se salta.
                    let _ = requests.try_send(capture::Request::Evidence {
                        session_id: s.id.clone(),
                        quality: s.quality,
                    });
                }
            }
            _ = housekeeping.tick() => {
                let expired = agent
                    .session
                    .as_ref()
                    .is_some_and(|s| Instant::now() >= s.ends_at + DEADLINE_GRACE);
                if expired {
                    warn!("venció el reloj local: se deja de grabar");
                    agent.stop_recording();
                }
                agent.send_pending(true);
                agent.run_power();
                if agent.watched_until.is_some_and(|at| Instant::now() >= at) {
                    agent.stop_watching();
                }
                if agent
                    .control_session
                    .as_ref()
                    .is_some_and(|c| Instant::now() >= c.until)
                {
                    agent.stop_control();
                }
                let abandoned = agent
                    .lost_at
                    .is_some_and(|at| at.elapsed() >= agent.settings.lock_grace);
                if abandoned && agent.status.borrow().lock.is_some() {
                    warn!("sin servidor: se desbloquea el equipo");
                    agent.status.send_modify(|st| st.lock = None);
                }
            }
        }
    }
    agent.stop_control();
    link.abort();
    Ok(())
}
