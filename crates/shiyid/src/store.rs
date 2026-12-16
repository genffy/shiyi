use crate::model::Session;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{path::Path, time::Duration};

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    conn.execute_batch(include_str!("../../../src/core/sql/schema.sql"))?;
    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='thinking')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        conn.execute_batch("ALTER TABLE messages ADD COLUMN thinking TEXT")?;
    }

    Ok(conn)
}

pub struct Origin<'a> {
    pub path: &'a str,
    pub scope: &'a str,
    pub archived: bool,
    pub size: u64,
    pub nanos: u128,
}

pub fn observe(conn: &Connection, o: &Origin<'_>, full: bool) -> Result<bool> {
    if full {
        return Ok(false);
    }
    let args = params![o.scope, o.path, o.size, o.nanos.to_string()];
    let missing:Option<bool>=conn.query_row("SELECT missing_since IS NOT NULL FROM session_origins WHERE scope=? AND path=? AND size=? AND mtime_ns=? LIMIT 1",args,|r|r.get(0)).optional()?;
    if missing == Some(true) {
        conn.execute("UPDATE session_origins SET missing_since=NULL,removed=0 WHERE scope=? AND path=? AND size=? AND mtime_ns=?",args)?;
    }
    Ok(missing.is_some())
}

pub fn save(conn: &mut Connection, source: &str, s: &Session, o: &Origin<'_>) -> Result<()> {
    save_session(conn, source, s, Some(o))
}

pub fn save_external(conn: &mut Connection, source: &str, session: &Session) -> Result<()> {
    save_session(conn, source, session, None)
}

fn save_session(
    conn: &mut Connection,
    source: &str,
    s: &Session,
    origin: Option<&Origin<'_>>,
) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let id = format!("{source}:{}", s.id);
    let mut old = tx.prepare("SELECT role,content,created_at,thinking,tool_calls_json FROM messages WHERE session_id=? ORDER BY seq")?;
    let previous = old.query_map([&id], |r| Ok(serde_json::json!({
        "role":r.get::<_,String>(0)?, "content":r.get::<_,String>(1)?, "created_at":r.get::<_,Option<String>>(2)?,
        "thinking":r.get::<_,Option<String>>(3)?, "tool_calls_json":r.get::<_,Option<String>>(4)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(old);
    let is_append = previous.len() <= s.messages.len()
        && previous.iter().zip(&s.messages).all(|(a, b)| {
            a["role"] == b.role
                && a["content"] == b.content
                && a["created_at"].as_str() == b.created_at.as_deref()
                && a["thinking"].as_str() == b.thinking.as_deref()
                && match a["tool_calls_json"].as_str() {
                    Some(json) => serde_json::from_str::<Vec<crate::model::Tool>>(json)
                        .is_ok_and(|tools| tools == b.tools),
                    None => b.tools.is_empty(),
                }
        });
    if !is_append {
        tx.execute("INSERT INTO session_revisions(session_id,title,messages) SELECT id,title,? FROM sessions WHERE id=?",params![serde_json::to_string(&previous)?,id])?;
    }
    tx.execute("INSERT INTO sessions(id,native_id,source,title,project,started_at,ended_at,message_count,raw_path,raw_size,raw_mtime)
       VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title=excluded.title,project=excluded.project,started_at=excluded.started_at,
       ended_at=excluded.ended_at,message_count=excluded.message_count,raw_path=excluded.raw_path,raw_size=excluded.raw_size,
       raw_mtime=excluded.raw_mtime,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",
       params![id,s.id,source,s.title,s.project,s.started,s.ended,s.messages.len(),origin.map(|o| o.path),origin.map(|o| o.size),origin.map(|o| o.nanos as f64 / 1_000_000.0)])?;
    let offset = if is_append {
        previous.len()
    } else {
        tx.execute("DELETE FROM messages WHERE session_id=?", [&id])?;
        0
    };
    {
        let mut insert = tx.prepare("INSERT INTO messages(session_id,seq,role,content,created_at,thinking,tool_calls_json) VALUES(?,?,?,?,?,?,?)")?;
        for (seq, m) in s.messages.iter().enumerate().skip(offset) {
            let tools = (!m.tools.is_empty())
                .then(|| serde_json::to_string(&m.tools))
                .transpose()?;
            insert.execute(params![
                id,
                seq,
                m.role,
                m.content,
                m.created_at,
                m.thinking,
                tools
            ])?;
        }
    }
    let body = s
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    tx.execute("DELETE FROM sessions_fts WHERE session_id=?", [&id])?;
    tx.execute(
        "INSERT INTO sessions_fts(session_id,title,body) VALUES(?,?,?)",
        params![id, s.title, body],
    )?;
    if let Some(o) = origin {
        tx.execute("INSERT INTO session_origins(session_id,path,scope,archived,size,mtime_ns) VALUES(?,?,?,?,?,?)
        ON CONFLICT(session_id,path) DO UPDATE SET scope=excluded.scope,archived=excluded.archived,size=excluded.size,mtime_ns=excluded.mtime_ns,missing_since=NULL,removed=0",
        params![id,o.path,o.scope,o.archived,o.size,o.nanos.to_string()])?;
    }
    tx.commit()?;
    Ok(())
}
