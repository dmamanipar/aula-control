//! Servidor y agentes simulados sobre QUIC real con mTLS en 127.0.0.1.

#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use aula_protocolo::quic::{self, FramedRecv, FramedSend};
use aula_protocolo::v1::{self, envelope::Body};
use aula_protocolo::Channel;
use aula_seguridad::{Ca, Identity, Role, SERVER_NAME};
use aula_servidor::net::{CommandError, Hub};
use aula_servidor::sessions::SessionParams;
use aula_servidor::{evidence, now_ms, Server};
use quinn::{Connection, Endpoint};
use time::OffsetDateTime;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(15);
const PARAMS: SessionParams = SessionParams {
    duration_ms: 60_000,
    capture_interval_ms: 10_000,
    jpeg_quality: 70,
};

struct Classroom {
    _dir: tempfile::TempDir,
    ca: Ca,
    server: Arc<Server>,
    hub: Arc<Hub>,
    address: SocketAddr,
    endpoint: Endpoint,
}

async fn classroom() -> Classroom {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let tls = ca.issue_server().unwrap().server_tls().unwrap();
    let endpoint = quic::server_endpoint(tls, "127.0.0.1:0".parse().unwrap()).unwrap();
    let address = endpoint.local_addr().unwrap();
    let server = Arc::new(Server::open(dir.path()).await.unwrap());
    let hub = Hub::new(server.clone(), "prueba".into(), "A1".into());
    tokio::spawn(hub.clone().serve(endpoint.clone()));
    Classroom {
        _dir: dir,
        ca,
        server,
        hub,
        address,
        endpoint,
    }
}

struct Agent {
    _endpoint: Endpoint,
    connection: Connection,
    control: FramedSend,
    incoming: FramedRecv,
}

impl Agent {
    /// Conecta, saluda y devuelve la bienvenida; falla si el TLS no se acepta.
    async fn try_connect(
        identity: &Identity,
        address: SocketAddr,
    ) -> Result<(Self, v1::ServerWelcome), Box<dyn std::error::Error>> {
        let endpoint = quic::client_endpoint(identity.client_tls()?, address)?;
        let connection = endpoint.connect(address, SERVER_NAME)?.await?;
        let (send, recv) = connection.open_bi().await?;
        let mut control = FramedSend::new(send, Channel::Control);
        let incoming = FramedRecv::new(recv, Channel::Control);
        let hello = Body::AgentHello(v1::AgentHello::default());
        control.send(&quic::envelope(1, now_ms(), hello)).await?;
        let mut agent = Self {
            _endpoint: endpoint,
            connection,
            control,
            incoming,
        };
        let first = timeout(WAIT, agent.incoming.recv()).await??;
        match first.and_then(|e| e.body) {
            Some(Body::ServerWelcome(welcome)) => Ok((agent, welcome)),
            other => Err(format!("se esperaba la bienvenida: {other:?}").into()),
        }
    }

    async fn connect(class: &Classroom, host: &str) -> (Self, v1::ServerWelcome) {
        let identity = class.ca.issue_agent(host).unwrap();
        Self::try_connect(&identity, class.address).await.unwrap()
    }

    async fn send(&mut self, body: Body) {
        let message = quic::envelope(9, now_ms(), body);
        self.control.send(&message).await.unwrap();
    }

    async fn next(&mut self) -> Body {
        let message = timeout(WAIT, self.incoming.recv()).await.unwrap().unwrap();
        message.unwrap().body.unwrap()
    }

    async fn submit(&mut self, code: &str, full_name: &str) -> v1::RegistrationResult {
        self.send(Body::RegistrationSubmit(v1::RegistrationSubmit {
            code: code.into(),
            full_name: full_name.into(),
        }))
        .await;
        match self.next().await {
            Body::RegistrationResult(result) => result,
            other => panic!("se esperaba el resultado: {other:?}"),
        }
    }

    async fn register(&mut self, class: &Classroom, host: &str) {
        class.hub.request_registration(host).await.unwrap();
        assert!(matches!(self.next().await, Body::RegistrationRequest(_)));
        assert!(self.submit("A-1", "Ana Ruiz").await.accepted);
    }

    async fn session_start(&mut self) -> v1::SessionStart {
        match self.next().await {
            Body::SessionStart(start) => start,
            other => panic!("se esperaba SessionStart: {other:?}"),
        }
    }

    /// Envía una captura por un stream de medios y espera el acuse.
    async fn capture(&mut self, session_id: &str, seq: u64) -> v1::CaptureAck {
        let stream = self.connection.open_uni().await.unwrap();
        let mut media = FramedSend::new(stream, Channel::Media);
        let capture = v1::Capture {
            session_id: session_id.into(),
            seq,
            captured_at_client_ms: now_ms(),
            format: v1::ImageFormat::Jpeg.into(),
            data: vec![0xFF, 0xD8, 0xFF, 0xE0, 1],
            ..Default::default()
        };
        let message = quic::envelope(seq, now_ms(), Body::Capture(capture));
        media.send(&message).await.unwrap();
        match self.next().await {
            Body::CaptureAck(ack) => ack,
            other => panic!("se esperaba el acuse: {other:?}"),
        }
    }
}

