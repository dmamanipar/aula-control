//! Criterios de F-001 que se pueden comprobar sin red ni interfaz.
//! El reloj es simulado: cada operación recibe la hora del servidor.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use aula_servidor::evidence::{self, Report};
use aula_servidor::sessions::{CaptureInput, SessionParams};
use aula_servidor::{now_ms, Server, ServerError, Session};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const PARAMS: SessionParams = SessionParams {
    duration_ms: 2 * MIN,
    capture_interval_ms: 10_000,
    jpeg_quality: 70,
};

fn jpeg(n: u8) -> Vec<u8> {
    vec![0xFF, 0xD8, 0xFF, 0xE0, n]
}

async fn server(dir: &Path) -> Server {
    Server::open(dir).await.unwrap()
}

async fn started(server: &Server, host: &str, at: i64) -> Session {
    server.register(host, "A-1", "Ana Ruiz", at).await.unwrap();
    server
        .start_session(host, PARAMS, "docente", at)
        .await
        .unwrap()
}

/// Envía una captura tomada `age` ms antes de recibirse.
async fn send(
    server: &Server,
    host: &str,
    session: &Session,
    seq: i64,
    now: i64,
    age: i64,
) -> Result<String, ServerError> {
    // Reloj del equipo adelantado 10 minutos: no debe afectar.
    let client_now = now + 10 * MIN;
    let data = jpeg(seq as u8);
    let capture = CaptureInput {
        session_id: &session.id,
        seq,
        jpeg: &data,
        client_captured_ms: client_now - age,
        client_sent_ms: client_now,
        deferred: age > 5_000,
    };
    server.add_capture(host, capture, now).await
}

/// Sesión completa y sellada con tres capturas y un hueco.
async fn sealed(dir: &Path) -> (Server, PathBuf) {
    let server = server(dir).await;
    let session = started(&server, "pc1", T0).await;
    for seq in 1..=3 {
        send(&server, "pc1", &session, seq, T0 + seq * 10_000, 0)
            .await
            .unwrap();
    }
    server
        .add_gap("pc1", &session.id, 0, 4_000, "SECURE_DESKTOP", T0 + 40_000)
        .await
        .unwrap();
    server.tick(T0 + 2 * MIN).await.unwrap();
    let tick = server.tick(T0 + 3 * MIN).await.unwrap();
    assert_eq!(tick.sealed, vec![session.id.clone()]);
    let folder = server.folder_of(&session);
    (server, folder)
}

fn report(server: &Server, folder: &Path) -> Report {
    evidence::verify(folder, &server.public_key()).unwrap()
}

fn images(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jpg"))
        .collect();
    found.sort();
    found
}

#[tokio::test]
async fn c2_c3_no_session_without_valid_registration() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    assert!(server.register("pc1", "", "Ana Ruiz", T0).await.is_err());
    assert!(server.register("pc1", "A-1", "Ana", T0).await.is_err());
    let error = server
        .start_session("pc1", PARAMS, "docente", T0)
        .await
        .unwrap_err();
    assert!(matches!(&error, ServerError::NotRegistered(h) if h == "pc1"));
    assert!(error.to_string().contains("pc1"));
}

#[tokio::test]
async fn c4_session_closes_at_its_time_and_not_before() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    let early = server.tick(T0 + 2 * MIN - 1).await.unwrap();
    assert!(early.expired.is_empty());
    let tick = server.tick(T0 + 2 * MIN).await.unwrap();
    assert_eq!(tick.expired.len(), 1);
    assert_eq!(tick.expired[0].end_reason.as_deref(), Some("time_up"));
    assert!(server.live_session("pc1").await.unwrap().is_none());
    assert!(matches!(
        server
            .extend(&session.id, MIN, "docente", T0 + 2 * MIN)
            .await,
        Err(ServerError::NoLiveSession)
    ));
}

#[tokio::test]
async fn c4_real_clock_closes_within_one_second() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    server
        .register("pc1", "A-1", "Ana Ruiz", now_ms())
        .await
        .unwrap();
    let params = SessionParams {
        duration_ms: 600,
        ..PARAMS
    };
    let session = server
        .start_session("pc1", params, "docente", now_ms())
        .await
        .unwrap();
    let mut closed_at = None;
    let clock = server.run_clock(|tick| {
        if !tick.unwrap().expired.is_empty() {
            closed_at.get_or_insert_with(now_ms);
        }
    });
    let _ = tokio::time::timeout(std::time::Duration::from_millis(1_500), clock).await;
    let late = closed_at.unwrap() - session.ends_at;
    assert!(
        (0..=1_000).contains(&late),
        "cierre con {late} ms de diferencia"
    );
}

