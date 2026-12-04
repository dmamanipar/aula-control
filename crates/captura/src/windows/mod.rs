//! Captura en windows. Dueño: agente-windows: Desktop Duplication (DXGI), respaldo Windows.Graphics.Capture.

use crate::{Capturador, ErrorCaptura};

pub(crate) fn crear() -> Result<Box<dyn Capturador>, ErrorCaptura> {
    Err(ErrorCaptura::NoImplementado)
}
