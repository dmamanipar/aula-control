//! Captura en linux. Dueño: agente-linux-macos: X11 (MIT-SHM) y Wayland (portal ScreenCast + PipeWire).

use crate::{Capturador, ErrorCaptura};

pub(crate) fn crear() -> Result<Box<dyn Capturador>, ErrorCaptura> {
    Err(ErrorCaptura::NoImplementado)
}
