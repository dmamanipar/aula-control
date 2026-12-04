//! Clave Ed25519 con la que el servidor sella las evidencias.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use ed25519_dalek::{SigningKey, VerifyingKey};

pub const PRIVATE_KEY_FILE: &str = "clave_servidor.key";
pub const PUBLIC_KEY_FILE: &str = "clave_servidor.pub";

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

fn decode_32(text: &str) -> io::Result<[u8; 32]> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text.trim(), &mut out).map_err(|_| invalid("clave mal formada"))?;
    Ok(out)
}

/// Carga la clave de `dir`, o la crea la primera vez.
///
/// En Unix el archivo privado queda con permisos 0600. En Windows hereda la ACL de
/// la carpeta de datos, que el instalador debe restringir a la cuenta del servicio.
pub fn load_or_create(dir: &Path) -> io::Result<SigningKey> {
    let private = dir.join(PRIVATE_KEY_FILE);
    let key = match fs::read_to_string(&private) {
        Ok(text) => SigningKey::from_bytes(&decode_32(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).map_err(|_| io::Error::other("sin generador aleatorio"))?;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&private)?;
            file.write_all(hex::encode(seed).as_bytes())?;
            file.sync_all()?;
            SigningKey::from_bytes(&seed)
        }
        Err(e) => return Err(e),
    };
    fs::write(
        dir.join(PUBLIC_KEY_FILE),
        hex::encode(key.verifying_key().to_bytes()),
    )?;
    Ok(key)
}

/// Lee una clave pública en hexadecimal.
pub fn read_public(path: &Path) -> io::Result<VerifyingKey> {
    let bytes = decode_32(&fs::read_to_string(path)?)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| invalid("clave pública inválida"))
}
