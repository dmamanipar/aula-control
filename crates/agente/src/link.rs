//! Conexión con el servidor y reconexión. Las órdenes y las capturas van por streams
//! distintos para que una imagen grande no retrase el control.

use std::net::SocketAddr;
use std::time::Duration;

use aula_protocolo::quic::{self, FramedRecv, FramedSend, TransportError};
use aula_protocolo::v1::{self, envelope::Body, Envelope};
use aula_protocolo::Channel;
use aula_seguridad::SERVER_NAME;
use quinn::{Connection, Endpoint};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::capture::now_ms;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const RETRY: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(crate) struct Outbox {
    /// Para abrir los streams de las entregas.
    pub connection: Connection,
    pub control: mpsc::UnboundedSender<Body>,
    pub media: mpsc::UnboundedSender<v1::Capture>,
}

#[derive(Debug)]
pub(crate) enum Event {
    Connected(Outbox),
    Message(Envelope),
    /// Stream abierto por el servidor para entregar un archivo.
    File(FramedRecv),
    Disconnected,
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn session(
    endpoint: &Endpoint,
    server: SocketAddr,
    events: &mpsc::Sender<Event>,
) -> Result<(), BoxError> {
    let connecting = endpoint.connect(server, SERVER_NAME)?;
    let connection: Connection = tokio::time::timeout(CONNECT_TIMEOUT, connecting).await??;
    let (send, recv) = connection.open_bi().await?;
    let mut control = FramedSend::new(send, Channel::Control);
    let mut incoming = FramedRecv::new(recv, Channel::Control);
    let hello = v1::AgentHello {
        hostname: std::env::var("COMPUTERNAME").unwrap_or_default(),
        os: std::env::consts::OS.to_owned(),
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
        ..Default::default()
    };
    control
        .send(&quic::envelope(0, now_ms(), Body::AgentHello(hello)))
        .await?;
    let mut media = FramedSend::new(connection.open_uni().await?, Channel::Media);

    let (control_tx, mut control_rx) = mpsc::unbounded_channel::<Body>();
    let (media_tx, mut media_rx) = mpsc::unbounded_channel::<v1::Capture>();
    // La hora de envío se pone aquí: el servidor calcula con ella la antigüedad.
    let control_writer = tokio::spawn(async move {
        while let Some(body) = control_rx.recv().await {
            control.send(&quic::envelope(0, now_ms(), body)).await?;
        }
        Ok::<_, TransportError>(())
    });
    let media_writer = tokio::spawn(async move {
        while let Some(capture) = media_rx.recv().await {
            let seq = capture.seq;
            let message = quic::envelope(seq, now_ms(), Body::Capture(capture));
            media.send(&message).await?;
        }
        Ok::<_, TransportError>(())
    });

    let outbox = Outbox {
        connection: connection.clone(),
        control: control_tx,
        media: media_tx,
    };
    events.send(Event::Connected(outbox)).await?;
    let files = tokio::spawn({
        let (connection, events) = (connection.clone(), events.clone());
        async move {
            while let Ok(stream) = connection.accept_uni().await {
                let recv = FramedRecv::new(stream, Channel::File);
                if events.send(Event::File(recv)).await.is_err() {
                    break;
                }
            }
        }
    });
    let result = loop {
        match incoming.recv().await {
            Ok(Some(message)) => events.send(Event::Message(message)).await?,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e.into()),
        }
    };
    control_writer.abort();
    media_writer.abort();
    files.abort();
    connection.close(0u32.into(), b"fin");
    result
}

/// Mantiene la conexión hasta que nadie escuche los eventos.
pub(crate) async fn maintain(
    tls: rustls::ClientConfig,
    server: SocketAddr,
    events: mpsc::Sender<Event>,
) {
    let endpoint = match quic::client_endpoint(tls, server) {
        Ok(endpoint) => endpoint,
        Err(e) => {
            warn!("no se pudo preparar la red: {e}");
            return;
        }
    };
    while !events.is_closed() {
        if let Err(e) = session(&endpoint, server, &events).await {
            debug!("sin conexión: {e}");
        }
        if events.send(Event::Disconnected).await.is_err() {
            return;
        }
        tokio::time::sleep(RETRY).await;
    }
}