#[tokio::test]
async fn full_flow_over_the_network() {
    let class = classroom().await;
    let (mut agent, welcome) = Agent::connect(&class, "pc-01").await;
    assert_eq!(welcome.classroom, "A1");
    assert!(welcome.participant.is_none());

    // Sin que el servidor lo pida no se admite un registro.
    assert!(!agent.submit("A-1", "Ana Ruiz").await.accepted);

    class.hub.request_registration("pc-01").await.unwrap();
    assert!(matches!(agent.next().await, Body::RegistrationRequest(_)));
    assert!(matches!(
        class.hub.start_session("pc-01", PARAMS, "docente").await,
        Err(CommandError::PendingForm(_))
    ));
    let rejected = agent.submit("A-1", "Ana").await;
    assert!(!rejected.accepted && !rejected.reason.is_empty());
    assert!(agent.submit("A-1", "Ana Ruiz").await.accepted);

    class
        .hub
        .start_session("pc-01", PARAMS, "docente")
        .await
        .unwrap();
    let start = agent.session_start().await;
    assert!(!start.resumed);
    assert!((55_000..=60_000).contains(&start.remaining_ms));

    let ack = agent.capture(&start.session_id, 1).await;
    assert_eq!(
        ack.sha256,
        evidence::sha256_hex(&[0xFF, 0xD8, 0xFF, 0xE0, 1])
    );

    class.hub.extend("pc-01", 30_000, "docente").await.unwrap();
    match agent.next().await {
        Body::SessionTime(t) => {
            assert_eq!(t.extended_by_ms, 30_000);
            assert!((80_000..=90_000).contains(&t.remaining_ms));
        }
        other => panic!("se esperaba SessionTime: {other:?}"),
    }

    class.hub.stop("pc-01", "docente").await.unwrap();
    assert!(matches!(
        agent.next().await,
        Body::SessionEnd(e) if e.reason() == v1::session_end::Reason::StoppedByTeacher
    ));
}

#[tokio::test]
async fn a_rejected_capture_is_reported_to_the_agent() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    let ack = agent.capture("no-existe", 1).await;
    assert!(ack.sha256.is_empty());
    assert!(!ack.rejected_reason.is_empty());
}

#[tokio::test]
async fn the_clock_tells_the_agent_when_time_is_up() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    agent.register(&class, "pc-01").await;
    let params = SessionParams {
        duration_ms: 500,
        ..PARAMS
    };
    class
        .hub
        .start_session("pc-01", params, "docente")
        .await
        .unwrap();
    agent.session_start().await;
    assert!(matches!(
        agent.next().await,
        Body::SessionEnd(e) if e.reason() == v1::session_end::Reason::TimeUp
    ));
}

#[tokio::test]
async fn reconnecting_resumes_the_live_session() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    agent.register(&class, "pc-01").await;
    let session = class
        .hub
        .start_session("pc-01", PARAMS, "docente")
        .await
        .unwrap();
    agent.session_start().await;
    agent.connection.close(0u32.into(), b"corte");

    // Se amplía mientras el equipo está fuera.
    class.hub.extend("pc-01", 30_000, "docente").await.unwrap();
    let (mut again, welcome) = Agent::connect(&class, "pc-01").await;
    let resumed = welcome.active_session.unwrap();
    assert!(resumed.resumed);
    assert_eq!(resumed.session_id, session.id);
    assert_eq!(resumed.ends_at_server_ms, session.ends_at + 30_000);
    assert_eq!(welcome.participant.unwrap().code, "A-1");
    again.capture(&session.id, 1).await;
}

#[tokio::test]
async fn a_pending_form_is_sent_again_after_reconnecting() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    class.hub.request_registration("pc-01").await.unwrap();
    assert!(matches!(agent.next().await, Body::RegistrationRequest(_)));
    agent.connection.close(0u32.into(), b"corte");
    let (mut again, _) = Agent::connect(&class, "pc-01").await;
    assert!(matches!(again.next().await, Body::RegistrationRequest(_)));
}

