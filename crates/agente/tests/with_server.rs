//! El agente real contra el servidor real, con una pantalla simulada.

#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aula_agente::{run, Command, Settings, Status};
use aula_captura::{Capturador, ErrorCaptura, Frame, Geometria};
use aula_protocolo::quic;
use aula_seguridad::Ca;
use aula_servidor::net::Hub;
use aula_servidor::sessions::SessionParams;
use aula_servidor::{evidence, Server};
use quinn::Endpoint;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(25);

/// Cambia de color en cada captura y puede simular el escritorio seguro.
struct FakeScreen {
    taken: u8,
    blocked: std::ops::Range<u8>,
}

impl Capturador for FakeScreen {
    fn geometria(&mut self) -> Result<Geometria, ErrorCaptura> {
        Ok(Geometria {
            izquierda: 0,
            arriba: 0,
            ancho: 8,
            alto: 8,
        })
    }

    fn capturar(&mut self) -> Result<Frame, ErrorCaptura> {
        self.taken += 1;
        if self.blocked.contains(&self.taken) {
            return Err(ErrorCaptura::EscritorioSeguro);
        }
        Ok(Frame {
            bgra: vec![self.taken.wrapping_mul(40); 8 * 8 * 4],
            ancho: 8,
            alto: 8,
            monitor: None,
        })
    }
}

struct Running {
    hub: Arc<Hub>,
    server: Arc<Server>,
    endpoint: Endpoint,
}

async fn start_server(ca: &Ca, data: &Path, address: SocketAddr) -> Running {
    let identity = ca.issue_server().unwrap();
    let endpoint = quic::server_endpoint(identity.server_tls().unwrap(), address).unwrap();
    let server = Arc::new(Server::open(data).await.unwrap());
    let hub = Hub::new(server.clone(), "prueba".into(), "A1".into());
    tokio::spawn(hub.clone().serve(endpoint.clone()));
    Running {
        hub,
        server,
        endpoint,
    }
}

struct Student {
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<Status>,
}

fn start_agent(ca: &Ca, address: SocketAddr, blocked: std::ops::Range<u8>) -> Student {
    let tls = ca.issue_agent("pc-01").unwrap().client_tls().unwrap();
    let (commands, command_rx) = mpsc::channel(4);
    let (status_tx, status) = watch::channel(Status::default());
    let screen = Box::new(FakeScreen { taken: 0, blocked });
    tokio::spawn(run(
        tls,
        Settings::new(address),
        screen,
        command_rx,
        status_tx,
    ));
    Student { commands, status }
}

impl Student {
    async fn until(&mut self, what: &str, test: impl Fn(&Status) -> bool) -> Status {
        let result = timeout(WAIT, self.status.wait_for(|s| test(s))).await;
        result
            .unwrap_or_else(|_| panic!("no llegó: {what}"))
            .unwrap()
            .clone()
    }

    async fn submit(&self, code: &str, full_name: &str) {
        let command = Command::Submit {
            code: code.into(),
            full_name: full_name.into(),
        };
        self.commands.send(command).await.unwrap();
    }

    async fn register(&mut self, running: &Running) {
        self.until("conexión", |s| s.connected).await;
        running.hub.request_registration("pc-01").await.unwrap();
        self.until("formulario", |s| s.form.is_some()).await;
        self.submit("2024-017", "Ana Ruiz Quispe").await;
        self.until("registro", |s| s.form.is_none() && s.participant.is_some())
            .await;
    }
}

fn params(duration_ms: i64) -> SessionParams {
    SessionParams {
        duration_ms,
        capture_interval_ms: 1_000,
        jpeg_quality: 70,
    }
}

/// Espera al sellado y verifica la carpeta.
async fn sealed_report(running: &Running, session_id: &str) -> evidence::Report {
    for _ in 0..100 {
        let session = running.server.session(session_id).await.unwrap().unwrap();
        if session.sealed_at.is_some() {
            let folder = running.server.folder_of(&session);
            return evidence::verify(&folder, &running.server.public_key()).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("la sesión no se selló");
}

#[tokio::test(flavor = "multi_thread")]
async fn form_session_captures_and_gap() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    // La segunda captura cae en el escritorio seguro.
    let mut student = start_agent(&ca, address, 2..3);
    student.until("conexión", |s| s.connected).await;

    running.hub.request_registration("pc-01").await.unwrap();
    student.until("formulario", |s| s.form.is_some()).await;
    student.submit("2024-017", "Ana").await;
    let rejected = student
        .until("rechazo", |s| {
            s.form.as_ref().is_some_and(|f| !f.error.is_empty())
        })
        .await;
    assert!(rejected.participant.is_none());
    student.submit("2024-017", "Ana Ruiz Quispe").await;
    let status = student.until("registro", |s| s.form.is_none()).await;
    assert_eq!(status.participant.unwrap().code, "2024-017");

    let session = running
        .hub
        .start_session("pc-01", params(3_500), "docente")
        .await
        .unwrap();
    student.until("grabación", |s| s.recording.is_some()).await;
    student.until("fin", |s| s.recording.is_none()).await;

    let report = sealed_report(&running, &session.id).await;
    assert_eq!(report.problems, Vec::<String>::new());
    // Instantes 0, 1, 2 y 3 s; el segundo es un hueco.
    assert_eq!((report.captures, report.gaps), (3, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_a_server_restart_and_delivers_deferred_captures() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let first = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = first.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.register(&first).await;
    let session = first
        .hub
        .start_session("pc-01", params(60_000), "docente")
        .await
        .unwrap();
    student.until("grabación", |s| s.recording.is_some()).await;

    first.endpoint.close(0u32.into(), b"reinicio");
    first.endpoint.wait_idle().await;
    student.until("desconexión", |s| !s.connected).await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    // El alumno sigue viendo que se le graba.
    assert!(student.status.borrow().recording.is_some());
    drop(first);

    let second = start_server(&ca, dir.path(), address).await;
    student.until("reconexión", |s| s.connected).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    second.hub.stop("pc-01", "docente").await.unwrap();
    student.until("fin", |s| s.recording.is_none()).await;

    let report = sealed_report(&second, &session.id).await;
    assert_eq!(report.problems, Vec::<String>::new());
    assert!(report.deferred >= 2, "{report:?}");
    assert!(report.captures >= 4, "{report:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_network_it_stops_when_the_local_clock_expires() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.register(&running).await;
    running
        .hub
        .start_session("pc-01", params(4_000), "docente")
        .await
        .unwrap();
    let status = student.until("grabación", |s| s.recording.is_some()).await;
    let ends_at = status.recording.unwrap().ends_at;
    running.endpoint.close(0u32.into(), b"corte");

    student.until("fin local", |s| s.recording.is_none()).await;
    let late = tokio::time::Instant::now().saturating_duration_since(ends_at);
    assert!(late <= Duration::from_secs(5), "{late:?}");
}
