//! Captura en macos. Dueño: agente-linux-macos: ScreenCaptureKit.

use crate::{Capturador, ErrorCaptura};

pub(crate) fn crear() -> Result<Box<dyn Capturador>, ErrorCaptura> {
    Err(ErrorCaptura::NoImplementado)
}
