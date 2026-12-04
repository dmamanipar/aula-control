//! Motor de sesiones. El servidor es la única autoridad del tiempo (ADR-0002).
//!
//! Todas las operaciones reciben `now` (milisegundos del reloj del servidor), lo que
//! permite probarlas sin esperar. En producción lo alimenta [`Server::run_clock`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use ed25519_dalek::SigningKey;
use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::Mutex;

use crate::evidence::{self, Content, NewEntry};
use crate::registration::{self, Participant, RegistrationError};

/// Duración y ampliación máximas: protege contra errores de tecleo.
const MAX_SESSION_MS: i64 = 24 * 60 * 60 * 1000;
/// Tiempo, desde que se registra el cierre, en el que aún se admiten capturas tomadas
/// dentro de la sesión. También cuenta tras un reinicio del servidor.
const SEAL_GRACE_MS: i64 = 5_000;
/// Margen para la latencia de red de la última captura.
const END_TOLERANCE_MS: i64 = 1_000;
const MAX_CAPTURE_BYTES: usize = 7 * 1024 * 1024;
/// Capturas admitidas por encima del ritmo de la sesión (reinicios del agente, desfases).
const SPARE_CAPTURES: i64 = 20;
/// Huecos que admite una sesión de cada origen: el equipo y el propio servidor.
const MAX_GAPS: u32 = 500;

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("el equipo envía más capturas de las que admite la sesión")]
    TooManyCaptures,
    #[error("la sesión ya tiene demasiados huecos anotados")]
    TooManyGaps,
    #[error(transparent)]
    Registration(#[from] RegistrationError),
    #[error("el equipo {0} aún no ha registrado código y nombre")]
    NotRegistered(String),
    #[error("el equipo {0} ya tiene una sesión en curso")]
    SessionInProgress(String),
    #[error("no hay una sesión en curso con ese identificador")]
    NoLiveSession,
    #[error("duración, intervalo o calidad fuera de rango")]
    OutOfRange,
    #[error("la captura no pertenece al tiempo de la sesión")]
    OutsideSession,
    #[error("la captura no es un JPEG o es demasiado grande")]
    BadImage,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

type Result<T> = std::result::Result<T, ServerError>;

#[derive(Debug, Clone, FromRow)]
pub struct Session {
    pub id: String,
    pub host: String,
    pub code: String,
    pub full_name: String,
    pub folder: String,
    pub started_at: i64,
    pub initial_ms: i64,
    pub ends_at: i64,
    pub capture_interval_ms: i64,
    pub jpeg_quality: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub closed_at: Option<i64>,
    pub sealed_at: Option<i64>,
}

impl Session {
    pub fn remaining_ms(&self, now: i64) -> i64 {
        if self.ended_at.is_some() {
            0
        } else {
            (self.ends_at - now).max(0)
        }
    }
}

/// Lo que fija el docente al iniciar.
#[derive(Debug, Clone, Copy)]
pub struct SessionParams {
    pub duration_ms: i64,
    pub capture_interval_ms: i64,
    pub jpeg_quality: i64,
}

/// Captura recibida de un agente.
#[derive(Debug)]
pub struct CaptureInput<'a> {
    pub session_id: &'a str,
    pub seq: i64,
    pub jpeg: &'a [u8],
    /// Hora del equipo al capturar y al enviar. Para decidir si la captura cae
    /// dentro de la sesión solo se usa su diferencia: un reloj desfasado no afecta.
    pub client_captured_ms: i64,
    pub client_sent_ms: i64,
    pub deferred: bool,
}

#[derive(Debug, Clone, FromRow, PartialEq, Eq, Serialize)]
pub struct AuditEntry {
    #[serde(rename = "quien")]
    pub actor: String,
    #[serde(rename = "accion")]
    pub action: String,
    #[serde(rename = "cantidad_ms")]
    pub amount_ms: i64,
    #[serde(rename = "cuando_ms")]
    pub at: i64,
}

/// Lo que ocurrió en una vuelta del reloj.
#[derive(Debug, Default)]
pub struct Tick {
    /// Sesiones cerradas por tiempo cumplido: hay que avisar a sus agentes.
    pub expired: Vec<Session>,
    pub sealed: Vec<String>,
    /// Fallos al sellar (sesión, motivo); se reintentan en la vuelta siguiente.
    pub errors: Vec<(String, String)>,
}

