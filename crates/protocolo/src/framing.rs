//! Framing de cada stream: longitud varint + `Envelope`.
//!
//! Cada canal tiene un tamaño máximo y una lista de mensajes permitidos. El tamaño
//! se comprueba con la longitud anunciada, **antes** de acumular el cuerpo.

use prost::Message;

use crate::v1::{envelope::Body, Envelope};

/// Una longitud varint de 64 bits ocupa como mucho 10 bytes.
const MAX_PREFIX: usize = 10;

/// Canal por el que viaja un mensaje. Determina límites y mensajes admitidos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Stream bidireccional de órdenes.
    Control,
    /// Capturas de evidencia, miniaturas y video.
    Media,
    /// Una transferencia de archivo.
    File,
}

impl Channel {
    /// Tamaño máximo del `Envelope` serializado en este canal.
    pub const fn max_len(self) -> usize {
        match self {
            Channel::Control => 64 * 1024,
            Channel::Media => 8 * 1024 * 1024,
            Channel::File => 1024 * 1024,
        }
    }

    fn allows(self, body: &Body) -> bool {
        let channel = match body {
            Body::Capture(_) | Body::Thumbnail(_) | Body::VideoFrame(_) => Channel::Media,
            Body::FileChunk(_) | Body::FileDone(_) => Channel::File,
            // El resto son órdenes y respuestas cortas.
            _ => Channel::Control,
        };
        channel == self
    }
}

/// Errores de framing. Cualquiera de ellos obliga a cerrar el stream.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("mensaje de {len} bytes supera el máximo de {max} del canal")]
    TooLarge { len: u64, max: usize },
    #[error("prefijo de longitud inválido")]
    BadPrefix,
    #[error("protobuf inválido: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("mensaje sin cuerpo o de tipo desconocido")]
    EmptyBody,
    #[error("mensaje no admitido en el canal {0:?}")]
    WrongChannel(Channel),
}

fn check(envelope: &Envelope, channel: Channel) -> Result<(), FrameError> {
    let body = envelope.body.as_ref().ok_or(FrameError::EmptyBody)?;
    if channel.allows(body) {
        Ok(())
    } else {
        Err(FrameError::WrongChannel(channel))
    }
}

/// Serializa un mensaje con su prefijo de longitud.
pub fn encode(envelope: &Envelope, channel: Channel) -> Result<Vec<u8>, FrameError> {
    check(envelope, channel)?;
    let len = envelope.encoded_len();
    if len > channel.max_len() {
        return Err(FrameError::TooLarge {
            len: len as u64,
            max: channel.max_len(),
        });
    }
    Ok(envelope.encode_length_delimited_to_vec())
}

/// Decodificador incremental de un stream.
#[derive(Debug)]
pub struct Decoder {
    channel: Channel,
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn new(channel: Channel) -> Self {
        Self {
            channel,
            buffer: Vec::new(),
        }
    }

    /// Añade bytes recibidos de la red.
    ///
    /// El llamante debe vaciar con [`Decoder::next_message`] después de cada lectura
    /// y leer en bloques acotados; así el búfer nunca crece más de un mensaje y un bloque.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// Devuelve el siguiente mensaje completo, o `None` si faltan bytes.
    pub fn next_message(&mut self) -> Result<Option<Envelope>, FrameError> {
        let Some(prefix_len) = self
            .buffer
            .iter()
            .take(MAX_PREFIX)
            .position(|b| b & 0x80 == 0)
            .map(|i| i + 1)
        else {
            return if self.buffer.len() >= MAX_PREFIX {
                Err(FrameError::BadPrefix)
            } else {
                Ok(None)
            };
        };
        let len = prost::encoding::decode_varint(&mut &self.buffer[..prefix_len])
            .map_err(|_| FrameError::BadPrefix)?;
        let max = self.channel.max_len();
        if len > max as u64 {
            return Err(FrameError::TooLarge { len, max });
        }
        let end = prefix_len + len as usize;
        if self.buffer.len() < end {
            return Ok(None);
        }
        let envelope = Envelope::decode(&self.buffer[prefix_len..end])?;
        self.buffer.drain(..end);
        check(&envelope, self.channel)?;
        Ok(Some(envelope))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1::{Capture, RegistrationSubmit};

    fn registration() -> Envelope {
        Envelope {
            id: 7,
            sent_at_ms: 1_000,
            body: Some(Body::RegistrationSubmit(RegistrationSubmit {
                code: "A-2024-017".into(),
                full_name: "María José Pérez".into(),
            })),
        }
    }

    #[test]
    fn round_trip_byte_by_byte() {
        let bytes = encode(&registration(), Channel::Control).unwrap();
        let mut decoder = Decoder::new(Channel::Control);
        for (i, byte) in bytes.iter().enumerate() {
            decoder.push(&[*byte]);
            let message = decoder.next_message().unwrap();
            if i + 1 < bytes.len() {
                assert!(message.is_none());
            } else {
                assert_eq!(message, Some(registration()));
            }
        }
    }

    #[test]
    fn two_messages_in_one_read() {
        let mut bytes = encode(&registration(), Channel::Control).unwrap();
        bytes.extend(bytes.clone());
        let mut decoder = Decoder::new(Channel::Control);
        decoder.push(&bytes);
        assert!(decoder.next_message().unwrap().is_some());
        assert!(decoder.next_message().unwrap().is_some());
        assert!(decoder.next_message().unwrap().is_none());
    }

    #[test]
    fn oversized_length_is_rejected_before_the_body_arrives() {
        let mut prefix = Vec::new();
        prost::encoding::encode_varint(Channel::Control.max_len() as u64 + 1, &mut prefix);
        let mut decoder = Decoder::new(Channel::Control);
        decoder.push(&prefix);
        assert!(matches!(
            decoder.next_message(),
            Err(FrameError::TooLarge { .. })
        ));
    }

    #[test]
    fn endless_prefix_is_rejected() {
        let mut decoder = Decoder::new(Channel::Control);
        decoder.push(&[0xFF; MAX_PREFIX]);
        assert!(matches!(decoder.next_message(), Err(FrameError::BadPrefix)));
    }

    #[test]
    fn capture_is_not_accepted_on_control() {
        let envelope = Envelope {
            id: 1,
            sent_at_ms: 0,
            body: Some(Body::Capture(Capture::default())),
        };
        assert!(matches!(
            encode(&envelope, Channel::Control),
            Err(FrameError::WrongChannel(_))
        ));
        let mut decoder = Decoder::new(Channel::Control);
        decoder.push(&envelope.encode_length_delimited_to_vec());
        assert!(matches!(
            decoder.next_message(),
            Err(FrameError::WrongChannel(_))
        ));
    }

    /// Humo de robustez: bytes pseudoaleatorios nunca provocan pánico.
    /// El objetivo de `cargo-fuzz` está en `fuzz/`.
    #[test]
    fn random_input_never_panics() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..5_000 {
            let mut decoder = Decoder::new(Channel::Control);
            let bytes: Vec<u8> = (0..64)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 24) as u8
                })
                .collect();
            decoder.push(&bytes);
            while let Ok(Some(_)) = decoder.next_message() {}
        }
    }
}
