//! Agente de Aula Control: servicio del sistema + agente de sesión de usuario.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

fn main() {
    if let Err(e) = aula_captura::capturador_del_sistema() {
        eprintln!("captura no disponible todavía: {e:?}");
    }
    #[cfg(windows)]
    windows::ejecutar();
    #[cfg(target_os = "linux")]
    linux::ejecutar();
    #[cfg(target_os = "macos")]
    macos::ejecutar();
}
