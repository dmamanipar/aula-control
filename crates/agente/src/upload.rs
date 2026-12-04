//! Envío de las entregas del alumno (F-010). Solo salen los archivos que el alumno eligió.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use aula_protocolo::quic::{self, FramedRecv, FramedSend};
use aula_protocolo::v1::{self, envelope::Body};
use aula_protocolo::Channel;
use quinn::Connection;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use crate::capture::now_ms;

const BLOCK: usize = 256 * 1024;
const PROGRESS_STEP: u64 = 1024 * 1024;

/// Entrega que pide el docente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collect {
    pub id: String,
    pub instructions: String,
    pub extensions: Vec<String>,
    pub max_total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadState {
    Sending {
        sent: u64,
    },
    /// El servidor confirmó que lo guardó.
    Done,
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub state: UploadState,
}

#[derive(Debug)]
pub(crate) enum Event {
    /// Huella calculada: ya se puede anunciar.
    Ready {
        id: String,
        sha256: String,
    },
    Sent {
        id: String,
        sent: u64,
    },
    Done {
        id: String,
    },
    Failed {
        id: String,
        reason: String,
    },
}

fn digest(path: &Path) -> io::Result<(u64, String)> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut block = vec![0; BLOCK];
    let mut size = 0;
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok((size, hex::encode(hash.finalize())));
        }
        size += read as u64;
        hash.update(&block[..read]);
    }
}

/// Calcula la huella fuera del hilo del agente.
pub(crate) fn prepare(id: String, path: PathBuf, size: u64, events: mpsc::Sender<Event>) {
    tokio::task::spawn_blocking(move || {
        let event = match digest(&path) {
            Ok((read, sha256)) if read == size => Event::Ready { id, sha256 },
            Ok(_) => Event::Failed {
                id,
                reason: "El archivo cambió mientras se preparaba".to_owned(),
            },
            Err(e) => Event::Failed {
                id,
                reason: format!("No se pudo leer: {e}"),
            },
        };
        let _ = events.blocking_send(event);
    });
}

async fn transfer(
    connection: &Connection,
    id: &str,
    path: &Path,
    size: u64,
    events: &mpsc::Sender<Event>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut file = tokio::fs::File::open(path).await?;
    let (send, recv) = connection.open_bi().await?;
    // Las capturas y las órdenes van antes que las entregas.
    send.set_priority(-1)?;
    let mut send = FramedSend::new(send, Channel::File);
    let mut recv = FramedRecv::new(recv, Channel::File);
    let mut block = vec![0; BLOCK];
    let (mut offset, mut reported) = (0_u64, 0_u64);
    while offset < size {
        let read = file.read(&mut block).await?;
        if read == 0 {
            return Err("el archivo cambió durante el envío".into());
        }
        let read = read.min(usize::try_from(size - offset).unwrap_or(usize::MAX));
        let chunk = v1::FileChunk {
            file_id: id.to_owned(),
            offset,
            data: block[..read].to_vec(),
        };
        send.send(&quic::envelope(0, now_ms(), Body::FileChunk(chunk)))
            .await?;
        offset += read as u64;
        if offset - reported >= PROGRESS_STEP {
            reported = offset;
            let _ = events.try_send(Event::Sent {
                id: id.to_owned(),
                sent: offset,
            });
        }
    }
    let done = v1::FileDone {
        file_id: id.to_owned(),
        sha256: String::new(),
    };
    send.send(&quic::envelope(0, now_ms(), Body::FileDone(done)))
        .await?;
    send.finish().await?;
    // Solo cuenta como entregado cuando el servidor lo confirma.
    match recv.recv().await?.and_then(|m| m.body) {
        Some(Body::FileDone(done)) if done.file_id == id => Ok(()),
        _ => Err("el servidor no confirmó la entrega".into()),
    }
}

pub(crate) async fn send(
    connection: Connection,
    id: String,
    path: PathBuf,
    size: u64,
    events: mpsc::Sender<Event>,
) {
    let event = match transfer(&connection, &id, &path, size, &events).await {
        Ok(()) => Event::Done { id },
        Err(e) => {
            tracing::warn!("entrega fallida: {e}");
            Event::Failed {
                id,
                reason: "No se pudo entregar. Vuelva a intentarlo.".to_owned(),
            }
        }
    };
    let _ = events.send(event).await;
}
