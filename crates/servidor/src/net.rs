//! Servicio de red: conecta los agentes (QUIC con mTLS) con el motor de sesiones.
//!
//! La identidad de un equipo es el nombre de su certificado; lo que el agente
//! declare en `AgentHello` es solo informativo.
//!
//! El cerrojo de [`Hub`] se mantiene mientras se cambia el estado y se encola el aviso,
//! para que un agente nunca reciba órdenes en un orden distinto al aplicado.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aula_protocolo::quic::{self, FramedRecv, FramedSend};
use aula_protocolo::v1::{
    self, envelope::Body, power_action::Action, Envelope, RegistrationRequest, RegistrationResult,
    ServerWelcome,
};
use aula_protocolo::Channel;
use quinn::{Connection, Endpoint, Incoming, VarInt};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{mpsc, Mutex};
use tracing::{info, warn};

use crate::actions::{self, Card, Program};
use crate::deliveries::{self, Collect, DeliveryRequest};
use crate::files::{self, Delivery, FileInfo, Offer};
use crate::registration::Participant;
use crate::sessions::{safe_name, CaptureInput, SessionParams};
use crate::{now_ms, Server, ServerError, Session};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CLOCK_PERIOD: Duration = Duration::from_millis(200);
const RESYNC_PERIOD: Duration = Duration::from_secs(20);
const OUTBOX: usize = 64;
const FILE_BLOCK: usize = 256 * 1024;
/// Antigüedad máxima de una petición o de una miniatura para darlas por vigentes.
const VIEW_TIMEOUT: Duration = Duration::from_secs(10);
/// Sin nuevas peticiones, el equipo retira el control y la vista pasado este tiempo.
const CONTROL_HOLD: Duration = Duration::from_secs(4);
const VIEW_HOLD: Duration = Duration::from_secs(6);
/// Quién consta en la auditoría por las órdenes que no indican autor.
const TEACHER: &str = "docente";
/// Longitud máxima de un mensaje o del texto de bloqueo.
pub const MAX_TEXT_CHARS: usize = 500;
/// Eventos de entrada que se admiten en una sola orden.
pub const MAX_INPUT_BATCH: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("el equipo {0} no está conectado")]
    NotConnected(String),
    #[error("el equipo {0} tiene el formulario sin completar")]
    PendingForm(String),
    #[error("el texto está vacío o supera los 500 caracteres")]
    BadText,
    #[error("el tamaño máximo debe estar entre 1 byte y 2 GB")]
    BadLimit,
    #[error("escriba una dirección web válida (http o https)")]
    BadUrl,
    #[error("ese programa no está en la lista del aula")]
    UnknownProgram,
    #[error("aún no se conoce la tarjeta de red de {0}")]
    UnknownCard(String),
    #[error("no se pudo enviar el encendido: {0}")]
    Wake(std::io::Error),
    #[error("no se pudo preparar el archivo: {0}")]
    File(std::io::Error),
    #[error(transparent)]
    Server(#[from] ServerError),
}

/// Archivo ofrecido y su situación en cada equipo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStatus {
    pub info: FileInfo,
    pub hosts: BTreeMap<String, Delivery>,
}

/// Estado de un equipo para la consola.
#[derive(Debug, PartialEq, Eq)]
pub struct HostStatus {
    pub host: String,
    pub connected: bool,
    pub pending_form: bool,
    pub participant: Option<Participant>,
    pub remaining_ms: Option<i64>,
    /// Capturas guardadas en la sesión en curso.
    pub captures: Option<i64>,
    pub locked: bool,
    /// Archivos recibidos en la entrega abierta, si hay una.
    pub delivered: Option<usize>,
}

/// Imagen reciente de la pantalla de un equipo. No se guarda en disco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
struct View {
    asked: Instant,
    latest: Option<(Instant, Thumbnail)>,
}

#[derive(Debug)]
struct Agent {
    generation: u64,
    outbox: mpsc::Sender<Envelope>,
    connection: Connection,
}

impl Agent {
    /// No bloquea: si el agente no consume, se corta y al reconectar recibe el estado.
    fn send(&self, id: u64, body: Body) {
        if self
            .outbox
            .try_send(quic::envelope(id, now_ms(), body))
            .is_err()
        {
            self.connection.close(VarInt::from_u32(2), b"cola llena");
        }
    }
}

/// Intervención del docente que debe constar en la evidencia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Intervention {
    Control,
    View,
    Lock,
}

