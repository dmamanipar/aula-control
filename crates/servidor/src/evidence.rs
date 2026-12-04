//! Evidencias de una sesión: imágenes escritas una sola vez, manifiesto encadenado y firma.
//!
//! - `manifiesto.jsonl`: una línea por captura o hueco. `sha256` es el hash de la imagen;
//!   `sha256_anterior` es el hash de la **línea anterior completa**, de modo que la cadena
//!   protege también las horas y las marcas, no solo las imágenes.
//! - `manifiesto.sig`: firma Ed25519 de los hashes del manifiesto y de `sesion.json`.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANIFEST_FILE: &str = "manifiesto.jsonl";
pub const SIGNATURE_FILE: &str = "manifiesto.sig";
pub const SESSION_FILE: &str = "sesion.json";
const ALGORITHM: &str = "ed25519";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "captura")]
    Capture,
    #[serde(rename = "hueco")]
    Gap,
}

/// Una línea del manifiesto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub n: u64,
    #[serde(rename = "tipo")]
    pub kind: Kind,
    #[serde(rename = "archivo")]
    pub file: Option<String>,
    pub sha256: Option<String>,
    #[serde(rename = "sha256_anterior")]
    pub previous_sha256: String,
    #[serde(rename = "hora_servidor_ms")]
    pub server_ms: i64,
    /// Reloj del equipo; solo informativo. En un hueco es su inicio.
    #[serde(rename = "hora_cliente_ms")]
    pub client_ms: i64,
    #[serde(rename = "diferida")]
    pub deferred: bool,
    #[serde(rename = "detalle")]
    pub detail: Option<String>,
}

/// Datos de una línea nueva; el número y el encadenado los pone [`append`].
#[derive(Debug)]
pub struct NewEntry<'a> {
    pub server_ms: i64,
    pub client_ms: i64,
    pub deferred: bool,
    pub content: Content<'a>,
}

#[derive(Debug)]
pub enum Content<'a> {
    Jpeg { data: &'a [u8], clock: &'a str },
    Gap { detail: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct SignatureFile {
    #[serde(rename = "algoritmo")]
    algorithm: String,
    #[serde(rename = "manifiesto_sha256")]
    manifest_sha256: String,
    #[serde(rename = "sesion_sha256")]
    session_sha256: String,
    #[serde(rename = "firma")]
    signature: String,
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn genesis() -> String {
    "0".repeat(64)
}

fn signed_message(manifest_sha256: &str, session_sha256: &str) -> Vec<u8> {
    format!("aula-evidencias-v1\n{manifest_sha256}\n{session_sha256}\n").into_bytes()
}

fn read_or_empty(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// Añade una captura o un hueco. Nunca reescribe lo ya guardado.
pub fn append(folder: &Path, new: NewEntry<'_>) -> io::Result<Entry> {
    if folder.join(SIGNATURE_FILE).exists() {
        return Err(io::Error::other("la evidencia ya está sellada"));
    }
    let manifest = folder.join(MANIFEST_FILE);
    let existing = read_or_empty(&manifest)?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "el manifiesto tiene una línea incompleta",
        ));
    }
    let n = existing.lines().count() as u64 + 1;
    let previous_sha256 = existing
        .lines()
        .last()
        .map_or_else(genesis, |line| sha256_hex(line.as_bytes()));

    let (kind, file, sha256, detail) = match new.content {
        Content::Jpeg { data, clock } => {
            let name = format!("captura_{n:05}_{clock}.jpg");
            let path = folder.join(&name);
            match write_new(&path, data) {
                Ok(()) => {}
                // Un corte justo antes de anotar la línea deja la imagen ya escrita.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && fs::read(&path)? == data => {}
                Err(e) => return Err(e),
            }
            (Kind::Capture, Some(name), Some(sha256_hex(data)), None)
        }
        Content::Gap { detail } => (Kind::Gap, None, None, Some(detail)),
    };

    let entry = Entry {
        n,
        kind,
        file,
        sha256,
        previous_sha256,
        server_ms: new.server_ms,
        client_ms: new.client_ms,
        deferred: new.deferred,
        detail,
    };
    let mut line = serde_json::to_string(&entry)?;
    line.push('\n');
    let mut out = OpenOptions::new()
        .append(true)
        .create(true)
        .open(manifest)?;
    out.write_all(line.as_bytes())?;
    out.sync_data()?;
    Ok(entry)
}

