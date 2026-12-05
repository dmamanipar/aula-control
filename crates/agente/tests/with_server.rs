//! El agente real contra el servidor real, con una pantalla simulada.

#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aula_agente::System;
use aula_agente::{run, Command, FileState, Input, Settings, Status, UploadState};
use aula_captura::{Capturador, ErrorCaptura, Frame, Geometria};
use aula_protocolo::quic;
use aula_protocolo::v1::power_action::Action;
use aula_protocolo::v1::{self, input_event::Event};
use aula_seguridad::Ca;
use aula_servidor::deliveries::DeliveryRequest;
use aula_servidor::files::Delivery;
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
    start_with(ca, "pc-01", Settings::new(address), blocked)
}

fn start_with(ca: &Ca, host: &str, settings: Settings, blocked: std::ops::Range<u8>) -> Student {
    let tls = ca.issue_agent(host).unwrap().client_tls().unwrap();
    let (commands, command_rx) = mpsc::channel(4);
    let (status_tx, status) = watch::channel(Status::default());
    let screen = Box::new(FakeScreen { taken: 0, blocked });
    tokio::spawn(run(tls, settings, screen, command_rx, status_tx));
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

fn downloading_to(address: SocketAddr, folder: &Path) -> Settings {
    let mut settings = Settings::new(address);
    settings.downloads = Some(folder.to_owned());
    settings
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_downloaded_only_when_the_student_asks() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let downloads = dir.path().join("descargas");
    let mut student = start_with(&ca, "pc-01", downloading_to(address, &downloads), 0..0);
    let other_folder = dir.path().join("otro");
    let mut other = start_with(&ca, "pc-02", downloading_to(address, &other_folder), 0..0);
    student.until("conexión", |s| s.connected).await;
    other.until("conexión", |s| s.connected).await;

    // Mayor que un bloque y que la ventana de progreso.
    let content: Vec<u8> = (0..3_500_000_u32).map(|i| (i % 251) as u8).collect();
    let source = dir.path().join("Guía de práctica.bin");
    std::fs::write(&source, &content).unwrap();
    let hosts = ["pc-01".to_owned(), "pc-09".to_owned()];
    let (info, missing) = running.hub.offer_file(&hosts, &source).await.unwrap();
    assert_eq!(missing, ["pc-09".to_owned()]);
    // El original cambia después: se entrega la copia.
    std::fs::write(&source, "otra cosa").unwrap();

    let status = student.until("oferta", |s| !s.files.is_empty()).await;
    assert_eq!(status.files[0].name, "Guía de práctica.bin");
    assert_eq!(status.files[0].size, content.len() as u64);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!downloads.exists(), "no debe descargarse solo");
    assert!(other.status.borrow().files.is_empty());

    // Quien no recibió la oferta no puede obtenerlo, ni siquiera sabiendo el id.
    let command = Command::Download {
        file_id: info.id.clone(),
    };
    other.commands.send(command.clone()).await.unwrap();

    // Descarga a medias de un intento anterior: se reanuda.
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(
        downloads.join(format!(".{}.part", info.id)),
        &content[..1_000_000],
    )
    .unwrap();
    student.commands.send(command).await.unwrap();
    let status = student
        .until("descarga", |s| {
            matches!(s.files[0].state, FileState::Done { .. })
        })
        .await;
    let FileState::Done { path } = &status.files[0].state else {
        unreachable!()
    };
    assert_eq!(path, &downloads.join("Guía de práctica.bin"));
    assert_eq!(std::fs::read(path).unwrap(), content);
    assert!(!other_folder.exists());

    for _ in 0..50 {
        let files = running.hub.files().await;
        if files[0].hosts.get("pc-01") == Some(&Delivery::Delivered) {
            assert_eq!(files[0].hosts.len(), 1);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("el servidor no anotó la entrega");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_partial_download_is_rejected_and_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let downloads = dir.path().join("descargas");
    let mut student = start_with(&ca, "pc-01", downloading_to(address, &downloads), 0..0);
    student.until("conexión", |s| s.connected).await;
    let source = dir.path().join("datos.txt");
    std::fs::write(&source, "contenido correcto").unwrap();
    let (info, _) = running
        .hub
        .offer_file(&["pc-01".to_owned()], &source)
        .await
        .unwrap();
    student.until("oferta", |s| !s.files.is_empty()).await;

    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join(format!(".{}.part", info.id)), "BASURA").unwrap();
    let command = Command::Download { file_id: info.id };
    student.commands.send(command.clone()).await.unwrap();
    student
        .until("rechazo", |s| {
            matches!(s.files[0].state, FileState::Failed { .. })
        })
        .await;
    assert!(!downloads.join("datos.txt").exists());

    student.commands.send(command).await.unwrap();
    student
        .until("segundo intento", |s| {
            matches!(s.files[0].state, FileState::Done { .. })
        })
        .await;
    let saved = std::fs::read_to_string(downloads.join("datos.txt")).unwrap();
    assert_eq!(saved, "contenido correcto");
}

#[tokio::test(flavor = "multi_thread")]
async fn lock_survives_a_reconnection_and_messages_wait_to_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.until("conexión", |s| s.connected).await;

    assert!(running.hub.send_message("pc-01", "   ").await.is_err());
    let long = "a".repeat(501);
    assert!(running.hub.set_lock("pc-01", Some(&long)).await.is_err());
    assert!(running.hub.send_message("pc-09", "hola").await.is_err());

    running
        .hub
        .set_lock("pc-01", Some("Atiendan"))
        .await
        .unwrap();
    student
        .until("bloqueo", |s| s.lock.as_deref() == Some("Atiendan"))
        .await;
    assert!(running.hub.hosts().await.unwrap()[0].locked);

    // Una segunda conexión del mismo equipo recibe el bloqueo vigente.
    let mut again = start_agent(&ca, address, 0..0);
    again
        .until("bloqueo al reconectar", |s| s.lock.is_some())
        .await;
    drop(student);

    running.hub.set_lock("pc-01", None).await.unwrap();
    again.until("desbloqueo", |s| s.lock.is_none()).await;

    running
        .hub
        .send_message("pc-01", " Quedan 5 minutos ")
        .await
        .unwrap();
    let status = again.until("mensaje", |s| !s.messages.is_empty()).await;
    assert_eq!(status.messages[0].text, "Quedan 5 minutos");
    let read = Command::Dismiss {
        message_id: status.messages[0].id,
    };
    again.commands.send(read).await.unwrap();
    again.until("leído", |s| s.messages.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_computer_unlocks_itself() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let mut settings = Settings::new(running.endpoint.local_addr().unwrap());
    settings.lock_grace = Duration::from_secs(3);
    let mut student = start_with(&ca, "pc-01", settings, 0..0);
    student.until("conexión", |s| s.connected).await;
    running
        .hub
        .set_lock("pc-01", Some("Atiendan"))
        .await
        .unwrap();
    student.until("bloqueo", |s| s.lock.is_some()).await;

    running.endpoint.close(0u32.into(), b"corte");
    student.until("desconexión", |s| !s.connected).await;
    assert!(student.status.borrow().lock.is_some());
    student.until("desbloqueo", |s| s.lock.is_none()).await;
}

fn request(extensions: &[&str], max_total_bytes: u64) -> DeliveryRequest {
    DeliveryRequest {
        instructions: "Suban la práctica".into(),
        extensions: extensions.iter().map(|e| (*e).to_owned()).collect(),
        max_total_bytes,
    }
}

fn find(root: &Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            found.extend(find(&entry.path(), name));
        } else if entry.file_name() == name {
            found.push(entry.path());
        }
    }
    found
}

