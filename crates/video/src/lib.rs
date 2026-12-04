//! Codificación de miniaturas, evidencias (JPEG de calidad fija) y video en vivo (H.264).
//! Dueño: `video-captura`. Por ahora solo las evidencias.

#![cfg_attr(test, allow(clippy::unwrap_used))]

use aula_captura::Frame;
use jpeg_encoder::{ColorType, Encoder};

#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    #[error("el fotograma no cabe en un JPEG o su tamaño no coincide")]
    BadFrame,
    #[error("codificación JPEG: {0}")]
    Jpeg(#[from] jpeg_encoder::EncodingError),
}

/// Codifica un fotograma BGRA. `quality` va de 1 a 100.
pub fn encode_jpeg(frame: &Frame, quality: u8) -> Result<Vec<u8>, EncodeError> {
    let (Ok(width), Ok(height)) = (u16::try_from(frame.ancho), u16::try_from(frame.alto)) else {
        return Err(EncodeError::BadFrame);
    };
    if width == 0 || height == 0 || frame.bgra.len() != usize::from(width) * usize::from(height) * 4
    {
        return Err(EncodeError::BadFrame);
    }
    let mut out = Vec::new();
    Encoder::new(&mut out, quality.clamp(1, 100)).encode(
        &frame.bgra,
        width,
        height,
        ColorType::Bgra,
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ancho: u32, alto: u32, bytes: usize) -> Frame {
        Frame {
            bgra: vec![128; bytes],
            ancho,
            alto,
            monitor: None,
        }
    }

    #[test]
    fn produces_a_jpeg_and_rejects_inconsistent_frames() {
        let jpeg = encode_jpeg(&frame(16, 8, 16 * 8 * 4), 70).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(encode_jpeg(&frame(16, 8, 10), 70).is_err());
        assert!(encode_jpeg(&frame(0, 8, 0), 70).is_err());
    }
}
