use crate::{
    model::{Message, Session, truncate},
    store, sync,
};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

pub fn directory(data_home: &Path) -> PathBuf {
    std::env::var_os("SHIYI_INBOX")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_home.join("inbox"))
}

pub fn files(dir: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut files = BTreeSet::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('.') && name.ends_with(".shiyi.json") && entry.file_type()?.is_file() {
            files.insert(entry.path());
        }
    }
    Ok(files)
}

fn string<'a>(item: &'a Value, key: &str) -> Result<Option<&'a str>> {
    item.get(key)
        .map(|v| {
            v.as_str()
                .with_context(|| format!("{key}: expected string"))
        })
        .transpose()
}

fn time(item: &Value, key: &str) -> Result<Option<String>> {
    string(item, key)?
        .map(|s| {
            let date = DateTime::parse_from_rfc3339(s)
                .with_context(|| format!("{key}: expected ISO timestamp with timezone"))?;
            Ok(date
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true))
        })
        .transpose()
}

fn read(file: &Path) -> Result<(String, Session)> {
    let bytes = fs::read(file)?;
    let item: Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))?;
    let source = string(&item, "source")?
        .filter(|s| !s.trim().is_empty() && !s.contains(':'))
        .context("source: expected a nonempty name without colon")?;
    let id = string(&item, "id")?
        .filter(|s| !s.trim().is_empty())
        .context("id: expected nonempty string")?;
    let rows = item["messages"]
        .as_array()
        .filter(|v| !v.is_empty())
        .context("messages: expected nonempty array")?;
    let mut messages = Vec::with_capacity(rows.len());
    for (i, m) in rows.iter().enumerate() {
        let role = match m["role"].as_str() {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => bail!("messages[{i}].role: expected user or assistant"),
        };
        let content = m["content"]
            .as_str()
            .with_context(|| format!("messages[{i}].content: expected string"))?;
        let timestamp = time(m, "createdAt").with_context(|| format!("messages[{i}].createdAt"))?;
        messages.push(Message::new(role, content, timestamp.as_deref()));
    }
    let title = string(&item, "title")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            truncate(
                messages
                    .iter()
                    .map(|m| m.content.as_str())
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or("（无内容）"),
                60,
            )
        });
    Ok((
        source.to_owned(),
        Session {
            id: id.to_owned(),
            title,
            project: string(&item, "project")?.map(str::to_owned),
            started: time(&item, "startedAt")?.or_else(|| messages.first()?.created_at.clone()),
            ended: time(&item, "endedAt")?.or_else(|| messages.last()?.created_at.clone()),
            messages,
        },
    ))
}

fn deliver(
    conn: &mut Connection,
    dir: &Path,
    pending: &Path,
    name: &std::ffi::OsStr,
    stats: &mut sync::Stats,
) -> Result<()> {
    let ready = dir.join(name);
    let claim = pending.join(name);
    loop {
        if !claim.try_exists()? {
            if !ready.try_exists()? {
                return Ok(());
            }
            read(&ready)?;
            fs::rename(&ready, &claim)?;
        }
        let (source, session) = match read(&claim) {
            Ok(session) => session,
            Err(e) => {
                match fs::hard_link(&claim, &ready) {
                    Ok(()) => (),
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
                    Err(err) => return Err(err.into()),
                }
                fs::remove_file(&claim)?;
                return Err(e);
            }
        };
        store::save_external(conn, &source, &session)?;
        let archive = dir.join("imported");
        fs::create_dir_all(&archive)?;
        // tempfile chooses a unique archive name, also for repeated deliveries in the same second.
        let target = tempfile::Builder::new()
            .prefix("session-")
            .suffix(".shiyi.json")
            .tempfile_in(&archive)?;
        let (_, path) = target.keep()?;
        fs::rename(&claim, path)?;
        stats.imported += 1;
        stats.sources.entry(source).or_default().imported += 1;
    }
}

pub fn process(conn: &mut Connection, dir: &Path, stats: &mut sync::Stats) -> Result<()> {
    let pending = dir.join(".processing");
    if files(dir)?.is_empty() && files(&pending)?.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(&pending)?;
    let mut lock = Connection::open(pending.join("lock.sqlite"))?;
    lock.busy_timeout(Duration::from_secs(5))?;
    let tx = lock.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut names = BTreeSet::new();
    for file in files(&pending)?.into_iter().chain(files(dir)?) {
        names.insert(file.file_name().context("missing filename")?.to_owned());
    }
    for name in names {
        if let Err(error) = deliver(conn, dir, &pending, &name, stats) {
            let error = format!("{}: {error:#}", name.to_string_lossy());
            eprintln!("inbox: {error}");
            stats.failed += 1;
            stats.inbox_errors.push(error);
        }
    }
    tx.commit()?;
    Ok(())
}