#[tokio::test]
async fn c5_two_extensions_add_up_and_are_audited() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    let (a, b) = tokio::join!(
        server.extend(&session.id, 5 * MIN, "docente", T0 + 1_000),
        // En el último milisegundo, antes de que el reloj cierre.
        server.extend(&session.id, MIN, "supervisor", session.ends_at),
    );
    a.unwrap();
    b.unwrap();
    let now = server.session(&session.id).await.unwrap().unwrap();
    assert_eq!(now.ends_at, session.ends_at + 6 * MIN);
    let audit = server.audit(&session.id).await.unwrap();
    let extensions: Vec<_> = audit.iter().filter(|e| e.action == "extend").collect();
    assert_eq!(extensions.len(), 2);
    assert!(extensions
        .iter()
        .any(|e| e.actor == "supervisor" && e.amount_ms == MIN));
}

#[tokio::test]
async fn c6_only_captures_from_inside_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    let end = session.ends_at;
    assert!(matches!(
        send(&server, "pc1", &session, 1, T0 + 1_000, 2_000).await,
        Err(ServerError::OutsideSession)
    ));
    send(&server, "pc1", &session, 2, T0, 0).await.unwrap();
    server.tick(end).await.unwrap();
    // La última captura llega con un poco de latencia, antes del sellado.
    send(&server, "pc1", &session, 3, end + 300, 0)
        .await
        .unwrap();
    assert!(matches!(
        send(&server, "pc1", &session, 4, end + 3_000, 0).await,
        Err(ServerError::OutsideSession)
    ));
    server.tick(end + 10_000).await.unwrap();
    assert!(matches!(
        send(&server, "pc1", &session, 5, end + 11_000, 20_000).await,
        Err(ServerError::NoLiveSession)
    ));
    assert_eq!(report(&server, &server.folder_of(&session)).captures, 2);
}

#[tokio::test]
async fn a_host_cannot_write_into_another_hosts_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    assert!(matches!(
        send(&server, "pc2", &session, 1, T0 + 1_000, 0).await,
        Err(ServerError::NoLiveSession)
    ));
}

#[tokio::test]
async fn c8_deferred_and_resent_captures() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    let first = send(&server, "pc1", &session, 1, T0 + 30_000, 10_000)
        .await
        .unwrap();
    let again = send(&server, "pc1", &session, 1, T0 + 31_000, 11_000)
        .await
        .unwrap();
    assert_eq!(first, again);
    let resumed = server.live_session("pc1").await.unwrap().unwrap();
    assert_eq!(resumed.remaining_ms(T0 + 31_000), 2 * MIN - 31_000);
    server
        .stop(&session.id, "docente", T0 + 40_000)
        .await
        .unwrap();
    server.tick(T0 + 50_000).await.unwrap();
    let report = report(&server, &server.folder_of(&session));
    assert_eq!((report.captures, report.deferred), (1, 1));
    assert_eq!(report.problems, Vec::<String>::new());
}

#[tokio::test]
async fn a_restarted_agent_can_reuse_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    send(&server, "pc1", &session, 1, T0 + 10_000, 0)
        .await
        .unwrap();
    let capture = CaptureInput {
        session_id: &session.id,
        seq: 1,
        jpeg: &jpeg(200),
        client_captured_ms: 0,
        client_sent_ms: 0,
        deferred: false,
    };
    server
        .add_capture("pc1", capture, T0 + 20_000)
        .await
        .unwrap();
    server
        .stop(&session.id, "docente", T0 + 30_000)
        .await
        .unwrap();
    server.tick(T0 + 40_000).await.unwrap();
    assert_eq!(report(&server, &server.folder_of(&session)).captures, 2);
}

