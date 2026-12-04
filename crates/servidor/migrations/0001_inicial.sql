-- Todos los instantes son milisegundos Unix según el reloj del SERVIDOR.

CREATE TABLE participants (
    host          TEXT PRIMARY KEY,
    code          TEXT NOT NULL,
    full_name     TEXT NOT NULL,
    registered_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    id                  TEXT PRIMARY KEY,
    host                TEXT NOT NULL,
    code                TEXT NOT NULL,
    full_name           TEXT NOT NULL,
    folder              TEXT NOT NULL,        -- relativa a la carpeta de grabaciones
    started_at          INTEGER NOT NULL,
    initial_ms          INTEGER NOT NULL,
    ends_at             INTEGER NOT NULL,
    capture_interval_ms INTEGER NOT NULL,
    jpeg_quality        INTEGER NOT NULL,
    ended_at            INTEGER,
    end_reason          TEXT,
    closed_at           INTEGER,              -- cuándo se registró el cierre
    sealed_at           INTEGER
);

-- Un equipo no puede tener dos sesiones vivas.
CREATE UNIQUE INDEX one_live_session_per_host ON sessions(host) WHERE ended_at IS NULL;

-- Permite reconocer reenvíos de una captura cuyo acuse se perdió.
CREATE TABLE captures (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    seq        INTEGER NOT NULL,
    sha256     TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
);

CREATE TABLE audit (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    actor      TEXT NOT NULL,
    action     TEXT NOT NULL,                 -- start | extend | stop | time_up
    amount_ms  INTEGER NOT NULL,
    at         INTEGER NOT NULL
);
