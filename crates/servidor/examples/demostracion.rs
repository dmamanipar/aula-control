//! Sesión simulada de un minuto para probar el verificador:
//! `cargo run -p aula-servidor --example demostracion -- <carpeta-de-datos>`

use std::path::PathBuf;

use aula_servidor::sessions::{CaptureInput, SessionParams};
use aula_servidor::{now_ms, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(std::env::args().nth(1).ok_or("falta la carpeta de datos")?);
    std::fs::create_dir_all(&dir)?;
    let server = Server::open(&dir).await?;
    // Usa horas pasadas para no tener que esperar.
    let start = now_ms() - 120_000;
    server
        .register("PC-DEMO", "A-2024-017", "María José Pérez", start)
        .await?;
    let params = SessionParams {
        duration_ms: 60_000,
        capture_interval_ms: 10_000,
        jpeg_quality: 70,
    };
    let session = server
        .start_session("PC-DEMO", params, "docente", start)
        .await?;
    for seq in 0..=6_u8 {
        let at = start + i64::from(seq) * 10_000;
        // Bytes de relleno con cabecera JPEG: no es una imagen visible.
        let data = [0xFF, 0xD8, 0xFF, 0xE0, seq];
        let capture = CaptureInput {
            session_id: &session.id,
            seq: i64::from(seq) + 1,
            jpeg: &data,
            client_captured_ms: at,
            client_sent_ms: at,
            deferred: false,
        };
        server.add_capture("PC-DEMO", capture, at).await?;
    }
    // Una vuelta para cerrar y otra, pasado el margen, para sellar.
    let closed = now_ms();
    server.tick(closed).await?;
    server.tick(closed + 10_000).await?;
    println!("Evidencias: {}", server.folder_of(&session).display());
    println!(
        "Clave pública: {}",
        dir.join("clave_servidor.pub").display()
    );
    server.close().await;
    Ok(())
}
