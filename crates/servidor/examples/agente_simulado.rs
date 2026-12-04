//! Agente de prueba: responde el formulario y envía imágenes de relleno.
//! No captura la pantalla y no reconecta.
//!
//! `cargo run -p aula-servidor --example agente_simulado -- <carpeta-del-equipo> <ip:puerto> <codigo> <nombre>`

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use aula_protocolo::quic::{self, FramedRecv, FramedSend};
use aula_protocolo::v1::{self, envelope::Body};
use aula_protocolo::Channel;
use aula_seguridad::{Identity, SERVER_NAME};
use aula_servidor::now_ms;
use tokio::time::Instant;

struct Recording {
    session_id: String,
    interval: Duration,
    next: Instant,
    /// Fin según el reloj local: solo actúa si el servidor no avisa (C10).
    deadline: Instant,
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, address, code, full_name] = args.as_slice() else {
        return Err("uso: <carpeta-del-equipo> <ip:puerto> <codigo> <nombre>".into());
    };
    let address: SocketAddr = address.parse()?;
    let tls = Identity::load(PathBuf::from(dir).as_path())?.client_tls()?;
    let endpoint = quic::client_endpoint(tls, address)?;
    let connection = endpoint.connect(address, SERVER_NAME)?.await?;

    let (send, recv) = connection.open_bi().await?;
    let mut control = FramedSend::new(send, Channel::Control);
    let mut incoming = FramedRecv::new(recv, Channel::Control);
    let mut media = FramedSend::new(connection.open_uni().await?, Channel::Media);
    let hello = v1::AgentHello {
        hostname: "simulado".into(),
        agent_version: env!("CARGO_PKG_VERSION").into(),
        ..Default::default()
    };
    control
        .send(&quic::envelope(1, now_ms(), Body::AgentHello(hello)))
        .await?;
    println!("conectado");

    let mut recording: Option<Recording> = None;
    let mut seq = 0u64;
    loop {
        let (next, deadline) = recording.as_ref().map_or_else(
            || (Instant::now(), Instant::now()),
            |r| (r.next, r.deadline),
        );
        tokio::select! {
            message = incoming.recv() => {
                let Some(message) = message? else { break };
                match message.body {
                    Some(Body::RegistrationRequest(_)) => {
                        println!("formulario pedido: respondo {code} / {full_name}");
                        let form = v1::RegistrationSubmit {
                            code: code.clone(),
                            full_name: full_name.clone(),
                        };
                        control.send(&quic::envelope(2, now_ms(), Body::RegistrationSubmit(form))).await?;
                    }
                    Some(Body::RegistrationResult(r)) => {
                        println!("registro {}: {}", if r.accepted { "aceptado" } else { "rechazado" }, r.reason);
                    }
                    Some(Body::ServerWelcome(w)) => {
                        recording = w.active_session.map(|s| begin(&s));
                    }
                    Some(Body::SessionStart(s)) => {
                        seq = 0;
                        recording = Some(begin(&s));
                    }
                    Some(Body::SessionTime(t)) => {
                        if let Some(r) = recording.as_mut() {
                            r.deadline = Instant::now() + millis(t.remaining_ms + 3_000);
                            println!("quedan {} s", t.remaining_ms / 1000);
                        }
                    }
                    Some(Body::SessionEnd(_)) => {
                        recording = None;
                        println!("■ sesión terminada: ya no se graba");
                    }
                    Some(Body::CaptureAck(a)) => println!("captura {} guardada", a.seq),
                    _ => {}
                }
            }
            () = tokio::time::sleep_until(next), if recording.is_some() => {
                if let Some(r) = recording.as_mut() {
                    r.next += r.interval;
                    seq += 1;
                    let now = now_ms();
                    let capture = v1::Capture {
                        session_id: r.session_id.clone(),
                        seq,
                        captured_at_client_ms: now,
                        width: 1,
                        height: 1,
                        format: v1::ImageFormat::Jpeg.into(),
                        // Cabecera JPEG y relleno: no es una imagen visible.
                        data: vec![0xFF, 0xD8, 0xFF, 0xE0, seq.to_le_bytes()[0]],
                        deferred: false,
                    };
                    media.send(&quic::envelope(seq, now, Body::Capture(capture))).await?;
                }
            }
            () = tokio::time::sleep_until(deadline), if recording.is_some() => {
                recording = None;
                println!("■ venció el reloj local: ya no se graba");
            }
        }
    }
    Ok(())
}

fn begin(start: &v1::SessionStart) -> Recording {
    println!("● GRABANDO (quedan {} s)", start.remaining_ms / 1000);
    Recording {
        session_id: start.session_id.clone(),
        interval: millis(i64::from(start.capture_interval_ms).max(1_000)),
        next: Instant::now(),
        // Margen para que el aviso del servidor llegue antes que el corte local.
        deadline: Instant::now() + millis(start.remaining_ms + 3_000),
    }
}
