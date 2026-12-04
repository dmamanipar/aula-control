//! Canales QUIC: un stream bidireccional de control y streams unidireccionales de medios,
//! abiertos por el agente. Cada descarga usa un stream unidireccional que abre el
//! servidor, y cada entrega un stream bidireccional que abre el agente. El TLS lo prepara `aula-seguridad`.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, Connection, Endpoint, RecvStream, SendStream, TransportConfig};
use rustls::pki_types::CertificateDer;

use crate::framing::{encode, Channel, Decoder, FrameError};
use crate::v1::{envelope::Body, Envelope};

const KEEP_ALIVE: Duration = Duration::from_secs(3);
const IDLE_TIMEOUT_MS: u32 = 10_000;
const READ_BLOCK: usize = 16 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("lectura: {0}")]
    Read(#[from] quinn::ReadError),
    #[error("escritura: {0}")]
    Write(#[from] quinn::WriteError),
    #[error("la otra parte no recibió todo")]
    Interrupted,
}

/// Construye un mensaje.
pub fn envelope(id: u64, sent_at_ms: i64, body: Body) -> Envelope {
    Envelope {
        id,
        sent_at_ms,
        body: Some(body),
    }
}

fn transport(incoming_bidi: u8, incoming_uni: u8) -> Arc<TransportConfig> {
    let mut config = TransportConfig::default();
    config.keep_alive_interval(Some(KEEP_ALIVE));
    config.max_idle_timeout(Some(quinn::VarInt::from_u32(IDLE_TIMEOUT_MS).into()));
    config.max_concurrent_bidi_streams(incoming_bidi.into());
    config.max_concurrent_uni_streams(incoming_uni.into());
    Arc::new(config)
}

pub fn server_endpoint(tls: rustls::ServerConfig, address: SocketAddr) -> io::Result<Endpoint> {
    let crypto = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    // Bidireccionales: el de control y hasta 4 entregas a la vez.
    config.transport_config(transport(5, 4));
    Endpoint::server(config, address)
}

/// Extremo del agente para hablar con un servidor de la familia de `server`.
pub fn client_endpoint(tls: rustls::ClientConfig, server: SocketAddr) -> io::Result<Endpoint> {
    let crypto = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    // El servidor solo abre streams para entregar archivos pedidos.
    config.transport_config(transport(0, 4));
    let local: SocketAddr = if server.is_ipv4() {
        (std::net::Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let mut endpoint = Endpoint::client(local)?;
    endpoint.set_default_client_config(config);
    Ok(endpoint)
}

/// Certificado (DER) que presentó la otra parte, ya verificado en el saludo TLS.
pub fn peer_certificate(connection: &Connection) -> Option<Vec<u8>> {
    let identity = connection.peer_identity()?;
    let chain = identity.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    chain.first().map(|c| c.as_ref().to_vec())
}

#[derive(Debug)]
pub struct FramedSend {
    stream: SendStream,
    channel: Channel,
}

impl FramedSend {
    pub fn new(stream: SendStream, channel: Channel) -> Self {
        Self { stream, channel }
    }

    pub async fn send(&mut self, message: &Envelope) -> Result<(), TransportError> {
        let bytes = encode(message, self.channel)?;
        self.stream.write_all(&bytes).await?;
        Ok(())
    }

    pub fn set_priority(&self, priority: i32) -> Result<(), quinn::ClosedStream> {
        self.stream.set_priority(priority)
    }

    /// Cierra el stream y espera a que la otra parte confirme todos los bytes.
    pub async fn finish(mut self) -> Result<(), TransportError> {
        let _ = self.stream.finish();
        match self.stream.stopped().await {
            Ok(None) => Ok(()),
            _ => Err(TransportError::Interrupted),
        }
    }
}

#[derive(Debug)]
pub struct FramedRecv {
    stream: RecvStream,
    decoder: Decoder,
    block: Vec<u8>,
}

impl FramedRecv {
    pub fn new(stream: RecvStream, channel: Channel) -> Self {
        Self {
            stream,
            decoder: Decoder::new(channel),
            block: vec![0; READ_BLOCK],
        }
    }

    /// Siguiente mensaje, o `None` si el stream terminó. Se puede cancelar sin perder datos.
    pub async fn recv(&mut self) -> Result<Option<Envelope>, TransportError> {
        loop {
            if let Some(message) = self.decoder.next_message()? {
                return Ok(Some(message));
            }
            match self.stream.read(&mut self.block).await? {
                Some(n) => self.decoder.push(&self.block[..n]),
                None => return Ok(None),
            }
        }
    }
}