/// Escribe `sesion.json` y la firma. Si ya está sellada no cambia nada.
pub fn seal(folder: &Path, session_json: &[u8], key: &SigningKey) -> io::Result<()> {
    let signature_path = folder.join(SIGNATURE_FILE);
    if signature_path.exists() {
        return Ok(());
    }
    let manifest_path = folder.join(MANIFEST_FILE);
    // Una sesión sin capturas también se sella, con el manifiesto vacío.
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(&manifest_path)?;
    let manifest = fs::read(manifest_path)?;
    fs::write(folder.join(SESSION_FILE), session_json)?;

    let manifest_sha256 = sha256_hex(&manifest);
    let session_sha256 = sha256_hex(session_json);
    let signature = key.sign(&signed_message(&manifest_sha256, &session_sha256));
    let content = serde_json::to_vec_pretty(&SignatureFile {
        algorithm: ALGORITHM.to_owned(),
        manifest_sha256,
        session_sha256,
        signature: hex::encode(signature.to_bytes()),
    })?;
    // El renombrado hace que la firma aparezca completa o no aparezca.
    let temporary = folder.join("manifiesto.sig.tmp");
    fs::write(&temporary, content)?;
    fs::rename(temporary, signature_path)
}

/// Resultado de verificar una carpeta.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub captures: usize,
    pub gaps: usize,
    pub deferred: usize,
    /// Vacío significa que la evidencia está íntegra.
    pub problems: Vec<String>,
}

fn check_signature(folder: &Path, manifest: &[u8], key: &VerifyingKey) -> Result<(), String> {
    let raw = fs::read(folder.join(SIGNATURE_FILE)).map_err(|e| format!("sin firma: {e}"))?;
    let file: SignatureFile =
        serde_json::from_slice(&raw).map_err(|e| format!("firma ilegible: {e}"))?;
    if file.algorithm != ALGORITHM {
        return Err(format!(
            "algoritmo de firma desconocido: {}",
            file.algorithm
        ));
    }
    let mut bytes = [0u8; 64];
    hex::decode_to_slice(&file.signature, &mut bytes).map_err(|_| "firma mal formada")?;
    key.verify(
        &signed_message(&file.manifest_sha256, &file.session_sha256),
        &Signature::from_bytes(&bytes),
    )
    .map_err(|_| "la firma no corresponde a la clave del servidor")?;
    if sha256_hex(manifest) != file.manifest_sha256 {
        return Err("el manifiesto fue modificado después de firmarse".to_owned());
    }
    let session =
        fs::read(folder.join(SESSION_FILE)).map_err(|e| format!("falta {SESSION_FILE}: {e}"))?;
    if sha256_hex(&session) != file.session_sha256 {
        return Err(format!("{SESSION_FILE} fue modificado después de firmarse"));
    }
    Ok(())
}

/// Comprueba firma, cadena, imágenes y que no sobre ningún archivo.
///
/// `key` debe venir de fuera de la carpeta que se verifica.
pub fn verify(folder: &Path, key: &VerifyingKey) -> io::Result<Report> {
    let manifest = fs::read(folder.join(MANIFEST_FILE))?;
    let mut report = Report::default();
    if let Err(problem) = check_signature(folder, &manifest, key) {
        report.problems.push(problem);
    }

    let mut expected: HashSet<String> = [MANIFEST_FILE, SIGNATURE_FILE, SESSION_FILE]
        .map(str::to_owned)
        .into();
    let mut previous = genesis();
    for (index, line) in String::from_utf8_lossy(&manifest).lines().enumerate() {
        let number = index as u64 + 1;
        let entry: Result<Entry, _> = serde_json::from_str(line);
        let chained = std::mem::replace(&mut previous, sha256_hex(line.as_bytes()));
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                report
                    .problems
                    .push(format!("línea {number} ilegible: {e}"));
                continue;
            }
        };
        if entry.n != number || entry.previous_sha256 != chained {
            report
                .problems
                .push(format!("cadena rota en la línea {number}"));
        }
        report.deferred += usize::from(entry.deferred);
        if entry.kind == Kind::Gap {
            report.gaps += 1;
            continue;
        }
        report.captures += 1;
        // El nombre viene del manifiesto: no se admite que salga de la carpeta.
        let Some(name) = entry
            .file
            .filter(|n| n.starts_with("captura_") && !n.contains(['/', '\\', ':']))
        else {
            report
                .problems
                .push(format!("nombre de archivo inválido en la línea {number}"));
            continue;
        };
        match fs::read(folder.join(&name)) {
            Ok(data) if entry.sha256.as_deref() == Some(sha256_hex(&data).as_str()) => {}
            Ok(_) => report.problems.push(format!("imagen alterada: {name}")),
            Err(_) => report.problems.push(format!("falta la imagen: {name}")),
        }
        expected.insert(name);
    }

    for item in fs::read_dir(folder)? {
        let name = item?.file_name().to_string_lossy().into_owned();
        if !expected.contains(&name) {
            report
                .problems
                .push(format!("archivo ajeno al manifiesto: {name}"));
        }
    }
    Ok(report)
}