/// Contenido de `sesion.json`.
#[derive(Serialize)]
struct SessionRecord<'a> {
    #[serde(rename = "sesion")]
    id: &'a str,
    #[serde(rename = "equipo")]
    host: &'a str,
    #[serde(rename = "codigo")]
    code: &'a str,
    #[serde(rename = "nombre_completo")]
    full_name: &'a str,
    #[serde(rename = "inicio_ms")]
    started_at: i64,
    #[serde(rename = "duracion_inicial_ms")]
    initial_ms: i64,
    #[serde(rename = "fin_programado_ms")]
    ends_at: i64,
    #[serde(rename = "fin_real_ms")]
    ended_at: Option<i64>,
    #[serde(rename = "motivo_fin")]
    end_reason: Option<&'a str>,
    #[serde(rename = "intervalo_captura_ms")]
    capture_interval_ms: i64,
    #[serde(rename = "calidad_jpeg")]
    jpeg_quality: i64,
    #[serde(rename = "auditoria")]
    audit: Vec<AuditEntry>,
}

/// Convierte un texto del alumno en un fragmento de ruta seguro.
pub(crate) fn safe_name(text: &str, max: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(max)
        .collect();
    if cleaned.is_empty() {
        "sin_dato".to_owned()
    } else {
        cleaned
    }
}

fn local_time(ms: i64) -> DateTime<Local> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&Local)
}

#[derive(Debug)]
pub struct Server {
    db: SqlitePool,
    data: PathBuf,
    recordings: PathBuf,
    key: SigningKey,
    /// Serializa los cambios de estado y la escritura de manifiestos.
    write: Mutex<()>,
    /// Huecos anotados por sesión; `true` los del servidor. Vuelve a cero al reiniciar.
    gaps: std::sync::Mutex<HashMap<(String, bool), u32>>,
}

