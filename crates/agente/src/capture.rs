//! Hilo propio de captura y codificación: son llamadas bloqueantes y el capturador
//! no debe cambiar de hilo.

use std::time::{SystemTime, UNIX_EPOCH};

use aula_captura::{Capturador, ErrorCaptura};
use aula_protocolo::v1::capture_gap::Cause;
use tokio::sync::mpsc;

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[derive(Debug)]
pub(crate) enum Request {
    Evidence { session_id: String, quality: u8 },
    Thumbnail { max_width: u32 },
}

#[derive(Debug)]
pub(crate) enum Taken {
    Evidence(Shot),
    /// Una miniatura que falla se omite: la siguiente llega enseguida.
    Thumbnail(Option<Image>),
}

#[derive(Debug)]
pub(crate) struct Shot {
    pub session_id: String,
    pub taken_at_ms: i64,
    pub result: Result<Image, (Cause, String)>,
}

#[derive(Debug)]
pub(crate) struct Image {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn take(capturer: &mut dyn Capturador, quality: u8) -> Result<Image, (Cause, String)> {
    let frame = capturer.capturar().map_err(|e| match e {
        ErrorCaptura::EscritorioSeguro => (Cause::SecureDesktop, String::new()),
        ErrorCaptura::PermisoDenegado(d) => (Cause::PermissionDenied, d),
        ErrorCaptura::Sistema(d) => (Cause::CaptureError, d),
        ErrorCaptura::NoImplementado => (
            Cause::CaptureError,
            "captura no disponible en este sistema".to_owned(),
        ),
    })?;
    let jpeg = aula_video::encode_jpeg(&frame, quality)
        .map_err(|e| (Cause::CaptureError, e.to_string()))?;
    Ok(Image {
        jpeg,
        width: frame.ancho,
        height: frame.alto,
    })
}

const THUMBNAIL_QUALITY: u8 = 60;

fn shrink(capturer: &mut dyn Capturador, max_width: u32) -> Option<Image> {
    let frame = capturer.capturar().ok()?;
    let (jpeg, width, height) = aula_video::thumbnail(&frame, max_width, THUMBNAIL_QUALITY).ok()?;
    Some(Image {
        jpeg,
        width,
        height,
    })
}

/// Lanza el hilo. Termina cuando se cierra cualquiera de los dos canales.
pub(crate) fn spawn(
    mut capturer: Box<dyn Capturador>,
) -> std::io::Result<(mpsc::Sender<Request>, mpsc::Receiver<Taken>)> {
    // Dos plazas: una evidencia puede esperar detrás de una miniatura sin perderse.
    let (requests, mut incoming) = mpsc::channel::<Request>(2);
    let (outgoing, shots) = mpsc::channel(2);
    std::thread::Builder::new()
        .name("captura".to_owned())
        .spawn(move || {
            while let Some(request) = incoming.blocking_recv() {
                let taken = match request {
                    Request::Evidence {
                        session_id,
                        quality,
                    } => Taken::Evidence(Shot {
                        taken_at_ms: now_ms(),
                        session_id,
                        result: take(capturer.as_mut(), quality),
                    }),
                    Request::Thumbnail { max_width } => {
                        Taken::Thumbnail(shrink(capturer.as_mut(), max_width))
                    }
                };
                if outgoing.blocking_send(taken).is_err() {
                    break;
                }
            }
        })?;
    Ok((requests, shots))
}