impl Intervention {
    fn actions(self) -> (&'static str, &'static str) {
        match self {
            Self::Control => ("control_start", "control_end"),
            Self::View => ("view_start", "view_end"),
            Self::Lock => ("lock_start", "lock_end"),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    agents: HashMap<String, Agent>,
    /// Equipos a los que se pidió el formulario y aún no lo completaron.
    pending_forms: HashSet<String>,
    next_generation: u64,
    /// En orden de envío.
    offers: Vec<Offer>,
    /// Equipos bloqueados y el texto que ven. Se pierde al reiniciar el servidor.
    locks: HashMap<String, String>,
    /// Entrega abierta de cada equipo.
    collects: HashMap<String, Collect>,
    /// Equipos que el docente está mirando.
    views: HashMap<String, View>,
    /// Último envío de control remoto a cada equipo.
    controls: HashMap<String, Instant>,
    /// Intervenciones anotadas y aún abiertas, con la sesión en la que constan.
    noted: HashMap<(String, Intervention), String>,
    /// Envíos en curso (equipo, archivo) y la conexión que los pidió.
    sending: HashMap<(String, String), u64>,
    /// Cuándo se perdió cada equipo que estaba en una sesión.
    lost: HashMap<String, i64>,
    /// Tarjetas de red conocidas, para encender equipos.
    cards: BTreeMap<String, Card>,
}

impl State {
    fn send(&self, host: &str, body: Body) {
        if let Some(agent) = self.agents.get(host) {
            agent.send(0, body);
        }
    }

    fn lock_state(&self, host: &str) -> Body {
        let text = self.locks.get(host);
        Body::Lock(v1::Lock {
            active: text.is_some(),
            text: text.cloned().unwrap_or_default(),
        })
    }

    fn active(&self, host: &str, what: Intervention) -> bool {
        let connected = self.agents.contains_key(host);
        match what {
            Intervention::Control => {
                connected
                    && self
                        .controls
                        .get(host)
                        .is_some_and(|at| at.elapsed() < CONTROL_HOLD)
            }
            Intervention::View => {
                connected
                    && self
                        .views
                        .get(host)
                        .is_some_and(|v| v.asked.elapsed() < VIEW_HOLD)
            }
            Intervention::Lock => self.locks.contains_key(host),
        }
    }

    fn offer(&mut self, file_id: &str) -> Option<&mut Offer> {
        self.offers.iter_mut().find(|o| o.info.id == file_id)
    }
}

#[derive(Debug)]
pub struct Hub {
    server: Arc<Server>,
    server_name: String,
    classroom: String,
    state: Mutex<State>,
}

fn session_start(session: &Session, resumed: bool) -> v1::SessionStart {
    v1::SessionStart {
        session_id: session.id.clone(),
        remaining_ms: session.remaining_ms(now_ms()),
        ends_at_server_ms: session.ends_at,
        capture_interval_ms: u32::try_from(session.capture_interval_ms).unwrap_or(u32::MAX),
        jpeg_quality: u32::try_from(session.jpeg_quality).unwrap_or(100),
        resumed,
    }
}

fn session_time(session: &Session, extended_by_ms: i64) -> Body {
    Body::SessionTime(v1::SessionTime {
        session_id: session.id.clone(),
        remaining_ms: session.remaining_ms(now_ms()),
        extended_by_ms,
    })
}

fn session_end(session: &Session, reason: v1::session_end::Reason) -> Body {
    Body::SessionEnd(v1::SessionEnd {
        session_id: session.id.clone(),
        reason: reason.into(),
    })
}

impl Hub {
    pub fn new(server: Arc<Server>, server_name: String, classroom: String) -> Arc<Self> {
        let state = State {
            cards: actions::cards(server.data_dir()),
            ..State::default()
        };
        Arc::new(Self {
            server,
            server_name,
            classroom,
            state: Mutex::new(state),
        })
    }

    /// Atiende agentes y hace correr el reloj hasta que se cierre `endpoint`.
    pub async fn serve(self: Arc<Self>, endpoint: Endpoint) {
        let clock = tokio::spawn(self.clone().run_clock());
        while let Some(incoming) = endpoint.accept().await {
            tokio::spawn(self.clone().attend(incoming));
        }
        clock.abort();
    }

    async fn run_clock(self: Arc<Self>) {
        let mut interval = tokio::time::interval(CLOCK_PERIOD);
        let mut last_resync = Instant::now();
        loop {
            interval.tick().await;
            let resync = last_resync.elapsed() >= RESYNC_PERIOD;
            if resync {
                last_resync = Instant::now();
            }
            if let Err(e) = self.clock_step(resync).await {
                warn!("reloj: {e}");
            }
        }
    }

    async fn clock_step(&self, resync: bool) -> Result<(), ServerError> {
        let mut state = self.state.lock().await;
        let tick = self.server.tick(now_ms()).await?;
        for session in &tick.expired {
            info!(host = %session.host, "sesión terminada por tiempo");
            state.send(
                &session.host,
                session_end(session, v1::session_end::Reason::TimeUp),
            );
        }
        for id in &tick.sealed {
            info!(session = %id, "evidencia sellada");
        }
        for (id, error) in &tick.errors {
            warn!(session = %id, "no se pudo sellar: {error}");
        }
        self.record(&mut state).await?;
        if resync {
            for session in self.server.live_sessions().await? {
                state.send(&session.host, session_time(&session, 0));
            }
        }
        Ok(())
    }

    /// Pone al día la auditoría: abre o cierra cada intervención en la sesión viva.
    async fn record(&self, state: &mut State) -> Result<(), ServerError> {
        state.controls.retain(|_, at| at.elapsed() < VIEW_TIMEOUT);
        state.views.retain(|_, v| v.asked.elapsed() < VIEW_TIMEOUT);
        let mut pending: HashSet<(String, Intervention)> = state.noted.keys().cloned().collect();
        let controls = state.controls.keys().map(|h| (h, Intervention::Control));
        let views = state.views.keys().map(|h| (h, Intervention::View));
        let locks = state.locks.keys().map(|h| (h, Intervention::Lock));
        pending.extend(
            controls
                .chain(views)
                .chain(locks)
                .map(|(host, what)| (host.clone(), what)),
        );
        if pending.is_empty() {
            return Ok(());
        }
        let live: HashMap<String, String> = self
            .server
            .live_sessions()
            .await?
            .into_iter()
            .map(|s| (s.host, s.id))
            .collect();
        for key in pending {
            let (host, what) = &key;
            let current = live.get(host).filter(|_| state.active(host, *what));
            let previous = state.noted.get(&key);
            if previous == current {
                continue;
            }
            let (start, end) = what.actions();
            if let Some(id) = previous {
                self.server.note(id, TEACHER, end, now_ms()).await?;
                state.noted.remove(&key);
            }
            if let Some(id) = current {
                self.server.note(id, TEACHER, start, now_ms()).await?;
                state.noted.insert(key.clone(), id.clone());
            }
        }
        Ok(())
    }

    async fn attend(self: Arc<Self>, incoming: Incoming) {
        let address = incoming.remote_address();
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(e) => {
                warn!(%address, "conexión rechazada: {e}");
                return;
            }
        };
        let Some(host) =
            quic::peer_certificate(&connection).and_then(|c| aula_seguridad::peer_host_name(&c))
        else {
            connection.close(VarInt::from_u32(1), b"identidad no valida");
            return;
        };
        match self.converse(&host, &connection).await {
            Ok(()) => info!(%host, "equipo desconectado"),
            Err(e) => warn!(%host, "conexión terminada: {e}"),
        }
        connection.close(VarInt::from_u32(0), b"fin");
    }

    async fn converse(
        self: &Arc<Self>,
        host: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (mut send, mut recv, hello) = tokio::time::timeout(HELLO_TIMEOUT, async {
            let (send, recv) = connection.accept_bi().await?;
            let mut recv = FramedRecv::new(recv, Channel::Control);
            let hello = recv.recv().await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                FramedSend::new(send, Channel::Control),
                recv,
                hello,
            ))
        })
        .await??;
        if !matches!(hello.and_then(|e| e.body), Some(Body::AgentHello(_))) {
            return Err("se esperaba AgentHello".into());
        }

