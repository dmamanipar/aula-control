//! Servicio de red: conecta los agentes (QUIC con mTLS) con el motor de sesiones.
//!
//! La identidad de un equipo es el nombre de su certificado; lo que el agente
//! declare en `AgentHello` es solo informativo.
//!
//! El cerrojo de [`Hub`] se mantiene mientras se cambia el estado y se encola el aviso,
//! para que un agente nunca reciba órdenes en un orden distinto al aplicado.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aula_protocolo::quic::{self, FramedRecv, FramedSend};
use aula_protocolo::v1::{
    self, envelope::Body, Envelope, RegistrationRequest, RegistrationResult, ServerWelcome,
};
use aula_protocolo::Channel;
use quinn::{Connection, Endpoint, Incoming, VarInt};
use tokio::sync::{mpsc, Mutex};
use tracing::{info, warn};

use crate::registration::Participant;
use crate::sessions::{CaptureInput, SessionParams};
use crate::{now_ms, Server, ServerError, Session};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CLOCK_PERIOD: Duration = Duration::from_millis(200);
const RESYNC_PERIOD: Duration = Duration::from_secs(20);
const OUTBOX: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("el equipo {0} no está conectado")]
    NotConnected(String),
    #[error("el equipo {0} tiene el formulario sin completar")]
    PendingForm(String),
    #[error(transparent)]
    Server(#[from] ServerError),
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

#[derive(Debug, Default)]
struct State {
    agents: HashMap<String, Agent>,
    /// Equipos a los que se pidió el formulario y aún no lo completaron.
    pending_forms: HashSet<String>,
    next_generation: u64,
}

impl State {
    fn send(&self, host: &str, body: Body) {
        if let Some(agent) = self.agents.get(host) {
            agent.send(0, body);
        }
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
        Arc::new(Self {
            server,
            server_name,
            classroom,
            state: Mutex::default(),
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
        let state = self.state.lock().await;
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
        if resync {
            for session in self.server.live_sessions().await? {
                state.send(&session.host, session_time(&session, 0));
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

        let media = tokio::spawn(
            self.clone()
                .receive_media(host.to_owned(), connection.clone()),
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
        writer.abort();
        let mut state = self.state.lock().await;
        if state
            .agents
            .get(host)
            .is_some_and(|a| a.generation == generation)
        {
            state.agents.remove(host);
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
        if let Some(old) = state.agents.insert(host.to_owned(), agent) {
            old.connection
                .close(VarInt::from_u32(3), b"reemplazada por otra conexion");
        }
        Ok(generation)
    }

    async fn handle(
        &self,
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
            _ => {}
        }
        Ok(())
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

    async fn store(&self, host: &str, message: Envelope) {
        let Some(Body::Capture(capture)) = message.body else {
            return;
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
        let state = self.state.lock().await;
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
        let state = self.state.lock().await;
        let live = self.live(host).await?;
        let session = self.server.stop(&live.id, actor, now_ms()).await?;
        state.send(
            host,
            session_end(&session, v1::session_end::Reason::StoppedByTeacher),
        );
        Ok(session)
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
        let names: BTreeSet<&String> = state.agents.keys().chain(live.keys()).collect();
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
            });
        }
        Ok(out)
    }
}
