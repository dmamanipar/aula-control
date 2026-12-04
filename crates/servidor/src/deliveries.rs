//! Entregas de los alumnos (F-010).
//!
//! El servidor decide qué se admite; lo que declare el equipo solo sirve para pedir
//! permiso. Cada archivo recibido se guarda en la carpeta del alumno y se anota en
//! `entregas.jsonl`. La entrega abierta vive en memoria.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use aula_protocolo::names;
use aula_protocolo::quic::{FramedRecv, FramedSend};
use aula_protocolo::v1::{self, envelope::Body};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// Archivos que puede entregar un equipo en una misma petición.
pub const MAX_FILES: usize = 50;
/// Tope del tamaño total que el docente puede permitir por equipo.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Programas, guiones y accesos directos: abrirlos ejecuta algo. Solo se admiten si
/// el docente escribe su extensión entre los tipos permitidos.
const RUNNABLE: [&str; 33] = [
    "appref-ms",
    "application",
    "bat",
    "cmd",
    "com",
    "cpl",
    "dll",
    "exe",
    "hta",
    "img",
    "inf",
    "iso",
    "jar",
    "js",
    "jse",
    "library-ms",
    "lnk",
    "msc",
    "msi",
    "msp",
    "pif",
    "ps1",
    "reg",
    "scf",
    "scr",
    "settingcontent-ms",
    "url",
    "vbe",
    "vbs",
    "vhd",
    "wsf",
    "wsh",
    "chm",
];

/// Lo que el docente pide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRequest {
    pub instructions: String,
    /// Sin puntos y en minúsculas. Vacío: cualquier tipo.
    pub extensions: Vec<String>,
    pub max_total_bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Incoming {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// Ya hay un stream escribiéndolo.
    pub receiving: bool,
    pub done: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Collect {
    pub id: String,
    pub request: DeliveryRequest,
    pub folder: PathBuf,
    pub files: BTreeMap<String, Incoming>,
}

impl Collect {
    pub fn message(&self) -> v1::FileCollectRequest {
        v1::FileCollectRequest {
            collect_id: self.id.clone(),
            instructions: self.request.instructions.clone(),
            allowed_extensions: self.request.extensions.clone(),
            max_total_bytes: self.request.max_total_bytes,
        }
    }

    pub fn delivered(&self) -> usize {
        self.files.values().filter(|f| f.done).count()
    }

    /// Admite el anuncio de un archivo o explica por qué no.
    pub fn admit(&mut self, offer: &v1::FileOffer) -> Result<(), &'static str> {
        if !names::valid_id(&offer.file_id) || self.files.contains_key(&offer.file_id) {
            return Err("identificador no válido");
        }
        let name = names::safe_name(&offer.name).ok_or("el nombre del archivo no se admite")?;
        let extension = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_lowercase())
            .unwrap_or_default();
        let allowed = &self.request.extensions;
        if !allowed.is_empty() && !allowed.contains(&extension) {
            return Err("ese tipo de archivo no está permitido");
        }
        if allowed.is_empty() && RUNNABLE.contains(&extension.as_str()) {
            return Err("los programas y accesos directos solo se admiten si el docente los pide");
        }
        if self.files.len() >= MAX_FILES {
            return Err("ya se entregaron demasiados archivos");
        }
        let used: u64 = self.files.values().map(|f| f.size).sum();
        if used.saturating_add(offer.size) > self.request.max_total_bytes {
            return Err("supera el tamaño total permitido");
        }
        let incoming = Incoming {
            name: name.to_owned(),
            size: offer.size,
            sha256: offer.sha256.clone(),
            receiving: false,
            done: false,
        };
        self.files.insert(offer.file_id.clone(), incoming);
        Ok(())
    }
}

#[derive(Serialize)]
struct Line<'a> {
    #[serde(rename = "equipo")]
    host: &'a str,
    #[serde(rename = "archivo")]
    file: &'a str,
    #[serde(rename = "bytes")]
    size: u64,
    sha256: &'a str,
    #[serde(rename = "recibido_ms")]
    received_ms: i64,
}