#[tokio::test]
async fn c9_restart_resumes_with_the_same_end() {
    let dir = tempfile::tempdir().unwrap();
    let first = server(dir.path()).await;
    let session = started(&first, "pc1", T0).await;
    send(&first, "pc1", &session, 1, T0 + 10_000, 0)
        .await
        .unwrap();
    first.close().await;

    let second = server(dir.path()).await;
    let resumed = second.live_session("pc1").await.unwrap().unwrap();
    assert_eq!(resumed.ends_at, session.ends_at);
    send(&second, "pc1", &resumed, 2, T0 + 20_000, 0)
        .await
        .unwrap();
    second.close().await;

    // Si estaba parado al vencer, al volver cierra con la hora que correspondía
    // y aún concede el margen para recibir lo pendiente.
    let third = server(dir.path()).await;
    let back = T0 + 60 * MIN;
    let tick = third.tick(back).await.unwrap();
    assert_eq!(tick.expired[0].ended_at, Some(session.ends_at));
    assert!(tick.sealed.is_empty());
    send(&third, "pc1", &session, 3, back + 1_000, back - T0 - 30_000)
        .await
        .unwrap();
    third.tick(back + 10_000).await.unwrap();
    let report = report(&third, &third.folder_of(&session));
    assert_eq!(report.captures, 3);
    assert_eq!(report.problems, Vec::<String>::new());
}

#[tokio::test]
async fn c7_untouched_evidence_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let (server, folder) = sealed(dir.path()).await;
    let report = report(&server, &folder);
    assert_eq!((report.captures, report.gaps), (3, 1));
    assert_eq!(report.problems, Vec::<String>::new());
}

#[tokio::test]
async fn c7_tampering_is_detected() {
    type Tamper = fn(&Path);
    let attacks: [(&str, Tamper); 7] = [
        ("alterar imagen", |f| {
            fs::write(&images(f)[0], jpeg(99)).unwrap();
        }),
        ("borrar imagen", |f| fs::remove_file(&images(f)[1]).unwrap()),
        ("reordenar imágenes", |f| {
            let list = images(f);
            let (a, b) = (fs::read(&list[0]).unwrap(), fs::read(&list[1]).unwrap());
            fs::write(&list[0], b).unwrap();
            fs::write(&list[1], a).unwrap();
        }),
        ("añadir archivo", |f| {
            fs::write(f.join("captura_99999_000000.jpg"), jpeg(1)).unwrap();
        }),
        ("quitar última línea", |f| {
            let path = f.join(evidence::MANIFEST_FILE);
            let text = fs::read_to_string(&path).unwrap();
            let mut lines: Vec<&str> = text.lines().collect();
            lines.pop();
            fs::write(path, lines.join("\n") + "\n").unwrap();
        }),
        ("editar sesion.json", |f| {
            fs::write(f.join(evidence::SESSION_FILE), "{}").unwrap();
        }),
        ("borrar la firma", |f| {
            fs::remove_file(f.join(evidence::SIGNATURE_FILE)).unwrap();
        }),
    ];
    for (name, attack) in attacks {
        let dir = tempfile::tempdir().unwrap();
        let (server, folder) = sealed(dir.path()).await;
        attack(&folder);
        let problems = report(&server, &folder).problems;
        assert!(!problems.is_empty(), "no se detectó: {name}");
    }
}

#[tokio::test]
async fn c7_signature_from_another_server_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (_server, folder) = sealed(dir.path()).await;
    let stranger = server(other.path()).await;
    assert!(!report(&stranger, &folder).problems.is_empty());
}

#[tokio::test]
async fn a_host_cannot_flood_the_recording() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path()).await;
    let session = started(&server, "pc1", T0).await;
    // Al empezar solo cabe el margen.
    for seq in 1..=20 {
        send(&server, "pc1", &session, seq, T0 + 1_000, 0)
            .await
            .unwrap();
    }
    for seq in 21..=25 {
        assert!(matches!(
            send(&server, "pc1", &session, seq, T0 + 1_000, 0).await,
            Err(ServerError::TooManyCaptures)
        ));
    }
    // Un reenvío de algo ya guardado sigue teniendo acuse.
    send(&server, "pc1", &session, 3, T0 + 1_000, 0)
        .await
        .unwrap();
    // Con el tiempo se admiten más.
    send(&server, "pc1", &session, 26, T0 + MIN, 0)
        .await
        .unwrap();
    let audit = server.audit(&session.id).await.unwrap();
    assert_eq!(
        audit.iter().filter(|e| e.action == "capture_limit").count(),
        1
    );

    for _ in 0..500 {
        server
            .add_gap("pc1", &session.id, 0, 1, "x", T0 + MIN)
            .await
            .unwrap();
    }
    assert!(matches!(
        server
            .add_gap("pc1", &session.id, 0, 1, "x", T0 + MIN)
            .await,
        Err(ServerError::TooManyGaps)
    ));
    // Los cortes que ve el servidor tienen su propio cupo.
    server
        .add_link_gap("pc1", &session.id, T0, "corte", T0 + MIN)
        .await
        .unwrap();
}