#[tokio::test]
async fn foreign_expired_and_server_certificates_are_rejected() {
    let class = classroom().await;
    let other = tempfile::tempdir().unwrap();
    let foreign_ca = Ca::create(other.path()).unwrap();
    let now = OffsetDateTime::now_utc();
    let day = time::Duration::days(1);
    let expired = class
        .ca
        .issue(Role::Agent, "pc-01", now - day * 3, now - day * 2)
        .unwrap();
    let identities = [
        ("otra CA", foreign_ca.issue_agent("pc-01").unwrap()),
        ("caducado", expired),
        ("de servidor", class.ca.issue_server().unwrap()),
    ];
    for (name, identity) in identities {
        let result = Agent::try_connect(&identity, class.address).await;
        assert!(result.is_err(), "se aceptó un certificado {name}");
    }
    assert!(class.hub.hosts().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_agent_rejects_an_impostor_server() {
    let class = classroom().await;
    let other = tempfile::tempdir().unwrap();
    let foreign_ca = Ca::create(other.path()).unwrap();
    let identity = foreign_ca.issue_agent("pc-01").unwrap();
    assert!(Agent::try_connect(&identity, class.address).await.is_err());
}

#[tokio::test]
async fn an_oversized_message_closes_the_connection() {
    let class = classroom().await;
    let identity = class.ca.issue_agent("pc-01").unwrap();
    let endpoint = quic::client_endpoint(identity.client_tls().unwrap(), class.address).unwrap();
    let connection = endpoint
        .connect(class.address, SERVER_NAME)
        .unwrap()
        .await
        .unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    // Anuncia 100 MiB y no envía nada más: debe cortarse sin esperar el cuerpo.
    send.write_all(&[0x80, 0x80, 0x80, 0x32]).await.unwrap();
    timeout(Duration::from_secs(5), connection.closed())
        .await
        .unwrap();
}

#[tokio::test]
async fn shutting_down_the_endpoint_keeps_the_session() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    agent.register(&class, "pc-01").await;
    class
        .hub
        .start_session("pc-01", PARAMS, "docente")
        .await
        .unwrap();
    class.endpoint.close(0u32.into(), b"detenido");
    class.endpoint.wait_idle().await;
    assert!(class.server.live_session("pc-01").await.unwrap().is_some());
}

#[tokio::test]
async fn what_the_teacher_does_stays_in_the_evidence() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    agent.register(&class, "pc-01").await;
    // Bloqueado antes de empezar: consta desde el inicio de la sesión.
    class.hub.set_lock("pc-01", Some("Atiendan")).await.unwrap();
    let session = class
        .hub
        .start_session("pc-01", PARAMS, "docente")
        .await
        .unwrap();
    class.hub.set_lock("pc-01", None).await.unwrap();
    class.hub.view("pc-01", 320).await.unwrap();
    class.hub.input("pc-01", Vec::new()).await.unwrap();
    class.hub.input("pc-01", Vec::new()).await.unwrap();
    class.hub.stop("pc-01", "docente").await.unwrap();

    let audit = class.server.audit(&session.id).await.unwrap();
    let count = |action: &str| audit.iter().filter(|e| e.action == action).count();
    for action in ["lock", "view", "control"] {
        assert_eq!(count(&format!("{action}_start")), 1, "{audit:?}");
        assert_eq!(count(&format!("{action}_end")), 1, "{audit:?}");
    }
}

#[tokio::test]
async fn asking_for_a_file_again_does_not_multiply_the_transfers() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    let source = class._dir.path().join("a.bin");
    std::fs::write(&source, vec![1; 1000]).unwrap();
    let (info, _) = class
        .hub
        .offer_file(&["pc-01".into()], &source)
        .await
        .unwrap();
    for _ in 0..20 {
        agent
            .send(Body::FileRequest(v1::FileRequest {
                file_id: info.id.clone(),
                offset: 0,
            }))
            .await;
    }
    let first = timeout(WAIT, agent.connection.accept_uni()).await.unwrap();
    let mut first = FramedRecv::new(first.unwrap(), Channel::File);
    // El envío sigue en curso hasta que el equipo termina de leerlo.
    let second = timeout(Duration::from_millis(500), agent.connection.accept_uni()).await;
    assert!(second.is_err(), "hubo más de un envío");
    while first.recv().await.unwrap().is_some() {}
}

#[tokio::test]
async fn losing_the_connection_during_a_session_leaves_a_trace() {
    let class = classroom().await;
    let (mut agent, _) = Agent::connect(&class, "pc-01").await;
    agent.register(&class, "pc-01").await;
    let session = class
        .hub
        .start_session("pc-01", PARAMS, "docente")
        .await
        .unwrap();
    let manifest = class.server.folder_of(&session).join("manifiesto.jsonl");
    let wait_for = |text: &'static str| {
        let manifest = manifest.clone();
        async move {
            timeout(WAIT, async {
                while !std::fs::read_to_string(&manifest)
                    .unwrap_or_default()
                    .contains(text)
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("no se anotó: {text}"));
        }
    };
    // Como si el alumno cerrara el programa.
    agent.connection.close(0u32.into(), b"cerrado");
    wait_for("conexión perdida").await;
    let _again = Agent::connect(&class, "pc-01").await;
    wait_for("equipo reconectado").await;
}
