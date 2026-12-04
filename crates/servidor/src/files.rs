//! Archivos que el docente pone a disposición de los equipos (F-005).
//!
//! Al ofrecer un archivo se guarda una copia en `datos/archivos/<id>`: lo que reciben
//! los alumnos no cambia aunque el original se edite o se mueva. La lista vive en
//! memoria: tras reiniciar el servidor hay que volver a enviar.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Tamaño máximo de un archivo distribuido.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Situación de un archivo en un equipo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Aparece en la lista del alumno, que aún no lo descargó.
    Offered,
    Sending,
    /// El equipo confirmó haber recibido todos los bytes.
    Delivered,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Offer {
    pub info: FileInfo,
    pub copy: PathBuf,
    pub hosts: BTreeMap<String, Delivery>,
}

impl Offer {
    pub fn message(&self) -> aula_protocolo::v1::FileOffer {
        aula_protocolo::v1::FileOffer {
            file_id: self.info.id.clone(),
            name: self.info.name.clone(),
            size: self.info.size,
            sha256: self.info.sha256.clone(),
        }
    }
}

/// Copia `source` a `folder` calculando su huella. Bloquea: usar fuera del hilo asíncrono.
pub(crate) fn import(source: &Path, folder: &Path) -> io::Result<(FileInfo, PathBuf)> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("el archivo no tiene un nombre válido"))?
        .to_owned();
    let mut input = File::open(source)?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::other("no es un archivo"));
    }
    std::fs::create_dir_all(folder)?;
    let id = uuid::Uuid::new_v4().to_string();
    let copy = folder.join(&id);
    let mut output = File::create_new(&copy)?;
    let mut hash = Sha256::new();
    let mut block = vec![0; 256 * 1024];
    let mut size = 0_u64;
    loop {
        let read = input.read(&mut block)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > MAX_FILE_BYTES {
            drop(output);
            std::fs::remove_file(&copy)?;
            return Err(io::Error::other("el archivo supera los 2 GB"));
        }
        hash.update(&block[..read]);
        output.write_all(&block[..read])?;
    }
    output.sync_all()?;
    let info = FileInfo {
        id,
        name,
        size,
        sha256: hex::encode(hash.finalize()),
    };
    Ok((info, copy))
}
