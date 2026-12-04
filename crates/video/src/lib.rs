//! Codificación de miniaturas, evidencias (JPEG de calidad fija) y video en vivo (H.264).
//! Dueño: `video-captura`. Por ahora las evidencias y las miniaturas.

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

/// Reduce por promedio de bloques hasta `max_width` de ancho y codifica. Nunca amplía.
/// Devuelve el JPEG con su ancho y alto.
pub fn thumbnail(
    frame: &Frame,
    max_width: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32), EncodeError> {
    let (width, height) = (frame.ancho as usize, frame.alto as usize);
    if width == 0 || height == 0 || frame.bgra.len() != width * height * 4 {
        return Err(EncodeError::BadFrame);
    }
    // Cada píxel de salida promedia un bloque de `step` x `step`.
    let step = width.div_ceil(max_width.max(1) as usize).min(height);
    let (out_width, out_height) = (width / step, height / step);
    let mut bgra = Vec::with_capacity(out_width * out_height * 4);
    for y in 0..out_height {
        for x in 0..out_width {
            let mut sum = [0_u32; 4];
            for row in y * step..(y + 1) * step {
                let start = (row * width + x * step) * 4;
                for pixel in frame.bgra[start..start + step * 4].as_chunks::<4>().0 {
                    for (total, value) in sum.iter_mut().zip(pixel) {
                        *total += u32::from(*value);
                    }
                }
            }
            let count = (step * step) as u32;
            bgra.extend(sum.map(|total| (total / count) as u8));
        }
    }
    let small = Frame {
        bgra,
        ancho: out_width as u32,
        alto: out_height as u32,
        monitor: frame.monitor,
    };
    let jpeg = encode_jpeg(&small, quality)?;
    Ok((jpeg, small.ancho, small.alto))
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
    fn thumbnails_shrink_and_never_enlarge() {
        let size = |w, h, max| {
            let (_, width, height) =
                thumbnail(&frame(w, h, (w * h * 4) as usize), max, 60).unwrap();
            (width, height)
        };
        assert_eq!(size(1920, 1080, 320), (320, 180));
        assert_eq!(size(3840, 1080, 320), (320, 90));
        assert_eq!(size(100, 50, 320), (100, 50));
        // Una imagen muy apaisada no se queda sin alto.
        assert_eq!(size(1000, 2, 10), (500, 1));
        assert!(thumbnail(&frame(8, 8, 3), 4, 60).is_err());
    }

    #[test]
    fn produces_a_jpeg_and_rejects_inconsistent_frames() {
        let jpeg = encode_jpeg(&frame(16, 8, 16 * 8 * 4), 70).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(encode_jpeg(&frame(16, 8, 10), 70).is_err());
        assert!(encode_jpeg(&frame(0, 8, 0), 70).is_err());
    }
}
