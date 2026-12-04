//! Nombres de archivo que llegan por la red. Los usan quien descarga y quien recibe
//! entregas: nada de lo que llegue puede salir de su carpeta ni pisar un archivo.

use std::io;
use std::path::{Path, PathBuf};

/// Identificador de transferencia: se usa dentro de nombres de archivo.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Nombre que se puede crear tal cual en cualquier sistema, o `None`.
pub fn safe_name(name: &str) -> Option<&str> {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    // Las marcas de dirección del texto disfrazan la extensión: «fdp.exe» se lee «exe.pdf».
    let disguising = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let forbidden = |c: char| c.is_control() || disguising(c) || "\\/:*?\"<>|".contains(c);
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

/// Marca un archivo como venido de la red para que Windows avise antes de abrirlo.
/// En otros sistemas, o en discos sin esa función, no hace nada.
pub fn mark_from_network(path: &Path) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

/// Mueve `part` a un nombre libre dentro de `folder`: `informe.pdf`, `informe (2).pdf`...
/// `name` debe haber pasado por [`safe_name`].
pub fn publish(part: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_network_cannot_escape_the_folder() {
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "..\\x",
            "a/b",
            "C:x",
            "x:flujo",
            "nul",
            "CON.txt",
            "com1.log",
            "fin.",
            "fin ",
            ".oculto",
            "a\nb",
            "informe\u{202E}fdp.exe",
            "a\u{2067}b",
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
        let dir = std::env::temp_dir().join(format!("aula-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "viejo").unwrap();
        let part = dir.join(".1.part");
        std::fs::write(&part, "nuevo").unwrap();
        let target = publish(&part, &dir, "a.txt").unwrap();
        assert_eq!(target, dir.join("a (2).txt"));
        assert_eq!(std::fs::read_to_string(target).unwrap(), "nuevo");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "viejo");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
