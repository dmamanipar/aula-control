//! Ejecutable del servidor de aula. Dueño: `servidor-sesiones`.
//!
//! La consola de texto es provisional: la sustituirá la API para la consola Tauri.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use aula_protocolo::quic;
use aula_seguridad::Identity;
use aula_servidor::net::{CommandError, Hub};
use aula_servidor::sessions::SessionParams;
use aula_servidor::Server;
use tokio::io::{AsyncBufReadExt, BufReader};

const USAGE: &str = "uso: aula-servidor <carpeta-datos> <carpeta-pki>/servidor [ip:puerto]";
const DEFAULT_ADDRESS: &str = "0.0.0.0:9500";
const HELP: &str = "órdenes:
  equipos                                 lista equipos
  formulario <equipo>                     pide código y nombre
  iniciar <equipo> <minutos> [segundos]   inicia sesión (captura cada 10 s)
  ampliar <equipo> <minutos>
  finalizar <equipo>
  salir";
const ACTOR: &str = "consola";
const JPEG_QUALITY: i64 = 70;

type BoxError = Box<dyn std::error::Error>;

fn minutes_to_ms(text: &str) -> Option<i64> {
    let minutes: f64 = text.parse().ok()?;
    (minutes.is_finite() && minutes > 0.0).then_some((minutes * 60_000.0) as i64)
}

fn clock_text(ms: i64) -> String {
    format!("{:02}:{:02}", ms / 60_000, ms / 1_000 % 60)
}

/// Ejecuta una orden; devuelve el texto a mostrar.
async fn run(hub: &Hub, words: &[&str]) -> Result<String, CommandError> {
    Ok(match words {
        ["equipos"] => {
            let hosts = hub.hosts().await?;
            if hosts.is_empty() {
                return Ok("ningún equipo conectado".to_owned());
            }
            hosts
                .iter()
                .map(|h| {
                    format!(
                        "{}  {}  {}  {}",
                        h.host,
                        if h.connected {
                            "conectado"
                        } else {
                            "desconectado"
                        },
                        match (&h.participant, h.pending_form) {
                            (_, true) => "esperando formulario".to_owned(),
                            (Some(p), false) => format!("{} {}", p.code, p.full_name),
                            (None, false) => "sin registro".to_owned(),
                        },
                        h.remaining_ms
                            .map_or_else(String::new, |ms| format!("quedan {}", clock_text(ms)))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        ["formulario", host] => {
            hub.request_registration(host).await?;
            "formulario enviado".to_owned()
        }
        ["iniciar", host, minutes, rest @ ..] => {
            let interval = match rest {
                [] => Some(10),
                [seconds] => seconds.parse::<i64>().ok(),
                _ => None,
            };
            let (Some(duration_ms), Some(interval)) = (minutes_to_ms(minutes), interval) else {
                return Ok(HELP.to_owned());
            };
            let params = SessionParams {
                duration_ms,
                capture_interval_ms: interval.saturating_mul(1_000),
                jpeg_quality: JPEG_QUALITY,
            };
            let session = hub.start_session(host, params, ACTOR).await?;
            format!("sesión {} iniciada", session.id)
        }
        ["ampliar", host, minutes] => {
            let Some(extra) = minutes_to_ms(minutes) else {
                return Ok(HELP.to_owned());
            };
            let session = hub.extend(host, extra, ACTOR).await?;
            let left = session.remaining_ms(aula_servidor::now_ms());
            format!("ampliada; quedan {}", clock_text(left))
        }
        ["finalizar", host] => {
            hub.stop(host, ACTOR).await?;
            "sesión finalizada".to_owned()
        }
        _ => HELP.to_owned(),
    })
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt().with_target(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (data, pki, address) = match args.as_slice() {
        [data, pki] => (data, pki, DEFAULT_ADDRESS),
        [data, pki, address] => (data, pki, address.as_str()),
        _ => return Err(USAGE.into()),
    };
    let data = PathBuf::from(data);
    std::fs::create_dir_all(&data)?;
    let address: SocketAddr = address.parse()?;
    let tls = Identity::load(PathBuf::from(pki).as_path())?.server_tls()?;

    let server = Arc::new(Server::open(&data).await?);
    let endpoint = quic::server_endpoint(tls, address)?;
    println!("escuchando en UDP {}\n{HELP}", endpoint.local_addr()?);
    let name = "aula-servidor".to_owned();
    let hub = Hub::new(server, name, String::new());
    let service = tokio::spawn(hub.clone().serve(endpoint.clone()));

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let Some(line) = lines.next_line().await? else {
            // Sin consola (como servicio) se sigue atendiendo hasta Ctrl+C.
            tokio::signal::ctrl_c().await?;
            break;
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            [] => {}
            ["salir"] => break,
            _ => match run(&hub, &words).await {
                Ok(text) => println!("{text}"),
                Err(e) => println!("error: {e}"),
            },
        }
    }
    // Las sesiones quedan guardadas: al volver a arrancar se retoman.
    endpoint.close(0u32.into(), b"servidor detenido");
    service.await?;
    endpoint.wait_idle().await;
    Ok(())
}