fn record(folder: &Path, line: &Line<'_>) -> io::Result<()> {
    let mut text = serde_json::to_string(line)?;
    text.push('\n');
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("entregas.jsonl"))?;
    log.write_all(text.as_bytes())?;
    log.sync_all()
}

/// Escribe el stream en la carpeta, comprueba tamaño y huella y publica el archivo.
pub(crate) async fn receive(
    recv: &mut FramedRecv,
    first: Body,
    host: &str,
    folder: &Path,
    file_id: &str,
    incoming: &Incoming,
) -> Result<(), String> {
    let text = |e: io::Error| format!("el servidor no pudo guardarlo: {e}");
    tokio::fs::create_dir_all(folder).await.map_err(text)?;
    let part = folder.join(format!(".{file_id}.part"));
    let result = async {
        let mut file = tokio::fs::File::create(&part).await.map_err(text)?;
        let mut hash = Sha256::new();
        let mut written = 0_u64;
        let mut body = first;
        loop {
            match body {
                Body::FileChunk(chunk) => {
                    let end = written + chunk.data.len() as u64;
                    if chunk.file_id != file_id || chunk.offset != written || end > incoming.size {
                        return Err("llegaron datos incoherentes".to_owned());
                    }
                    hash.update(&chunk.data);
                    file.write_all(&chunk.data).await.map_err(text)?;
                    written = end;
                }
                Body::FileDone(_) => break,
                _ => return Err("mensaje inesperado".to_owned()),
            }
            body = match recv.recv().await {
                Ok(Some(message)) => message.body.ok_or("mensaje vacío")?,
                _ => return Err("el envío se interrumpió".to_owned()),
            };
        }
        if written != incoming.size || hex::encode(hash.finalize()) != incoming.sha256 {
            return Err("el archivo llegó incompleto o dañado".to_owned());
        }
        file.sync_all().await.map_err(text)?;
        drop(file);
        let published = names::publish(&part, folder, &incoming.name).map_err(text)?;
        names::mark_from_network(&published);
        let saved = published
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let line = Line {
            host,
            file: &saved,
            size: written,
            sha256: &incoming.sha256,
            received_ms: crate::now_ms(),
        };
        record(folder, &line).map_err(text)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    result
}

/// Confirma al equipo, por su mismo stream, que el archivo quedó guardado.
pub(crate) async fn confirm(mut send: FramedSend, file_id: &str, sha256: &str) {
    let done = v1::FileDone {
        file_id: file_id.to_owned(),
        sha256: sha256.to_owned(),
    };
    let message = aula_protocolo::quic::envelope(0, crate::now_ms(), Body::FileDone(done));
    if send.send(&message).await.is_ok() {
        let _ = send.finish().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admit(extensions: &[&str], name: &str) -> bool {
        let mut collect = Collect {
            id: "1".into(),
            request: DeliveryRequest {
                instructions: "x".into(),
                extensions: extensions.iter().map(|e| (*e).to_owned()).collect(),
                max_total_bytes: 100,
            },
            folder: PathBuf::new(),
            files: BTreeMap::new(),
        };
        collect
            .admit(&v1::FileOffer {
                file_id: "a".into(),
                name: name.into(),
                size: 1,
                sha256: String::new(),
            })
            .is_ok()
    }

    #[test]
    fn programs_only_when_the_teacher_asks_for_them() {
        for name in ["tarea.exe", "nota.LNK", "x.pdf.scr", "a.js", "disco.iso"] {
            assert!(!admit(&[], name), "{name}");
        }
        for name in ["tarea.pdf", "main.py", "LEEME"] {
            assert!(admit(&[], name), "{name}");
        }
        assert!(admit(&["js"], "a.js"));
        assert!(!admit(&["pdf"], "a.js"));
    }
}
