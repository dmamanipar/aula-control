//! Descarga de archivos ofrecidos por el docente (F-005).
//!
//! El nombre y el identificador vienen de la red: nada de lo que llegue puede
//! escribir fuera de la carpeta de descargas ni pisar un archivo que ya exista.
//! Lo descargado no se abre ni se ejecuta.

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use aula_protocolo::quic::FramedRecv;
use aula_protocolo::v1::envelope::Body;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

const PROGRESS_STEP: u64 = 1024 * 1024;

/// Situación de un archivo en este equipo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Available,
    Downloading { received: u64 },
    Done { path: PathBuf },
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileItem {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub state: FileState,
}

#[derive(Debug, Clone)]
pub(crate) struct Expected {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug)]
pub(crate) enum Update {
    Received(u64),
    Done(PathBuf),
    /// Se cortó: lo recibido se conserva para reanudar.
    Interrupted,
    /// Lo recibido no sirve: se descartó y hay que avisar al servidor.
    Rejected(String),
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Nombre que se puede crear tal cual en cualquier sistema, o `None`.
pub(crate) fn safe_name(name: &str) -> Option<&str> {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let forbidden = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    // Se rechaza también el punto inicial: así no choca con los `.part`.
    if name.is_empty()
        || name.len() > 200
        || name.chars().any(forbidden)
        || name.starts_with(['.', ' '])
        || name.ends_with(['.', ' '])
    {
        return None;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.ends_with(|c: char| c.is_ascii_digit());
    (!RESERVED.contains(&stem.as_str()) && !numbered).then_some(name)
}

pub(crate) fn part_path(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!(".{id}.part"))
}

/// Bytes ya recibidos que se pueden aprovechar.
pub(crate) fn resume_offset(folder: &Path, id: &str, size: u64) -> u64 {
    let part = part_path(folder, id);
    match std::fs::metadata(&part) {
        Ok(m) if m.len() <= size => m.len(),
        Ok(_) => {
            let _ = std::fs::remove_file(&part);
            0
        }
        Err(_) => 0,
    }
}

/// Mueve el `.part` a un nombre libre: `informe.pdf`, `informe (2).pdf`...
fn publish(part: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, format!(".{extension}")),
        None => (name, String::new()),
    };
    for n in 1..1_000 {
        let target = if n == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({n}){extension}"))
        };
        // Reservar el nombre evita pisar un archivo creado entre medias.
        match std::fs::File::create_new(&target) {
            Ok(_) => {
                std::fs::rename(part, &target)?;
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("demasiados archivos con el mismo nombre"))
}

fn digest(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut block = vec![0; 256 * 1024];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok(hex::encode(hash.finalize()));
        }
        hash.update(&block[..read]);
    }
}

fn finish(part: &Path, folder: &Path, expected: &Expected) -> Update {
    let result = digest(part).and_then(|sha256| {
        if sha256 != expected.sha256 {
            std::fs::remove_file(part)?;
            return Ok(Update::Rejected("el archivo llegó dañado".to_owned()));
        }
        publish(part, folder, &expected.name).map(Update::Done)
    });
    result.unwrap_or_else(|e| Update::Rejected(format!("no se pudo guardar: {e}")))
}

async fn write(
    recv: &mut FramedRecv,
    folder: &Path,
    id: &str,
    expected: &Expected,
    mut first: Option<Body>,
    progress: &mpsc::Sender<(String, Update)>,
) -> Update {
    if let Err(e) = tokio::fs::create_dir_all(folder).await {
        return Update::Rejected(format!("no se pudo crear la carpeta: {e}"));
    }
    let part = part_path(folder, id);
    let opened = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .await;
    let mut file = match opened {
        Ok(file) => file,
        Err(e) => return Update::Rejected(format!("no se pudo escribir: {e}")),
    };
    let mut written = match file.metadata().await {
        Ok(m) => m.len(),
        Err(e) => return Update::Rejected(format!("no se pudo leer: {e}")),
    };
    let mut reported = written;
    loop {
        let body = match first.take() {
            Some(body) => body,
            None => match recv.recv().await {
                Ok(Some(message)) => match message.body {
                    Some(body) => body,
                    None => return Update::Interrupted,
                },
                _ => {
                    let _ = file.flush().await;
                    return Update::Interrupted;
                }
            },
        };
        match body {
            Body::FileChunk(chunk) => {
                let end = written + chunk.data.len() as u64;
                if chunk.file_id != id || chunk.offset != written || end > expected.size {
                    drop(file);
                    let _ = tokio::fs::remove_file(&part).await;
                    return Update::Rejected("el servidor envió datos incoherentes".to_owned());
                }
                if let Err(e) = file.write_all(&chunk.data).await {
                    return Update::Rejected(format!("no se pudo escribir: {e}"));
                }
                written = end;
                if written - reported >= PROGRESS_STEP {
                    reported = written;
                    let _ = progress.try_send((id.to_owned(), Update::Received(written)));
                }
            }
            Body::FileDone(_) => break,
            _ => return Update::Interrupted,
        }
    }
    if let Err(e) = file.sync_all().await {
        return Update::Rejected(format!("no se pudo guardar: {e}"));
    }
    drop(file);
    if written != expected.size {
        return Update::Interrupted;
    }
    let (part, folder, expected) = (part, folder.to_owned(), expected.clone());
    tokio::task::spawn_blocking(move || finish(&part, &folder, &expected))
        .await
        .unwrap_or_else(|e| Update::Rejected(e.to_string()))
}

/// Recibe un stream de archivo. Solo acepta los que el alumno pidió (`wanted`).
pub(crate) async fn receive(
    mut recv: FramedRecv,
    wanted: HashMap<String, Expected>,
    folder: PathBuf,
    progress: mpsc::Sender<(String, Update)>,
) {
    let Ok(Some(message)) = recv.recv().await else {
        return;
    };
    let id = match &message.body {
        Some(Body::FileChunk(chunk)) => chunk.file_id.clone(),
        Some(Body::FileDone(done)) => done.file_id.clone(),
        _ => return,
    };
    let Some(expected) = wanted.get(&id) else {
        return;
    };
    let update = write(&mut recv, &folder, &id, expected, message.body, &progress).await;
    let _ = progress.send((id, update)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_network_cannot_escape_the_folder() {
        for bad in [
            "", ".", "..", "../x", "..\\x", "a/b", "C:x", "x:flujo", "nul", "CON.txt", "com1.log",
            "fin.", "fin ", ".oculto", "a\nb",
        ] {
            assert_eq!(safe_name(bad), None, "{bad:?}");
        }
        for good in ["Práctica 3.pdf", "datos.tar.gz", "console.txt", "LEEME"] {
            assert_eq!(safe_name(good), Some(good));
        }
        assert!(valid_id("3f2a-9b"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }

    #[test]
    fn existing_files_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "viejo").unwrap();
        let part = part_path(dir.path(), "1");
        std::fs::write(&part, "nuevo").unwrap();
        let target = publish(&part, dir.path(), "a.txt").unwrap();
        assert_eq!(target, dir.path().join("a (2).txt"));
        assert_eq!(std::fs::read_to_string(target).unwrap(), "nuevo");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "viejo"
        );
    }
}