impl Server {
    /// Abre (o crea) la carpeta de datos. Las sesiones vivas se retoman solas (C9).
    pub async fn open(data_dir: &Path) -> Result<Self> {
        let recordings = data_dir.join("grabaciones");
        std::fs::create_dir_all(&recordings)?;
        let key = crate::keys::load_or_create(data_dir)?;
        let options = SqliteConnectOptions::new()
            .filename(data_dir.join("aula.db"))
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full);
        let db = SqlitePoolOptions::new().connect_with(options).await?;
        sqlx::migrate!().run(&db).await?;
        Ok(Self {
            db,
            data: data_dir.to_owned(),
            recordings,
            key,
            write: Mutex::new(()),
            gaps: std::sync::Mutex::default(),
        })
    }

    pub async fn close(self) {
        self.db.close().await;
    }

    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    pub fn folder_of(&self, session: &Session) -> PathBuf {
        self.recordings.join(&session.folder)
    }

    pub fn public_key(&self) -> ed25519_dalek::VerifyingKey {
        self.key.verifying_key()
    }

    /// Guarda los datos del formulario. Solo debe llamarse si el servidor lo pidió.
    pub async fn register(
        &self,
        host: &str,
        code: &str,
        full_name: &str,
        now: i64,
    ) -> Result<Participant> {
        let participant = registration::validate(code, full_name)?;
        let _guard = self.write.lock().await;
        // La identidad no cambia a mitad de una sesión grabada.
        if self.live_session(host).await?.is_some() {
            return Err(ServerError::SessionInProgress(host.to_owned()));
        }
        sqlx::query(
            "INSERT INTO participants (host, code, full_name, registered_at) VALUES (?, ?, ?, ?)
             ON CONFLICT(host) DO UPDATE SET code = excluded.code,
                 full_name = excluded.full_name, registered_at = excluded.registered_at",
        )
        .bind(host)
        .bind(&participant.code)
        .bind(&participant.full_name)
        .bind(now)
        .execute(&self.db)
        .await?;
        Ok(participant)
    }

    pub async fn session(&self, id: &str) -> Result<Option<Session>> {
        Ok(sqlx::query_as("SELECT * FROM sessions WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db)
            .await?)
    }

    /// La sesión viva de un equipo; sirve para reanudar al agente que reconecta (C8).
    pub async fn live_session(&self, host: &str) -> Result<Option<Session>> {
        Ok(
            sqlx::query_as("SELECT * FROM sessions WHERE host = ? AND ended_at IS NULL")
                .bind(host)
                .fetch_optional(&self.db)
                .await?,
        )
    }

    pub async fn participant(&self, host: &str) -> Result<Option<Participant>> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT code, full_name FROM participants WHERE host = ?")
                .bind(host)
                .fetch_optional(&self.db)
                .await?;
        Ok(row.map(|(code, full_name)| Participant { code, full_name }))
    }

    /// Capturas guardadas de una sesión.
    pub async fn capture_count(&self, session_id: &str) -> Result<i64> {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM captures WHERE session_id = ?")
            .bind(session_id)
            .fetch_one(&self.db)
            .await?;
        Ok(count)
    }

    pub async fn live_sessions(&self) -> Result<Vec<Session>> {
        Ok(
            sqlx::query_as("SELECT * FROM sessions WHERE ended_at IS NULL")
                .fetch_all(&self.db)
                .await?,
        )
    }

    pub async fn audit(&self, session_id: &str) -> Result<Vec<AuditEntry>> {
        Ok(sqlx::query_as(
            "SELECT actor, action, amount_ms, at FROM audit WHERE session_id = ? ORDER BY id",
        )
        .bind(session_id)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn start_session(
        &self,
        host: &str,
        params: SessionParams,
        actor: &str,
        now: i64,
    ) -> Result<Session> {
        if !(1..=MAX_SESSION_MS).contains(&params.duration_ms)
            || !(1_000..=3_600_000).contains(&params.capture_interval_ms)
            || !(1..=100).contains(&params.jpeg_quality)
        {
            return Err(ServerError::OutOfRange);
        }
        let _guard = self.write.lock().await;
        let participant: Option<(String, String)> =
            sqlx::query_as("SELECT code, full_name FROM participants WHERE host = ?")
                .bind(host)
                .fetch_optional(&self.db)
                .await?;
        let (code, full_name) =
            participant.ok_or_else(|| ServerError::NotRegistered(host.to_owned()))?;
        if self.live_session(host).await?.is_some() {
            return Err(ServerError::SessionInProgress(host.to_owned()));
        }

        let id = uuid::Uuid::new_v4().to_string();
        let started = local_time(now);
        let day = started.format("%Y-%m-%d").to_string();
        let mut leaf = format!(
            "{}_{}_{}",
            started.format("%H%M%S"),
            safe_name(&code, 30),
            safe_name(&full_name, 50)
        );
        std::fs::create_dir_all(self.recordings.join(&day))?;
        // Dos equipos pueden registrar los mismos datos en el mismo segundo.
        if self.recordings.join(&day).join(&leaf).exists() {
            leaf = format!("{leaf}_{id}");
        }
        let folder = format!("{day}/{leaf}");
        std::fs::create_dir(self.recordings.join(&folder))?;

        let mut tx = self.db.begin().await?;
        sqlx::query(
            "INSERT INTO sessions (id, host, code, full_name, folder, started_at, initial_ms,
                 ends_at, capture_interval_ms, jpeg_quality)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(host)
        .bind(&code)
        .bind(&full_name)
        .bind(&folder)
        .bind(now)
        .bind(params.duration_ms)
        .bind(now + params.duration_ms)
        .bind(params.capture_interval_ms)
        .bind(params.jpeg_quality)
        .execute(&mut *tx)
        .await?;
        insert_audit(&mut tx, &id, actor, "start", params.duration_ms, now).await?;
        tx.commit().await?;
        self.session(&id).await?.ok_or(ServerError::NoLiveSession)
    }

    /// Mueve la hora de fin exactamente `extra_ms` (C5). Gana si llega antes del cierre.
    pub async fn extend(&self, id: &str, extra_ms: i64, actor: &str, now: i64) -> Result<Session> {
        if !(1..=MAX_SESSION_MS).contains(&extra_ms) {
            return Err(ServerError::OutOfRange);
        }
        let _guard = self.write.lock().await;
        let mut tx = self.db.begin().await?;
        let updated = sqlx::query(
            "UPDATE sessions SET ends_at = ends_at + ? WHERE id = ? AND ended_at IS NULL",
        )
        .bind(extra_ms)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(ServerError::NoLiveSession);
        }
        insert_audit(&mut tx, id, actor, "extend", extra_ms, now).await?;
        tx.commit().await?;
        self.session(id).await?.ok_or(ServerError::NoLiveSession)
    }

    /// Anota en la auditoría de una sesión algo que hizo el docente con ese equipo.
    /// Entra en `sesion.json`, que se firma; una sesión ya sellada no cambia.
    pub async fn note(&self, id: &str, actor: &str, action: &str, now: i64) -> Result<()> {
        let _guard = self.write.lock().await;
        if self
            .session(id)
            .await?
            .is_none_or(|s| s.sealed_at.is_some())
        {
            return Ok(());
        }
        let mut tx = self.db.begin().await?;
        insert_audit(&mut tx, id, actor, action, 0, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Cierre anticipado por el docente.
    pub async fn stop(&self, id: &str, actor: &str, now: i64) -> Result<Session> {
        let _guard = self.write.lock().await;
        self.end(id, actor, "stop", "stopped_by_teacher", now, now)
            .await?;
        self.session(id).await?.ok_or(ServerError::NoLiveSession)
    }

    async fn end(
        &self,
        id: &str,
        actor: &str,
        action: &str,
        reason: &str,
        ended_at: i64,
        now: i64,
    ) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let updated = sqlx::query(
            "UPDATE sessions SET ended_at = ?, end_reason = ?, closed_at = ?
             WHERE id = ? AND ended_at IS NULL",
        )
        .bind(ended_at)
        .bind(reason)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(ServerError::NoLiveSession);
        }
        insert_audit(&mut tx, id, actor, action, 0, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Una vuelta del reloj: cierra las sesiones vencidas y sella las ya cerradas.
    pub async fn tick(&self, now: i64) -> Result<Tick> {
        let _guard = self.write.lock().await;
        let mut report = Tick::default();
        let due: Vec<Session> =
            sqlx::query_as("SELECT * FROM sessions WHERE ended_at IS NULL AND ends_at <= ?")
                .bind(now)
                .fetch_all(&self.db)
                .await?;
        for session in due {
            // Si el servidor estaba parado, la sesión terminó a su hora, no ahora.
            self.end(
                &session.id,
                "servidor",
                "time_up",
                "time_up",
                session.ends_at,
                now,
            )
            .await?;
            if let Some(closed) = self.session(&session.id).await? {
                report.expired.push(closed);
            }
        }

        let to_seal: Vec<Session> =
            sqlx::query_as("SELECT * FROM sessions WHERE sealed_at IS NULL AND closed_at <= ?")
                .bind(now - SEAL_GRACE_MS)
                .fetch_all(&self.db)
                .await?;
        for session in to_seal {
            match self.seal(&session, now).await {
                Ok(()) => report.sealed.push(session.id),
                Err(e) => report.errors.push((session.id, e.to_string())),
            }
        }
        Ok(report)
    }

    async fn seal(&self, s: &Session, now: i64) -> Result<()> {
        let record = SessionRecord {
            id: &s.id,
            host: &s.host,
            code: &s.code,
            full_name: &s.full_name,
            started_at: s.started_at,
            initial_ms: s.initial_ms,
            ends_at: s.ends_at,
            ended_at: s.ended_at,
            end_reason: s.end_reason.as_deref(),
            capture_interval_ms: s.capture_interval_ms,
            jpeg_quality: s.jpeg_quality,
            audit: self.audit(&s.id).await?,
        };
        let json = serde_json::to_vec_pretty(&record).map_err(std::io::Error::from)?;
        evidence::seal(&self.folder_of(s), &json, &self.key)?;
        sqlx::query("UPDATE sessions SET sealed_at = ? WHERE id = ?")
            .bind(now)
            .bind(&s.id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// La sesión de `host` que todavía admite evidencias (viva o sin sellar).
    async fn open_session(&self, host: &str, id: &str) -> Result<Session> {
        self.session(id)
            .await?
            .filter(|s| s.host == host && s.sealed_at.is_none())
            .ok_or(ServerError::NoLiveSession)
    }

    /// Guarda una captura y devuelve el SHA-256 para el acuse. Un reenvío no se duplica.
    pub async fn add_capture(
        &self,
        host: &str,
        capture: CaptureInput<'_>,
        now: i64,
    ) -> Result<String> {
        if capture.jpeg.len() > MAX_CAPTURE_BYTES || !capture.jpeg.starts_with(&[0xFF, 0xD8, 0xFF])
        {
            return Err(ServerError::BadImage);
        }
        let _guard = self.write.lock().await;
        let session = self.open_session(host, capture.session_id).await?;
        let digest = evidence::sha256_hex(capture.jpeg);
        let known: Option<(i64,)> = sqlx::query_as(
            "SELECT seq FROM captures WHERE session_id = ? AND seq = ? AND sha256 = ?",
        )
        .bind(&session.id)
        .bind(capture.seq)
        .bind(&digest)
        .fetch_optional(&self.db)
        .await?;
        if known.is_some() {
            return Ok(digest);
        }

        let age = capture
            .client_sent_ms
            .saturating_sub(capture.client_captured_ms)
            .max(0);
        let taken_at = now.saturating_sub(age);
        let limit = session.ended_at.unwrap_or(session.ends_at) + END_TOLERANCE_MS;
        if taken_at < session.started_at || taken_at > limit {
            return Err(ServerError::OutsideSession);
        }

        self.check_rate(&session, now).await?;

        let clock = local_time(taken_at).format("%H%M%S").to_string();
        let entry = evidence::append(
            &self.folder_of(&session),
            NewEntry {
                server_ms: now,
                client_ms: capture.client_captured_ms,
                deferred: capture.deferred,
                content: Content::Jpeg {
                    data: capture.jpeg,
                    clock: &clock,
                },
            },
        )?;
        let sha256 = entry.sha256.unwrap_or_default();
        sqlx::query("INSERT INTO captures (session_id, seq, sha256) VALUES (?, ?, ?)")
            .bind(&session.id)
            .bind(capture.seq)
            .bind(&sha256)
            .execute(&self.db)
            .await?;
        Ok(sha256)
    }

    /// Un tramo sin capturas se anota; no se oculta.
    pub async fn add_gap(
        &self,
        host: &str,
        session_id: &str,
        from_client_ms: i64,
        to_client_ms: i64,
        cause: &str,
        now: i64,
    ) -> Result<()> {
        self.gap(
            host,
            session_id,
            from_client_ms,
            to_client_ms,
            cause,
            now,
            false,
        )
        .await
    }

    /// Anota un corte de la conexión observado por el propio servidor. Las horas son
    /// las del servidor.
    pub async fn add_link_gap(
        &self,
        host: &str,
        session_id: &str,
        from_ms: i64,
        detail: &str,
        now: i64,
    ) -> Result<()> {
        self.gap(host, session_id, from_ms, now, detail, now, true)
            .await
    }

    /// Un equipo no puede guardar más capturas que las que caben en el tiempo
    /// transcurrido: así no llena el disco. El primer exceso queda en la auditoría.
    async fn check_rate(&self, session: &Session, now: i64) -> Result<()> {
        let end = session.ended_at.unwrap_or(session.ends_at);
        let elapsed = (now.min(end) - session.started_at).max(0);
        let due = elapsed / session.capture_interval_ms.max(1_000);
        let allowed = due + due / 10 + SPARE_CAPTURES;
        if self.capture_count(&session.id).await? < allowed {
            return Ok(());
        }
        let (noted,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM audit WHERE session_id = ? AND action = 'capture_limit'",
        )
        .bind(&session.id)
        .fetch_one(&self.db)
        .await?;
        if noted == 0 {
            let mut tx = self.db.begin().await?;
            insert_audit(&mut tx, &session.id, "servidor", "capture_limit", 0, now).await?;
            tx.commit().await?;
        }
        Err(ServerError::TooManyCaptures)
    }

    #[allow(clippy::too_many_arguments)]
    async fn gap(
        &self,
        host: &str,
        session_id: &str,
        from_ms: i64,
        to_ms: i64,
        cause: &str,
        now: i64,
        by_server: bool,
    ) -> Result<()> {
        let _guard = self.write.lock().await;
        let session = self.open_session(host, session_id).await?;
        {
            let mut gaps = self.gaps.lock().unwrap_or_else(|e| e.into_inner());
            let count = gaps.entry((session.id.clone(), by_server)).or_default();
            if *count >= MAX_GAPS {
                return Err(ServerError::TooManyGaps);
            }
            *count += 1;
        }
        let cause: String = cause.chars().take(200).collect();
        let duration = to_ms.saturating_sub(from_ms).max(0);
        evidence::append(
            &self.folder_of(&session),
            NewEntry {
                server_ms: now,
                client_ms: from_ms,
                deferred: false,
                content: Content::Gap {
                    detail: format!("{cause}; duración {duration} ms"),
                },
            },
        )?;
        Ok(())
    }

    /// Reloj del servidor: revisa cada 200 ms (C4 exige ±1 s).
    pub async fn run_clock(&self, mut on_tick: impl FnMut(Result<Tick>)) {
        let mut interval = tokio::time::interval(Duration::from_millis(200));
        loop {
            interval.tick().await;
            on_tick(self.tick(crate::now_ms()).await);
        }
    }
}

async fn insert_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    actor: &str,
    action: &str,
    amount_ms: i64,
    at: i64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO audit (session_id, actor, action, amount_ms, at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(session_id)
    .bind(actor)
    .bind(action)
    .bind(amount_ms)
    .bind(at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn folder_names_cannot_escape() {
        assert_eq!(safe_name("../..\\x", 30), "______x");
        assert_eq!(safe_name("", 30), "sin_dato");
        assert_eq!(safe_name("Pérez Ñ", 30), "Pérez_Ñ");
    }
}
