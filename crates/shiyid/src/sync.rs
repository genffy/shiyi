use crate::activity::{Event, Report};
use crate::{
    codex, gemini,
    store::{self, Origin},
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, Metadata},
    os::unix::fs::MetadataExt,
    path::Path,
    time::UNIX_EPOCH,
};

#[derive(Default, Serialize)]
pub struct SourceStats {
    pub duration_ms: u128,
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
    pub detected: bool,
    pub paused: bool,
}
#[derive(Default, Serialize)]
pub struct Stats {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inbox_errors: Vec<String>,
    pub sources: BTreeMap<String, SourceStats>,
    pub finished_at: Option<String>,
    pub backed_up: usize,
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Log the failure category without embedding agent-controlled text or a local path.
pub fn failure_kind(error: &anyhow::Error) -> &'static str {
    if error.is::<std::io::Error>() || error.is::<walkdir::Error>() {
        "filesystem"
    } else if error.is::<serde_json::Error>() {
        "invalid JSON"
    } else if error.is::<rusqlite::Error>() {
        "database"
    } else {
        "source data"
    }
}

fn fingerprint(m: &Metadata) -> Result<(u64, u64, u64, u128)> {
    Ok((
        m.dev(),
        m.ino(),
        m.len(),
        m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos(),
    ))
}

fn import(
    conn: &mut Connection,
    root: &Path,
    file: &Path,
    source: &str,
    archived: bool,
    full: bool,
    report: &Report,
) -> Result<bool> {
    let before = fingerprint(&fs::metadata(file)?)?;
    let o = Origin {
        path: file.to_str().context("non-UTF8 session path")?,
        scope: root.to_str().context("non-UTF8 scope")?,
        archived,
        size: before.2,
        nanos: before.3,
    };
    if store::observe(conn, &o, full)? {
        return Ok(false);
    }
    let id = match source {
        "codex" => Some(codex::native_id(file)),
        "claude-code" => file.file_stem().and_then(|s| s.to_str()).map(String::from),
        "antigravity" => file
            .ancestors()
            .nth(3)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .map(String::from),
        _ => None,
    };
    report(Event::new(source, "reading", id.as_deref()));
    let input = File::open(file)?;
    ensure!(
        fingerprint(&input.metadata()?)? == before,
        "source replaced before parse"
    );
    let parsed = match source {
        "codex" => codex::parse(file, input)?,
        "gemini-cli" => gemini::parse(file, input)?,
        "claude-code" => crate::transcripts::claude(file, input)?,
        "antigravity" => crate::transcripts::antigravity(file, input)?,
        _ => anyhow::bail!("unknown source"),
    };
    ensure!(
        fingerprint(&fs::metadata(file)?)? == before,
        "source changed during parse"
    );
    if let Some(s) = parsed {
        report(Event::new(source, "writing", Some(&s.id)).titled(&s.title));
        store::save(conn, source, &s, &o)?;
        report(Event::new(source, "saved", Some(&s.id)).titled(&s.title));
        return Ok(true);
    }
    Ok(false)
}

pub fn disabled_sources(data_home: &Path) -> Result<HashSet<String>> {
    #[derive(Default, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        #[serde(default)]
        disabled_sources: HashSet<String>,
    }
    let config_file = data_home.join("sync.json");
    let config: Config = if config_file.try_exists()? {
        serde_json::from_reader(File::open(config_file)?)?
    } else {
        Config::default()
    };
    Ok(config.disabled_sources)
}