fn finished(s: &Status) -> bool {
    s.uploads
        .iter()
        .all(|u| !matches!(u.state, UploadState::Sending { .. }))
}

#[tokio::test(flavor = "multi_thread")]
async fn chosen_files_are_delivered_and_the_rules_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.register(&running).await;
    let content: Vec<u8> = (0..2_500_000_u32).map(|i| (i % 249) as u8).collect();
    let work = dir.path().join("práctica.pdf");
    std::fs::write(&work, &content).unwrap();
    let program = dir.path().join("juego.exe");
    std::fs::write(&program, "no").unwrap();
    let huge = dir.path().join("enorme.pdf");
    std::fs::write(&huge, vec![0; 4_000_000]).unwrap();

    // Sin entrega abierta no sale nada.
    let early = Command::Deliver {
        paths: vec![work.clone()],
    };
    student.commands.send(early.clone()).await.unwrap();
    // Hay que esperar a que el agente la procese: si no, podría atenderla después de
    // recibir la petición de entrega y subir un archivo de más.
    while student.commands.capacity() < student.commands.max_capacity() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let hosts = ["pc-01".to_owned(), "pc-09".to_owned()];
    let missing = running
        .hub
        .request_delivery(&hosts, request(&[".PDF"], 6_000_000))
        .await
        .unwrap();
    assert_eq!(missing, ["pc-09".to_owned()]);
    let status = student.until("petición", |s| s.collect.is_some()).await;
    assert!(status.uploads.is_empty());
    assert_eq!(status.collect.unwrap().extensions, ["pdf"]);
    assert_eq!(running.hub.hosts().await.unwrap()[0].delivered, Some(0));

    let paths = vec![work.clone(), program, huge];
    student
        .commands
        .send(Command::Deliver { paths })
        .await
        .unwrap();
    let status = student
        .until("respuesta", |s| s.uploads.len() == 3 && finished(s))
        .await;
    let state = |name: &str| {
        status
            .uploads
            .iter()
            .find(|u| u.name == name)
            .map(|u| u.state.clone())
            .unwrap()
    };
    // Los dos .pdf compiten por el cupo de 6 MB: entra uno u otro, nunca ambos.
    assert!(matches!(state("juego.exe"), UploadState::Failed { .. }));
    let accepted = status
        .uploads
        .iter()
        .filter(|u| u.state == UploadState::Done)
        .count();
    assert_eq!(accepted, 1, "{status:?}");
    assert_eq!(running.hub.hosts().await.unwrap()[0].delivered, Some(1));

    let root = dir.path().join("entregas");
    assert!(find(&root, "juego.exe").is_empty());
    if state("práctica.pdf") == UploadState::Done {
        let saved = find(&root, "práctica.pdf");
        assert_eq!(std::fs::read(&saved[0]).unwrap(), content);
        let folder = saved[0].parent().unwrap();
        assert!(
            folder.ends_with("pc-01_2024-017_Ana_Ruiz_Quispe"),
            "{folder:?}"
        );
        let log = std::fs::read_to_string(folder.join("entregas.jsonl")).unwrap();
        assert!(log.contains("práctica.pdf"));
    }

    running.hub.close_delivery("pc-01").await;
    student.until("cierre", |s| s.collect.is_none()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delivering_twice_keeps_both_copies() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.until("conexión", |s| s.connected).await;
    running
        .hub
        .request_delivery(&["pc-01".to_owned()], request(&[], 1_000))
        .await
        .unwrap();
    student.until("petición", |s| s.collect.is_some()).await;
    let work = dir.path().join("a.txt");
    for (n, text) in [(1, "primera"), (2, "segunda")] {
        std::fs::write(&work, text).unwrap();
        let paths = vec![work.clone()];
        student
            .commands
            .send(Command::Deliver { paths })
            .await
            .unwrap();
        student
            .until("entrega", |s| s.uploads.len() == n && finished(s))
            .await;
    }
    let root = dir.path().join("entregas");
    let first = std::fs::read_to_string(&find(&root, "a.txt")[0]).unwrap();
    let second = std::fs::read_to_string(&find(&root, "a (2).txt")[0]).unwrap();
    assert_eq!((first.as_str(), second.as_str()), ("primera", "segunda"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_student_sees_why_the_server_could_not_keep_a_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.until("conexión", |s| s.connected).await;
    // Un archivo ocupa el sitio de la carpeta: guardar falla como con el disco lleno.
    std::fs::write(dir.path().join("entregas"), "").unwrap();
    running
        .hub
        .request_delivery(&["pc-01".to_owned()], request(&[], 1_000))
        .await
        .unwrap();
    student.until("petición", |s| s.collect.is_some()).await;
    let work = dir.path().join("a.txt");
    std::fs::write(&work, "trabajo").unwrap();
    student
        .commands
        .send(Command::Deliver { paths: vec![work] })
        .await
        .unwrap();
    student
        .until("fallo", |s| s.uploads.len() == 1 && finished(s))
        .await;
    // El motivo del servidor y el cierre del stream llegan en cualquier orden.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let state = student.status.borrow().uploads[0].state.clone();
    assert!(
        matches!(&state, UploadState::Failed { reason } if reason.contains("no pudo guardarlo")),
        "{state:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_screen_is_shown_only_while_watched_and_after_warning() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let mut student = start_agent(&ca, address, 0..0);
    student.until("conexión", |s| s.connected).await;
    assert!(!student.status.borrow().watched);

    assert_eq!(running.hub.view("pc-01", 320).await.unwrap(), None);
    student.until("aviso", |s| s.watched).await;
    // Pedir otra enseguida no adelanta la imagen: el aviso aún no se ha visto.
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(running.hub.view("pc-01", 320).await.unwrap(), None);
    }
    let mut image = None;
    for _ in 0..50 {
        image = running.hub.view("pc-01", 320).await.unwrap();
        if image.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let image = image.expect("no llegó la miniatura");
    assert_eq!((image.width, image.height), (8, 8));
    assert!(image.jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert!(student.status.borrow().recording.is_none());

    // Al dejar de pedir, el aviso se retira solo.
    student.until("fin de la vista", |s| !s.watched).await;
    assert!(!dir.path().join("grabaciones").join("pc-01").exists());
    assert!(running.hub.view("pc-09", 320).await.is_err());
}

/// Anota lo que se habría hecho con el teclado y el ratón.
#[derive(Debug, Default)]
struct FakeInput(Mutex<Vec<Event>>);

impl Input for FakeInput {
    fn inject(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_control_warns_first_and_releases_what_it_left_pressed() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let address = running.endpoint.local_addr().unwrap();
    let input = Arc::new(FakeInput::default());
    let mut settings = Settings::new(address);
    settings.input = Some(input.clone());
    let mut student = start_with(&ca, "pc-01", settings, 0..0);
    student.until("conexión", |s| s.connected).await;

    let shift = |pressed| {
        Event::Key(v1::Key {
            usb_hid_usage: 0xE1,
            text: String::new(),
            pressed,
            ctrl_alt_del: false,
        })
    };
    // Lo que llega antes de que el aviso lleve un momento a la vista no se obedece.
    running.hub.input("pc-01", vec![shift(true)]).await.unwrap();
    student.until("aviso", |s| s.controlled).await;
    running.hub.input("pc-01", vec![shift(true)]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    assert!(input.0.lock().unwrap().is_empty());

    running.hub.input("pc-01", vec![shift(true)]).await.unwrap();
    // Sin más señales: se suelta el control y la tecla que quedó pulsada.
    student.until("fin del control", |s| !s.controlled).await;
    assert_eq!(*input.0.lock().unwrap(), vec![shift(true), shift(false)]);
    assert!(running.hub.input("pc-09", Vec::new()).await.is_err());
}

#[derive(Debug, Default)]
struct FakeSystem(std::sync::Mutex<Vec<String>>);

impl System for FakeSystem {
    fn power(&self, action: Action) -> std::io::Result<()> {
        self.0.lock().unwrap().push(format!("{action:?}"));
        Ok(())
    }

    fn launch(&self, program: &str) -> std::io::Result<()> {
        self.0.lock().unwrap().push(program.to_owned());
        Ok(())
    }

    fn open_url(&self, url: &str) -> std::io::Result<()> {
        self.0.lock().unwrap().push(url.to_owned());
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn classroom_orders_are_checked_announced_and_audited() {
    let dir = tempfile::tempdir().unwrap();
    let ca = Ca::create(&dir.path().join("pki")).unwrap();
    let running = start_server(&ca, dir.path(), "127.0.0.1:0".parse().unwrap()).await;
    let done = Arc::new(FakeSystem::default());
    let mut settings = Settings::new(running.endpoint.local_addr().unwrap());
    settings.system = Some(done.clone());
    let mut student = start_with(&ca, "pc-01", settings, 0..0);
    student.register(&running).await;
    let session = running
        .hub
        .start_session("pc-01", params(60_000), "docente")
        .await
        .unwrap();
    let hub = &running.hub;

    assert!(hub.open_url("pc-01", "file:///c:/x").await.is_err());
    assert!(hub.launch("pc-01", "cmd.exe").await.is_err());
    assert!(hub.open_url("pc-09", "unsa.edu.pe").await.is_err());
    assert!(hub.wake("pc-09").await.is_err());
    hub.open_url("pc-01", "unsa.edu.pe").await.unwrap();
    hub.launch("pc-01", "Calculadora").await.unwrap();

    // Cancelada: el alumno ve ambos avisos y no se apaga nada.
    hub.power("pc-01", Action::Shutdown, 10).await.unwrap();
    student.until("aviso", |s| s.messages.len() == 1).await;
    hub.power("pc-01", Action::Unspecified, 0).await.unwrap();
    student
        .until("cancelación", |s| s.messages.len() == 2)
        .await;

    // Un plazo demasiado corto se alarga hasta el mínimo.
    let asked = tokio::time::Instant::now();
    hub.power("pc-01", Action::Reboot, 0).await.unwrap();
    let status = student.until("aviso", |s| s.messages.len() == 3).await;
    assert!(status.messages[2].text.contains("10 segundos"));
    while done.0.lock().unwrap().len() < 3 {
        assert!(asked.elapsed() < WAIT, "{:?}", done.0.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(asked.elapsed() >= Duration::from_secs(10));
    assert_eq!(
        *done.0.lock().unwrap(),
        ["https://unsa.edu.pe", "calc.exe", "Reboot"]
    );

    running.hub.stop("pc-01", "docente").await.unwrap();
    sealed_report(&running, &session.id).await;
    let session = running.server.session(&session.id).await.unwrap().unwrap();
    let audit = std::fs::read_to_string(running.server.folder_of(&session).join("sesion.json"));
    let audit = audit.unwrap();
    for action in [
        "open_url",
        "launch_app",
        "shutdown",
        "power_cancel",
        "reboot",
    ] {
        assert!(
            audit.contains(&format!("\"{action}\"")),
            "{action}: {audit}"
        );
    }
}
