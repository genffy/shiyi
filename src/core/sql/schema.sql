CREATE TABLE IF NOT EXISTS sessions (
  id            TEXT PRIMARY KEY,   -- '<source>:<nativeId>'
  native_id     TEXT NOT NULL,
  source        TEXT NOT NULL,
  title         TEXT NOT NULL,
  project       TEXT,
  started_at    TEXT,
  ended_at      TEXT,
  message_count INTEGER NOT NULL DEFAULT 0,
  raw_path      TEXT,
  raw_size      INTEGER,
  raw_mtime     INTEGER,
  summary       TEXT,
  tags          TEXT,               -- JSON array, filled by LLM in phase 2
  created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS idx_sessions_source_time ON sessions(source, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_time ON sessions(started_at DESC);

CREATE TABLE IF NOT EXISTS messages (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id      TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  seq             INTEGER NOT NULL,
  role            TEXT NOT NULL,    -- user | assistant
  content         TEXT NOT NULL,
  thinking        TEXT,             -- model reasoning (collapsed in the UI)
  tool_calls_json TEXT,
  created_at      TEXT
);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, seq);

-- full-text index: one row per session, body joins all user/assistant text
CREATE VIRTUAL TABLE IF NOT EXISTS sessions_fts USING fts5(
  session_id UNINDEXED,
  title,
  body,
  tokenize = 'trigram'
);

CREATE TABLE IF NOT EXISTS session_origins (
  session_id    TEXT NOT NULL REFERENCES sessions(id),
  path          TEXT NOT NULL,
  scope         TEXT NOT NULL,
  archived      INTEGER NOT NULL,
  size          INTEGER NOT NULL,
  mtime_ns      TEXT NOT NULL,
  missing_since INTEGER,
  removed       INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (session_id, path)
);
CREATE INDEX IF NOT EXISTS origins_scope ON session_origins(scope, path);

CREATE TABLE IF NOT EXISTS session_revisions (
  id         INTEGER PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  saved_at   TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  title      TEXT NOT NULL,
  messages   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS revisions_session ON session_revisions(session_id);

CREATE VIEW IF NOT EXISTS session_source_status AS
SELECT session_id, CASE
  WHEN max(archived=1 AND missing_since IS NULL)=1 THEN 'archived'
  WHEN max(missing_since IS NULL)=1 THEN 'present'
  WHEN min(removed)=1 THEN CASE WHEN max(scope LIKE '%db.sqlite#%')=1 THEN 'deleted' ELSE 'removed' END
  ELSE 'pending'
END AS origin_status FROM session_origins GROUP BY session_id;