        let (outbox, mut queued) = mpsc::channel::<Envelope>(OUTBOX);
        let writer = tokio::spawn(async move {
            while let Some(message) = queued.recv().await {
                if send.send(&message).await.is_err() {
                    break;
                }
            }
        });
        let generation = self.join(host, connection, outbox).await?;
        info!(%host, "equipo conectado");
        let (hub, name, ip) = (
            self.clone(),
            host.to_owned(),
            connection.remote_address().ip(),
        );
        tokio::spawn(async move { hub.remember(&name, ip).await });

        let media = tokio::spawn(
            self.clone()
                .receive_media(host.to_owned(), connection.clone()),
        );
        let uploads = tokio::spawn(
            self.clone()
                .receive_uploads(host.to_owned(), connection.clone()),
        );
        let result = async {
            while let Some(message) = recv.recv().await? {
                self.handle(host, generation, message).await?;
            }
            Ok(())
        }
        .await;

        // No se aborta la tarea de medios: podría quedar a medias entre el manifiesto
        // y la base de datos. Al cerrar la conexión termina sola.
        connection.close(VarInt::from_u32(0), b"fin");
        let _ = media.await;
        let _ = uploads.await;
        writer.abort();
        let mut state = self.state.lock().await;
        if state
            .agents
            .get(host)
            .is_some_and(|a| a.generation == generation)
        {
            state.agents.remove(host);
            // El equipo retira el control y la vista al perder la conexión.
            state.controls.remove(host);
            state.views.remove(host);
            if let Some(session) = self.server.live_session(host).await? {
                let now = now_ms();
                state.lost.insert(host.to_owned(), now);
                self.link_gap(
                    host,
                    &session.id,
                    now,
                    "conexión perdida con el equipo",
                    now,
                )
                .await;
            }
            self.record(&mut state).await?;
        }
        result
    }

    /// Registra la conexión y envía la bienvenida con lo que el equipo debe retomar.
    async fn join(
        &self,
        host: &str,
        connection: &Connection,
        outbox: mpsc::Sender<Envelope>,
    ) -> Result<u64, ServerError> {
        let mut state = self.state.lock().await;
        let participant = self.server.participant(host).await?;
        let live = self.server.live_session(host).await?;
        // Una sesión solo empieza con el equipo conectado: esto es una reconexión.
        // Se anota antes de que lleguen las capturas diferidas.
        if let Some(session) = &live {
            let now = now_ms();
            let from = state.lost.remove(host).unwrap_or(now);
            self.link_gap(host, &session.id, from, "equipo reconectado", now)
                .await;
        }
        state.next_generation += 1;
        let generation = state.next_generation;
        let agent = Agent {
            generation,
            outbox,
            connection: connection.clone(),
        };
        agent.send(
            0,
            Body::ServerWelcome(ServerWelcome {
                server_name: self.server_name.clone(),
                classroom: self.classroom.clone(),
                participant: participant.map(|p| v1::Participant {
                    code: p.code,
                    full_name: p.full_name,
                }),
                active_session: live.map(|s| session_start(&s, true)),
            }),
        );
        if state.pending_forms.contains(host) {
            agent.send(0, Body::RegistrationRequest(RegistrationRequest::default()));
        }
        if let Some(collect) = state.collects.get(host) {
            agent.send(0, Body::FileCollectRequest(collect.message()));
        }
        if state.locks.contains_key(host) {
            agent.send(0, state.lock_state(host));
        }
        // El agente descarta las que ya conoce.
        for offer in state.offers.iter().filter(|o| o.hosts.contains_key(host)) {
            agent.send(0, Body::FileOffer(offer.message()));
        }
        if let Some(old) = state.agents.insert(host.to_owned(), agent) {
            old.connection
                .close(VarInt::from_u32(3), b"reemplazada por otra conexion");
        }
        Ok(generation)
    }

    /// Los cortes se registran, no se ocultan. Un fallo al anotar no corta al equipo.
    async fn link_gap(&self, host: &str, session_id: &str, from: i64, detail: &str, now: i64) {
        let result = self
            .server
            .add_link_gap(host, session_id, from, detail, now)
            .await;
        if let Err(e) = result {
            warn!(%host, "corte no anotado: {e}");
        }
    }

    async fn handle(
        self: &Arc<Self>,
        host: &str,
        generation: u64,
        message: Envelope,
    ) -> Result<(), ServerError> {
        match message.body {
            Some(Body::RegistrationSubmit(form)) => {
                self.submit(host, generation, message.id, form).await?;
            }
            Some(Body::CaptureGap(gap)) => {
                let cause = gap.cause().as_str_name();
                let detail = format!("{cause} {}", gap.detail);
                let result = self
                    .server
                    .add_gap(
                        host,
                        &gap.session_id,
                        gap.from_client_ms,
                        gap.to_client_ms,
                        &detail,
                        now_ms(),
                    )
                    .await;
                if let Err(e) = result {
                    warn!(%host, "hueco no anotado: {e}");
                }
            }
            Some(Body::FileRequest(request)) => {
                self.requested(host, generation, request).await;
            }
            // El alumno anuncia un archivo que quiere entregar.
            Some(Body::FileOffer(offer)) => self.announced(host, offer).await,
            // El agente rechazó lo recibido (huella o tamaño).
            Some(Body::FileError(error)) => {
                warn!(%host, "descarga fallida: {}", error.reason);
                self.mark(host, &error.file_id, Delivery::Failed).await;
            }
            _ => {}
        }
        Ok(())
    }

    async fn mark(&self, host: &str, file_id: &str, delivery: Delivery) {
        let mut state = self.state.lock().await;
        if let Some(entry) = state.offer(file_id).and_then(|o| o.hosts.get_mut(host)) {
            *entry = delivery;
        }
    }

    /// Solo se entrega a quien se le ofreció el archivo.
    async fn requested(self: &Arc<Self>, host: &str, generation: u64, request: v1::FileRequest) {
        let mut state = self.state.lock().await;
        let Some(connection) = state
            .agents
            .get(host)
            .filter(|a| a.generation == generation)
            .map(|a| a.connection.clone())
        else {
            return;
        };
        // Un solo envío a la vez de cada archivo por equipo.
        let key = (host.to_owned(), request.file_id.clone());
        if state.sending.get(&key) == Some(&generation) {
            return;
        }
        let offered = state.offer(&request.file_id).and_then(|offer| {
            if request.offset > offer.info.size {
                return None;
            }
            let entry = offer.hosts.get_mut(host)?;
            *entry = Delivery::Sending;
            Some((offer.info.clone(), offer.copy.clone()))
        });
        let Some((info, copy)) = offered else {
            warn!(%host, "pidió un archivo que no se le ofreció");
            let error = v1::FileError {
                file_id: request.file_id,
                reason: "El archivo ya no está disponible".to_owned(),
            };
            state.send(host, Body::FileError(error));
            return;
        };
        state.sending.insert(key.clone(), generation);
        drop(state);
        let hub = self.clone();
        let host = host.to_owned();
        tokio::spawn(async move {
            let result = transfer(&connection, &info, &copy, request.offset).await;
            let delivery = match result {
                Ok(()) => {
                    info!(%host, file = %info.name, "archivo entregado");
                    Delivery::Delivered
                }
                Err(e) => {
                    warn!(%host, file = %info.name, "envío interrumpido: {e}");
                    Delivery::Failed
                }
            };
            let mut state = hub.state.lock().await;
            // Si el equipo reconectó y volvió a pedirlo, este resultado ya no cuenta.
            if state.sending.get(&key) != Some(&generation) {
                return;
            }
            state.sending.remove(&key);
            if let Some(entry) = state.offer(&info.id).and_then(|o| o.hosts.get_mut(&host)) {
                *entry = delivery;
            }
        });
    }

    async fn announced(&self, host: &str, offer: v1::FileOffer) {
        let mut state = self.state.lock().await;
        let admitted = match state.collects.get_mut(host) {
            Some(collect) => collect.admit(&offer),
            None => Err("no hay ninguna entrega abierta"),
        };
        let reply = match admitted {
            Ok(()) => Body::FileRequest(v1::FileRequest {
                file_id: offer.file_id,
                offset: 0,
            }),
            Err(reason) => {
                warn!(%host, "entrega rechazada: {reason}");
                Body::FileError(v1::FileError {
                    file_id: offer.file_id,
                    reason: reason.to_owned(),
                })
            }
        };
        state.send(host, reply);
    }

    /// Streams de entrega: bidireccionales, posteriores al de control.
    async fn receive_uploads(self: Arc<Self>, host: String, connection: Connection) {
        let mut tasks = tokio::task::JoinSet::new();
        while let Ok((send, recv)) = connection.accept_bi().await {
            let send = FramedSend::new(send, Channel::File);
            let recv = FramedRecv::new(recv, Channel::File);
            tasks.spawn(self.clone().receive_upload(host.clone(), send, recv));
            while tasks.try_join_next().is_some() {}
        }
        while tasks.join_next().await.is_some() {}
    }

    async fn receive_upload(self: Arc<Self>, host: String, send: FramedSend, mut recv: FramedRecv) {
        let Ok(Some(first)) = recv.recv().await else {
            return;
        };
        let Some(first) = first.body else {
            return;
        };
        let file_id = match &first {
            Body::FileChunk(chunk) => chunk.file_id.clone(),
            Body::FileDone(done) => done.file_id.clone(),
            _ => return,
        };
        // Solo lo que se anunció y aceptó, y una única vez.
        let claimed = {
            let mut state = self.state.lock().await;
            state.collects.get_mut(&host).and_then(|c| {
                let incoming = c.files.get_mut(&file_id)?;
                if incoming.receiving || incoming.done {
                    return None;
                }
                incoming.receiving = true;
                Some((c.id.clone(), c.folder.clone(), incoming.clone()))
            })
        };
        let Some((collect_id, folder, incoming)) = claimed else {
            warn!(%host, "envió un archivo no aceptado");
            return;
        };
        let result =
            deliveries::receive(&mut recv, first, &host, &folder, &file_id, &incoming).await;
        {
            let mut state = self.state.lock().await;
            let current = state.collects.get_mut(&host).filter(|c| c.id == collect_id);
            if let Some(collect) = current {
                if result.is_err() {
                    // Libera el cupo para que pueda reintentar.
                    collect.files.remove(&file_id);
                } else if let Some(f) = collect.files.get_mut(&file_id) {
                    f.done = true;
                }
            }
            if let Err(reason) = &result {
                warn!(%host, "entrega fallida: {reason}");
                let error = v1::FileError {
                    file_id: file_id.clone(),
                    reason: reason.clone(),
                };
                state.send(&host, Body::FileError(error));
            }
        }
        if result.is_ok() {
            info!(%host, file = %incoming.name, "entrega recibida");
            deliveries::confirm(send, &file_id, &incoming.sha256).await;
        }
    }

    async fn submit(
        &self,
        host: &str,
        generation: u64,
        id: u64,
        form: v1::RegistrationSubmit,
    ) -> Result<(), ServerError> {
        let mut state = self.state.lock().await;
        let result = if !state.pending_forms.contains(host) {
            Err("El servidor no ha pedido el formulario".to_owned())
        } else {
            match self
                .server
                .register(host, &form.code, &form.full_name, now_ms())
                .await
            {
                Ok(p) => Ok(p),
                Err(e @ (ServerError::Registration(_) | ServerError::SessionInProgress(_))) => {
                    Err(e.to_string())
                }
                Err(e) => return Err(e),
            }
        };
        let reply = match result {
            Ok(p) => {
                state.pending_forms.remove(host);
                info!(%host, code = %p.code, "registrado");
                RegistrationResult {
                    accepted: true,
                    reason: String::new(),
                    participant: Some(v1::Participant {
                        code: p.code,
                        full_name: p.full_name,
                    }),
                }
            }
            Err(reason) => RegistrationResult {
                accepted: false,
                reason,
                participant: None,
            },
        };
        if let Some(agent) = state.agents.get(host) {
            if agent.generation == generation {
                agent.send(id, Body::RegistrationResult(reply));
            }
        }
        Ok(())
    }

    /// Streams unidireccionales de capturas.
    async fn receive_media(self: Arc<Self>, host: String, connection: Connection) {
        while let Ok(stream) = connection.accept_uni().await {
            let mut recv = FramedRecv::new(stream, Channel::Media);
            loop {
                match recv.recv().await {
                    Ok(Some(message)) => self.store(&host, message).await,
                    Ok(None) => break,
                    Err(e) => {
                        warn!(%host, "stream de medios inválido: {e}");
                        connection.close(VarInt::from_u32(4), b"mensaje no valido");
                        return;
                    }
                }
            }
        }
    }

    /// Solo se conserva lo que se pidió hace poco.
    async fn keep_thumbnail(&self, host: &str, image: v1::Thumbnail) {
        if image.format() != v1::ImageFormat::Jpeg {
            return;
        }
        let mut state = self.state.lock().await;
        if let Some(view) = state.views.get_mut(host) {
            if view.asked.elapsed() < VIEW_TIMEOUT {
                let thumbnail = Thumbnail {
                    jpeg: image.data,
                    width: image.width,
                    height: image.height,
                };
                view.latest = Some((Instant::now(), thumbnail));
            }
        }
    }

    async fn store(&self, host: &str, message: Envelope) {
        let capture = match message.body {
            Some(Body::Capture(capture)) => capture,
            Some(Body::Thumbnail(image)) => return self.keep_thumbnail(host, image).await,
            _ => return,
        };
        if capture.format() != v1::ImageFormat::Jpeg {
            warn!(%host, "captura que no es JPEG");
            return;
        }
        let input = CaptureInput {
            session_id: &capture.session_id,
            seq: i64::try_from(capture.seq).unwrap_or(i64::MAX),
            jpeg: &capture.data,
            client_captured_ms: capture.captured_at_client_ms,
            client_sent_ms: message.sent_at_ms,
            deferred: capture.deferred,
        };
        match self.server.add_capture(host, input, now_ms()).await {
            Ok(sha256) => {
                self.acknowledge(host, capture, sha256, String::new()).await;
            }
            Err(
                e @ (ServerError::OutsideSession
                | ServerError::NoLiveSession
                | ServerError::TooManyCaptures
                | ServerError::BadImage),
            ) => {
                warn!(%host, seq = capture.seq, "captura rechazada: {e}");
                let reason = e.to_string();
                self.acknowledge(host, capture, String::new(), reason).await;
            }
            // Fallo pasajero (disco, base de datos): sin acuse, el agente la reenviará.
            Err(e) => warn!(%host, seq = capture.seq, "captura no guardada: {e}"),
        }
    }

    async fn acknowledge(
        &self,
        host: &str,
        capture: v1::Capture,
        sha256: String,
        rejected_reason: String,
    ) {
        let ack = Body::CaptureAck(v1::CaptureAck {
            session_id: capture.session_id,
            seq: capture.seq,
            sha256,
            rejected_reason,
        });
        self.state.lock().await.send(host, ack);
    }

    // --------------------------------------------------------- órdenes del docente

    pub async fn request_registration(&self, host: &str) -> Result<(), CommandError> {
        let mut state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        if self.server.live_session(host).await?.is_some() {
            return Err(ServerError::SessionInProgress(host.to_owned()).into());
        }
        state.pending_forms.insert(host.to_owned());
        state.send(
            host,
            Body::RegistrationRequest(RegistrationRequest::default()),
        );
        Ok(())
    }

    pub async fn start_session(
        &self,
        host: &str,
        params: SessionParams,
        actor: &str,
    ) -> Result<Session, CommandError> {
        let mut state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        if state.pending_forms.contains(host) {
            return Err(CommandError::PendingForm(host.to_owned()));
        }
        let session = self
            .server
            .start_session(host, params, actor, now_ms())
            .await?;
        state.send(host, Body::SessionStart(session_start(&session, false)));
        // Un bloqueo o un control que ya estaban en marcha constan desde el inicio.
        self.record(&mut state).await?;
        Ok(session)
    }

    async fn live(&self, host: &str) -> Result<Session, CommandError> {
        Ok(self
            .server
            .live_session(host)
            .await?
            .ok_or(ServerError::NoLiveSession)?)
    }

    /// Amplía aunque el equipo esté desconectado: se enterará al volver.
    pub async fn extend(
        &self,
        host: &str,
        extra_ms: i64,
        actor: &str,
    ) -> Result<Session, CommandError> {
        let state = self.state.lock().await;
        let live = self.live(host).await?;
        let session = self
            .server
            .extend(&live.id, extra_ms, actor, now_ms())
            .await?;
        state.send(host, session_time(&session, extra_ms));
        Ok(session)
    }

    pub async fn stop(&self, host: &str, actor: &str) -> Result<Session, CommandError> {
        let mut state = self.state.lock().await;
        let live = self.live(host).await?;
        let session = self.server.stop(&live.id, actor, now_ms()).await?;
        state.send(
            host,
            session_end(&session, v1::session_end::Reason::StoppedByTeacher),
        );
        self.record(&mut state).await?;
        Ok(session)
    }

    /// Envía una orden puntual y, si hay sesión, la deja en la auditoría.
    async fn order(&self, host: &str, body: Body, action: &str) -> Result<(), CommandError> {
        let state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        if let Some(session) = self.server.live_session(host).await? {
            self.server
                .note(&session.id, TEACHER, action, now_ms())
                .await?;
        }
        state.send(host, body);
        Ok(())
    }

    /// Reinicia, apaga o cierra sesión tras avisar al alumno. `Unspecified` cancela.
    pub async fn power(
        &self,
        host: &str,
        action: Action,
        delay_s: u32,
    ) -> Result<(), CommandError> {
        let name = match action {
            Action::Reboot => "reboot",
            Action::Shutdown => "shutdown",
            Action::Logoff => "logoff",
            Action::Unspecified => "power_cancel",
        };
        let body = Body::PowerAction(v1::PowerAction {
            action: action.into(),
            delay_s,
            notice: String::new(),
        });
        self.order(host, body, name).await
    }

    pub async fn open_url(&self, host: &str, url: &str) -> Result<(), CommandError> {
        let url = actions::web_address(url).ok_or(CommandError::BadUrl)?;
        let body = Body::OpenUrl(v1::OpenUrl { url });
        self.order(host, body, "open_url").await
    }

    pub fn programs(&self) -> std::io::Result<Vec<Program>> {
        actions::programs(self.server.data_dir())
    }

    /// Abre un programa de la lista del aula, indicado por su nombre en ella.
    pub async fn launch(&self, host: &str, name: &str) -> Result<(), CommandError> {
        let program = self
            .programs()
            .map_err(CommandError::File)?
            .into_iter()
            .find(|p| p.name == name)
            .ok_or(CommandError::UnknownProgram)?;
        let body = Body::LaunchApp(v1::LaunchApp {
            program: program.path,
            args: Vec::new(),
        });
        self.order(host, body, "launch_app").await
    }

    /// Enciende un equipo que se conectó alguna vez.
    pub async fn wake(&self, host: &str) -> Result<(), CommandError> {
        let card = self
            .state
            .lock()
            .await
            .cards
            .get(host)
            .copied()
            .ok_or_else(|| CommandError::UnknownCard(host.to_owned()))?;
        actions::wake(card).map_err(CommandError::Wake)
    }

    /// Recuerda la tarjeta de red de un equipo recién conectado.
    async fn remember(&self, host: &str, address: IpAddr) {
        let found = tokio::task::spawn_blocking(move || actions::lookup(address)).await;
        let Ok(Some(card)) = found else {
            return;
        };
        let mut state = self.state.lock().await;
        if state.cards.insert(host.to_owned(), card) != Some(card) {
            if let Err(e) = actions::save_cards(self.server.data_dir(), &state.cards) {
                warn!(%host, "no se pudo guardar la tarjeta de red: {e}");
            }
        }
    }

    /// Bloquea (`Some(texto)`) o desbloquea. Desbloquear se admite aunque el equipo
    /// no esté conectado.
    pub async fn set_lock(&self, host: &str, text: Option<&str>) -> Result<(), CommandError> {
        let text = text.map(checked_text).transpose()?;
        let mut state = self.state.lock().await;
        match text {
            Some(text) => {
                if !state.agents.contains_key(host) {
                    return Err(CommandError::NotConnected(host.to_owned()));
                }
                state.locks.insert(host.to_owned(), text);
            }
            None => {
                state.locks.remove(host);
            }
        }
        let message = state.lock_state(host);
        state.send(host, message);
        self.record(&mut state).await?;
        Ok(())
    }

    pub async fn send_message(&self, host: &str, text: &str) -> Result<(), CommandError> {
        let text = checked_text(text)?;
        let state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        state.send(host, Body::TextMessage(v1::TextMessage { text }));
        Ok(())
    }

    /// Copia el archivo y lo ofrece a los equipos conectados de `hosts`.
    /// Devuelve los que no estaban conectados.
    pub async fn offer_file(
        &self,
        hosts: &[String],
        source: &Path,
    ) -> Result<(FileInfo, Vec<String>), CommandError> {
        let folder = self.server.data_dir().join("archivos");
        let source = source.to_owned();
        let (info, copy) = tokio::task::spawn_blocking(move || files::import(&source, &folder))
            .await
            .map_err(|e| CommandError::File(std::io::Error::other(e)))?
            .map_err(CommandError::File)?;
        let mut state = self.state.lock().await;
        let (connected, missing): (Vec<String>, Vec<String>) = hosts
            .iter()
            .cloned()
            .partition(|h| state.agents.contains_key(h));
        let offer = Offer {
            info: info.clone(),
            copy,
            hosts: connected
                .iter()
                .map(|h| (h.clone(), Delivery::Offered))
                .collect(),
        };
        for host in &connected {
            state.send(host, Body::FileOffer(offer.message()));
        }
        state.offers.push(offer);
        Ok((info, missing))
    }

    /// Pide una entrega a los equipos conectados. Devuelve los que no lo estaban.
    pub async fn request_delivery(
        &self,
        hosts: &[String],
        mut request: DeliveryRequest,
    ) -> Result<Vec<String>, CommandError> {
        request.instructions = checked_text(&request.instructions)?;
        if request.max_total_bytes == 0 || request.max_total_bytes > deliveries::MAX_BYTES {
            return Err(CommandError::BadLimit);
        }
        request.extensions = request
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Local::now();
        let root = self
            .server
            .data_dir()
            .join("entregas")
            .join(now.format("%Y-%m-%d").to_string())
            .join(format!("{}_{}", now.format("%H%M%S"), &id[..8]));
        let mut state = self.state.lock().await;
        let mut missing = Vec::new();
        for host in hosts {
            if !state.agents.contains_key(host) {
                missing.push(host.clone());
                continue;
            }
            let who = match self.server.participant(host).await? {
                Some(p) => format!("{}_{}", safe_name(&p.code, 30), safe_name(&p.full_name, 60)),
                None => "sin_registro".to_owned(),
            };
            let collect = Collect {
                id: id.clone(),
                request: request.clone(),
                folder: root.join(format!("{}_{who}", safe_name(host, 30))),
                files: BTreeMap::new(),
            };
            state.send(host, Body::FileCollectRequest(collect.message()));
            state.collects.insert(host.clone(), collect);
        }
        Ok(missing)
    }

    pub async fn close_delivery(&self, host: &str) {
        let mut state = self.state.lock().await;
        if state.collects.remove(host).is_some() {
            let closed = v1::FileCollectRequest::default();
            state.send(host, Body::FileCollectRequest(closed));
        }
    }

    /// Pide una imagen nueva y devuelve la última recibida, si es reciente.
    /// El docente lo llama repetidamente mientras mira; al dejar de hacerlo, el
    /// equipo retira el aviso.
    pub async fn view(
        &self,
        host: &str,
        max_width: u32,
    ) -> Result<Option<Thumbnail>, CommandError> {
        let mut state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        let now = Instant::now();
        let view = state.views.entry(host.to_owned()).or_insert_with(|| {
            info!(%host, "el docente empieza a ver la pantalla");
            View {
                asked: now,
                latest: None,
            }
        });
        if view.asked.elapsed() >= VIEW_TIMEOUT {
            info!(%host, "el docente vuelve a ver la pantalla");
            view.latest = None;
        }
        let starting = view.asked == now || view.asked.elapsed() >= VIEW_HOLD;
        view.asked = now;
        let latest = view
            .latest
            .as_ref()
            .filter(|(at, _)| at.elapsed() < VIEW_TIMEOUT)
            .map(|(_, thumbnail)| thumbnail.clone());
        // Consta antes de pedir la imagen.
        if starting {
            self.record(&mut state).await?;
        }
        state.send(
            host,
            Body::ThumbnailRequest(v1::ThumbnailRequest { max_width }),
        );
        Ok(latest)
    }

    /// Control remoto: reenvía teclado y ratón. Una lista vacía solo mantiene el
    /// control; al dejar de llamar, el equipo lo da por soltado.
    pub async fn input(
        &self,
        host: &str,
        events: Vec<v1::input_event::Event>,
    ) -> Result<(), CommandError> {
        let mut state = self.state.lock().await;
        if !state.agents.contains_key(host) {
            return Err(CommandError::NotConnected(host.to_owned()));
        }
        let starting = !state.active(host, Intervention::Control);
        state.controls.insert(host.to_owned(), Instant::now());
        if starting {
            info!(%host, "el docente toma el control");
            // Si no puede constar en la evidencia, no se envía nada.
            if let Err(e) = self.record(&mut state).await {
                state.controls.remove(host);
                return Err(e.into());
            }
        }
        let Some(agent) = state.agents.get(host) else {
            return Ok(());
        };
        if events.is_empty() {
            agent.send(0, Body::InputEvent(v1::InputEvent { event: None }));
        }
        for event in events.into_iter().take(MAX_INPUT_BATCH) {
            // Con la cola cargada se pierden movimientos, no la conexión.
            let moving = matches!(event, v1::input_event::Event::Move(_));
            if moving && agent.outbox.capacity() < OUTBOX / 2 {
                continue;
            }
            agent.send(0, Body::InputEvent(v1::InputEvent { event: Some(event) }));
        }
        Ok(())
    }

    pub async fn files(&self) -> Vec<FileStatus> {
        let state = self.state.lock().await;
        state
            .offers
            .iter()
            .map(|o| FileStatus {
                info: o.info.clone(),
                hosts: o.hosts.clone(),
            })
            .collect()
    }

    /// Equipos conectados o con una sesión viva.
    pub async fn hosts(&self) -> Result<Vec<HostStatus>, ServerError> {
        let state = self.state.lock().await;
        let live: HashMap<String, Session> = self
            .server
            .live_sessions()
            .await?
            .into_iter()
            .map(|s| (s.host.clone(), s))
            .collect();
        // Los apagados con tarjeta conocida también se listan, para encenderlos.
        let names: BTreeSet<&String> = state
            .agents
            .keys()
            .chain(live.keys())
            .chain(state.cards.keys())
            .collect();
        let mut out = Vec::with_capacity(names.len());
        for host in names {
            let participant = self.server.participant(host).await?;
            let captures = match live.get(host) {
                Some(session) => Some(self.server.capture_count(&session.id).await?),
                None => None,
            };
            out.push(HostStatus {
                host: host.clone(),
                connected: state.agents.contains_key(host),
                pending_form: state.pending_forms.contains(host),
                participant,
                remaining_ms: live.get(host).map(|s| s.remaining_ms(now_ms())),
                captures,
                locked: state.locks.contains_key(host),
                delivered: state.collects.get(host).map(Collect::delivered),
            });
        }
        Ok(out)
    }
}

fn checked_text(text: &str) -> Result<String, CommandError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(CommandError::BadText);
    }
    Ok(text.to_owned())
}

/// Envía un archivo por su propio stream y espera a que el equipo lo reciba entero.
async fn transfer(
    connection: &Connection,
    info: &FileInfo,
    copy: &Path,
    mut offset: u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut file = tokio::fs::File::open(copy).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let stream = connection.open_uni().await?;
    // Las capturas y las órdenes van antes que los archivos.
    stream.set_priority(-1)?;
    let mut send = FramedSend::new(stream, Channel::File);
    let mut block = vec![0; FILE_BLOCK];
    loop {
        let read = file.read(&mut block).await?;
        if read == 0 {
            break;
        }
        let chunk = v1::FileChunk {
            file_id: info.id.clone(),
            offset,
            data: block[..read].to_vec(),
        };
        send.send(&quic::envelope(0, now_ms(), Body::FileChunk(chunk)))
            .await?;
        offset += read as u64;
    }
    let done = v1::FileDone {
        file_id: info.id.clone(),
        sha256: info.sha256.clone(),
    };
    send.send(&quic::envelope(0, now_ms(), Body::FileDone(done)))
        .await?;
    send.finish().await?;
    Ok(())
}
