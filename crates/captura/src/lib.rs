//! Interfaz común de captura de pantalla.
//!
//! Dueño de este archivo y de `comun/`: subagente `video-captura`.
//! Cada sistema operativo implementa [`Capturador`] en su módulo
//! (`windows/`, `linux/`, `macos/`), cuyo dueño es el especialista de ese SO.

pub mod comun;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Un fotograma capturado en BGRA de 8 bits por canal.
#[derive(Debug, Clone)]
pub struct Frame {
    pub bgra: Vec<u8>,
    pub ancho: u32,
    pub alto: u32,
    /// Índice del monitor; `None` = escritorio virtual completo.
    pub monitor: Option<u32>,
}

/// Geometría del escritorio virtual (todos los monitores).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometria {
    pub izquierda: i32,
    pub arriba: i32,
    pub ancho: u32,
    pub alto: u32,
}

/// Errores de captura. Un error no se oculta: el agente lo informa como `CaptureGap`.
#[derive(Debug)]
pub enum ErrorCaptura {
    /// Escritorio seguro (UAC, inicio de sesión) no accesible.
    EscritorioSeguro,
    /// El sistema denegó el permiso (portal de Wayland, TCC de macOS).
    PermisoDenegado(String),
    /// Cualquier otro fallo de la API del sistema.
    Sistema(String),
    /// No hay implementación para esta plataforma todavía.
    NoImplementado,
}

/// Lo que implementa cada plataforma.
pub trait Capturador: Send {
    fn geometria(&mut self) -> Result<Geometria, ErrorCaptura>;
    fn capturar(&mut self) -> Result<Frame, ErrorCaptura>;
}

/// Devuelve el capturador del sistema operativo actual.
pub fn capturador_del_sistema() -> Result<Box<dyn Capturador>, ErrorCaptura> {
    #[cfg(windows)]
    return windows::crear();
    #[cfg(target_os = "linux")]
    return linux::crear();
    #[cfg(target_os = "macos")]
    return macos::crear();
    #[allow(unreachable_code)]
    Err(ErrorCaptura::NoImplementado)
}