pub fn run(conn: &mut Connection, home: &Path, full: bool, report: &Report) -> Result<Stats> {
    let mut stats = Stats::default();
    let data_home = std::env::var_os("SHIYI_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".shiyi"));
    let disabled_sources = disabled_sources(&data_home)?;
    for name in ["codex", "claude-code", "gemini-cli", "antigravity", "zcode"] {
        stats.sources.insert(
            name.into(),
            SourceStats {
                paused: disabled_sources.contains(name),
                ..Default::default()
            },
        );
    }
    for &(source, relative, depth, archived) in crate::sources::TRANSCRIPTS {
        if disabled_sources.contains(source) {
            continue;
        }
        let started = std::time::Instant::now();
        let before = (stats.imported, stats.skipped, stats.failed);
        let root = home.join(relative);
        if !root.try_exists()? {
            continue;
        }
        report(Event::new(source, "scanning", None));
        let mut seen = HashSet::new();
        let failures_before = stats.failed;
        for entry in crate::sources::transcripts(&root, source, depth) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    stats.failed += 1;
                    let kind = e.io_error().map(std::io::Error::kind);
                    eprintln!("{source}: directory scan failed ({kind:?})");
                    continue;
                }
            };
            let path = entry.path();
            if source == "antigravity" {
                let full = entry.file_name() == "transcript_full.jsonl";
                let alternate = if full {
                    "transcript.jsonl"
                } else {
                    "transcript_full.jsonl"
                };
                let other = fs::metadata(path.with_file_name(alternate))
                    .ok()
                    .filter(|m| m.is_file() && m.len() > 0);
                let own = entry.metadata()?;
                if own.len() == 0
                    || other.is_some_and(|m| {
                        if full {
                            own.modified().ok() < m.modified().ok()
                        } else {
                            own.modified().ok() <= m.modified().ok()
                        }
                    })
                {
                    continue;
                }
            }
            seen.insert(path.to_path_buf());
            match import(conn, &root, path, source, archived, full, report) {
                Ok(true) => stats.imported += 1,
                Ok(false) => stats.skipped += 1,
                Err(e) => {
                    stats.failed += 1;
                    report(Event::new(source, "failed", None));
                    eprintln!("{source}: session import failed ({})", failure_kind(&e));
                }
            }
        }
        if failures_before == stats.failed && root.is_dir() {
            let tx = conn.transaction()?;
            let paths = tx
                .prepare("SELECT DISTINCT path FROM session_origins WHERE scope=? AND removed=0")?
                .query_map([root.to_str().context("non-UTF8 root")?], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for path in paths {
                if !seen.contains(Path::new(&path)) {
                    tx.execute("UPDATE session_origins SET removed=COALESCE(missing_since <= unixepoch()-60,0),missing_since=COALESCE(missing_since,unixepoch()) WHERE path=?",[path])?;
                }
            }
            tx.commit()?;
        }
        let summary = stats.sources.get_mut(source).expect("registered source");
        summary.duration_ms += started.elapsed().as_millis();
        summary.imported += stats.imported - before.0;
        summary.skipped += stats.skipped - before.1;
        summary.failed += stats.failed - before.2;
        summary.detected |= !seen.is_empty();
    }
    if !disabled_sources.contains("zcode") {
        report(Event::new("zcode", "scanning", None));
        let file = home.join(crate::sources::ZCODE_DIR).join("db.sqlite");
        let started = std::time::Instant::now();
        let before = (stats.imported, stats.skipped, stats.failed);
        if let Err(e) = crate::zcode::run(conn, &file, full, &mut stats, report) {
            stats.failed += 1;
            report(Event::new("zcode", "failed", None));
            eprintln!("zcode: sync failed ({})", failure_kind(&e));
        }
        let z = stats.sources.get_mut("zcode").expect("registered source");
        z.duration_ms = started.elapsed().as_millis();
        z.imported = stats.imported - before.0;
        z.skipped = stats.skipped - before.1;
        z.failed = stats.failed - before.2;
        z.detected = file.is_file();
    }
    if !disabled_sources.contains("antigravity") {
        report(Event::new("antigravity", "scanning", None));
        match crate::backup::legacy(home, &data_home.join("backups/antigravity"), report) {
            Ok(count) => stats.backed_up = count,
            Err(e) => {
                stats.failed += 1;
                stats
                    .sources
                    .get_mut("antigravity")
                    .expect("registered source")
                    .failed += 1;
                report(Event::new("antigravity", "failed", None));
                eprintln!("antigravity: archive backup failed ({})", failure_kind(&e));
            }
        }
    }
    crate::inbox::process(conn, &crate::inbox::directory(&data_home), &mut stats)?;
    stats.finished_at =
        Some(chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).to_rfc3339());
    Ok(stats)
}
