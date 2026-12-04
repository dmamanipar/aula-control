-- Un agente reiniciado vuelve a numerar desde 1: un reenvío se reconoce por
-- número **y** contenido, para no descartar capturas nuevas.
CREATE TABLE captures_new (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    seq        INTEGER NOT NULL,
    sha256     TEXT NOT NULL,
    PRIMARY KEY (session_id, seq, sha256)
);
INSERT INTO captures_new SELECT session_id, seq, sha256 FROM captures;
DROP TABLE captures;
ALTER TABLE captures_new RENAME TO captures;
