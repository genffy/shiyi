use crate::activity::{Event, Report};
use crate::{
    model::{Message, Session, Tool, truncate},
    store::{self, Origin},
    sync::Stats,
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use std::{collections::HashMap, fs, os::unix::fs::MetadataExt, path::Path};

fn json(value: String) -> Result<Value> {
    Ok(serde_json::from_str(&value)?)
}
fn iso(ms: i64) -> Option<String> {
    if ms > 0 {
        chrono::DateTime::from_timestamp_millis(ms)
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    } else {
        None
    }
}

fn parse(
    conn: &Connection,
    id: String,
    title: String,
    project: Option<String>,
    start: i64,
    end: i64,
) -> Result<Option<Session>> {
    let mut parts: HashMap<String, Vec<Value>> = HashMap::new();
    let mut stmt=conn.prepare("SELECT message_id,data FROM part WHERE session_id=? ORDER BY COALESCE(sequence,time_created),id")?;
    let rows = stmt.query_map([&id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, data) = row?;
        let p = json(data)?;
        if p["synthetic"] != true {
            parts.entry(id).or_default().push(p);
        }
    }
    let mut stmt=conn.prepare("SELECT id,data,time_created FROM message WHERE session_id=? ORDER BY COALESCE(sequence,time_created),id")?;
    let mut messages = Vec::<Message>::new();
    let mut pending_tools = Vec::new();
    let mut pending_thinking = Vec::new();
    let attach = |m: &mut Message, t: &mut Vec<Tool>, r: &mut Vec<String>| {
        t.append(&mut m.tools);
        m.tools = std::mem::take(t);
        if let Some(s) = m.thinking.take() {
            r.push(s);
        }
        if !r.is_empty() {
            m.thinking = Some(r.join("\n\n"));
            r.clear();
        }
    };
    let rows = stmt.query_map([&id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (mid, data, ms) = row?;
        let m = json(data)?;
        if m["synthetic"] == true || m["semantics"]["transcriptVisibility"] == "hidden" {
            continue;
        }
        let role = match m["role"].as_str() {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let mut texts = vec![];
        let mut thinking = vec![];
        let mut tools = vec![];
        for p in parts.remove(&mid).unwrap_or_default() {
            let text = p["text"].as_str().unwrap_or("").trim();
            match p["type"].as_str() {
                Some("text") if !text.is_empty() => texts.push(text.to_owned()),
                Some("file") => texts.push(
                    if p["mime"].as_str().is_some_and(|m| m.starts_with("image/")) {
                        "[图片]"
                    } else {
                        "[文件]"
                    }
                    .into(),
                ),
                Some("reasoning") if !text.is_empty() => thinking.push(text.to_owned()),
                Some("tool") => {
                    let input = &p["state"]["input"];
                    tools.push(Tool {
                        name: p["tool"].as_str().unwrap_or("tool").into(),
                        brief: truncate(
                            [
                                "command",
                                "cmd",
                                "file_path",
                                "path",
                                "pattern",
                                "query",
                                "url",
                            ]
                            .iter()
                            .find_map(|k| input[k].as_str())
                            .unwrap_or(""),
                            80,
                        ),
                    });
                }
                _ => {}
            }
        }
        if role == "user" {
            if let Some(prev) = messages.iter_mut().rev().find(|m| m.role == "assistant") {
                attach(prev, &mut pending_tools, &mut pending_thinking);
            }
        } else {
            pending_tools.extend(tools);
            pending_thinking.extend(thinking);
        }
        if !texts.is_empty() {
            let mut msg = Message::new(role, &texts.join("\n\n"), iso(ms).as_deref());
            if role == "assistant" {
                attach(&mut msg, &mut pending_tools, &mut pending_thinking);
            }
            messages.push(msg);
        }
    }
    if let Some(prev) = messages.iter_mut().rev().find(|m| m.role == "assistant") {
        attach(prev, &mut pending_tools, &mut pending_thinking);
    }
    if messages.is_empty() {
        return Ok(None);
    }
    let title = if title.trim().is_empty() {
        messages
            .iter()
            .find(|m| m.role == "user")
            .map(|m| truncate(&m.content, 60))
            .unwrap_or_else(|| "（无标题）".into())
    } else {
        title.trim().into()
    };
    Ok(Some(Session {
        id,
        title,
        project,
        started: iso(start),
        ended: iso(end),
        messages,
    }))
}

pub fn run(
    dest: &mut Connection,
    path: &Path,
    full: bool,
    stats: &mut Stats,
    report: &Report,
) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let meta = fs::metadata(path)?;
    let scope = format!("{}#{}:{}", path.display(), meta.dev(), meta.ino());
    let mut src = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let rows = src
        .prepare("SELECT id FROM session WHERE parent_id IS NULL")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Streaming clients can commit message parts before advancing session.time_updated.
    // Older databases only carry time_created on the child tables.
    let child_stamp = |table: &str| -> Result<String> {
        let updated: bool = src.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='time_updated')",
            [table],
            |r| r.get(0),
        )?;
        let time = if updated {
            "COALESCE(time_updated,time_created)"
        } else {
            "time_created"
        };
        Ok(format!(
            "SELECT count(*) AS n, COALESCE(max({time}),0) AS t FROM {table} WHERE session_id=?1"
        ))
    };
    let stamp_sql = format!(
        "SELECT m.n+p.n, max(m.t,p.t) FROM ({}) m CROSS JOIN ({}) p",
        child_stamp("message")?,
        child_stamp("part")?
    );
    for id in rows {
        let read = src.transaction()?;
        let mut row=read.prepare("SELECT title,directory,time_created,time_updated FROM session WHERE id=? AND parent_id IS NULL")?;
        let mut rows = row.query([&id])?;
        let Some(row) = rows.next()? else {
            continue;
        };
        let updated = row.get::<_, i64>(3)?;
        let (child_count, child_updated): (u64, i64) =
            read.query_row(&stamp_sql, [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let file = format!("{}#{}", path.display(), id);
        let o = Origin {
            scope: &scope,
            path: &file,
            archived: false,
            size: child_count,
            nanos: u128::try_from(updated.max(child_updated)).context("negative source time")?
                * 1_000_000,
        };
        if store::observe(dest, &o, full)? {
            stats.skipped += 1;
            continue;
        }
        report(Event::new("zcode", "reading", Some(&id)));
        if let Some(s) = parse(&read, id, row.get(0)?, row.get(1)?, row.get(2)?, updated)? {
            report(Event::new("zcode", "writing", Some(&s.id)).titled(&s.title));
            store::save(dest, "zcode", &s, &o)?;
            report(Event::new("zcode", "saved", Some(&s.id)).titled(&s.title));
            stats.imported += 1;
        } else {
            stats.skipped += 1;
        }
    }
    let mut stmt=dest.prepare("SELECT o.path,s.native_id FROM session_origins o JOIN sessions s ON s.id=o.session_id WHERE o.scope=? AND o.removed=0")?;
    let known = stmt
        .query_map([&scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (file, id) in known {
        if !src.query_row(
            "SELECT EXISTS(SELECT 1 FROM session WHERE id=?)",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            dest.execute("UPDATE session_origins SET removed=1,missing_since=unixepoch() WHERE scope=? AND path=?",params![scope,file])?;
        }
    }
    Ok(())
}
