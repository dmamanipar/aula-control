//! Captura en Windows. Dueño: agente-windows.
//!
//! Usa GDI sobre el escritorio virtual (todos los monitores): suficiente para una
//! captura cada varios segundos. Pendiente: Desktop Duplication (DXGI) para la vista
//! en vivo (F-004) y el escritorio seguro desde el servicio (F-013).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
    SRCCOPY,
};
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::{Capturador, ErrorCaptura, Frame, Geometria};

/// Límite de cordura: 16 pantallas 4K.
const MAX_PIXELS: u64 = 16 * 3840 * 2160;

#[derive(Debug)]
struct Gdi;

pub(crate) fn crear() -> Result<Box<dyn Capturador>, ErrorCaptura> {
    Ok(Box::new(Gdi))
}

fn system_error(call: &str) -> ErrorCaptura {
    // SAFETY: GetLastError no tiene precondiciones.
    let code = unsafe { GetLastError() };
    if code == ERROR_ACCESS_DENIED {
        // Escritorio de UAC, bloqueo o inicio de sesión.
        ErrorCaptura::EscritorioSeguro
    } else {
        ErrorCaptura::Sistema(format!("{call}: error {code}"))
    }
}

/// DC de la pantalla; se libera al salir de ámbito.
struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: el DC se obtuvo con GetDC(null) en este mismo hilo y se libera una vez.
        unsafe { ReleaseDC(null_mut(), self.0) };
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: DC creado con CreateCompatibleDC y propiedad exclusiva de este valor.
        unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: mapa de bits propio; el DC que lo tenía seleccionado ya se destruyó
        // porque se declara después y se libera antes.
        unsafe { DeleteObject(self.0) };
    }
}

impl Capturador for Gdi {
    fn geometria(&mut self) -> Result<Geometria, ErrorCaptura> {
        // SAFETY: cambia solo el contexto DPI del hilo actual, con una constante válida.
        // Sin esto Windows devolvería coordenadas escaladas y la captura saldría recortada.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // SAFETY: GetSystemMetrics no tiene precondiciones.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        let size = |v: i32| u32::try_from(v).ok().filter(|v| *v > 0);
        let (Some(ancho), Some(alto)) = (size(width), size(height)) else {
            return Err(ErrorCaptura::Sistema("no hay pantalla".to_owned()));
        };
        if u64::from(ancho) * u64::from(alto) > MAX_PIXELS {
            return Err(ErrorCaptura::Sistema(
                "escritorio demasiado grande".to_owned(),
            ));
        }
        Ok(Geometria {
            izquierda: left,
            arriba: top,
            ancho,
            alto,
        })
    }

    fn capturar(&mut self) -> Result<Frame, ErrorCaptura> {
        let area = self.geometria()?;
        let (width, height) = (area.ancho as i32, area.alto as i32);

        // SAFETY: GetDC(null) pide el DC de toda la pantalla.
        let screen = ScreenDc(unsafe { GetDC(null_mut()) });
        if screen.0.is_null() {
            return Err(system_error("GetDC"));
        }

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Negativo: filas de arriba abajo.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        // SAFETY: `info` es válido durante la llamada y `bits` recibe el puntero a los píxeles.
        let bitmap = Bitmap(unsafe {
            CreateDIBSection(screen.0, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0)
        });
        if bitmap.0.is_null() || bits.is_null() {
            return Err(system_error("CreateDIBSection"));
        }

        // SAFETY: `screen.0` es un DC válido.
        let memory = MemoryDc(unsafe { CreateCompatibleDC(screen.0) });
        if memory.0.is_null() {
            return Err(system_error("CreateCompatibleDC"));
        }
        // SAFETY: DC y mapa de bits válidos y compatibles.
        unsafe { SelectObject(memory.0, bitmap.0) };
        // SAFETY: el destino mide exactamente width x height.
        let copied = unsafe {
            BitBlt(
                memory.0,
                0,
                0,
                width,
                height,
                screen.0,
                area.izquierda,
                area.arriba,
                SRCCOPY | CAPTUREBLT,
            )
        };
        if copied == 0 {
            return Err(system_error("BitBlt"));
        }

        let length = area.ancho as usize * area.alto as usize * 4;
        // SAFETY: la sección DIB de 32 bits tiene `length` bytes, vive mientras `bitmap`
        // y GDI terminó de escribir porque BitBlt es síncrono en este hilo.
        let bgra = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), length) }.to_vec();
        Ok(Frame {
            bgra,
            ancho: area.ancho,
            alto: area.alto,
            monitor: None,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Requiere un escritorio real: `cargo test -p aula-captura -- --ignored`.
    /// No guarda ni muestra la imagen.
    #[test]
    #[ignore = "necesita una sesión de escritorio"]
    #[allow(clippy::unwrap_used)]
    fn captures_the_whole_desktop() {
        let mut capturer = super::crear().unwrap();
        let area = capturer.geometria().unwrap();
        let frame = capturer.capturar().unwrap();
        assert_eq!((frame.ancho, frame.alto), (area.ancho, area.alto));
        assert_eq!(frame.bgra.len(), (area.ancho * area.alto * 4) as usize);
        assert!(frame.bgra.chunks(4).any(|p| p[..3] != [0, 0, 0]));
    }
}
