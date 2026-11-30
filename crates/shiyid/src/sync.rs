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
use walkdir::WalkDir;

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
    pub sources: BTreeMap<String, SourceStats>,
    pub finished_at: Option<String>,
    pub backed_up: usize,
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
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
        store::save(conn, source, s, &o)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn run(conn: &mut Connection, home: &Path, full: bool) -> Result<Stats> {
    let mut stats = Stats::default();
    let data_home = std::env::var_os("SHIYI_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".shiyi"));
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
    for name in ["codex", "claude-code", "gemini-cli", "antigravity", "zcode"] {
        stats.sources.insert(
            name.into(),
            SourceStats {
                paused: config.disabled_sources.contains(name),
                ..Default::default()
            },
        );
    }
    for (source, relative, depth, archived) in [
        ("codex", ".codex/sessions", 6, false),
        ("codex", ".codex/archived_sessions", 6, true),
        ("gemini-cli", ".gemini/tmp", 3, false),
        ("claude-code", ".claude/projects", 2, false),
        ("antigravity", ".gemini/antigravity/brain", 4, false),
        ("antigravity", ".gemini/antigravity-cli/brain", 4, false),
        ("antigravity", ".gemini/antigravity-ide/brain", 4, false),
    ] {
        if config.disabled_sources.contains(source) {
            continue;
        }
        let started = std::time::Instant::now();
        let before = (stats.imported, stats.skipped, stats.failed);
        let root = home.join(relative);
        if !root.try_exists()? {
            continue;
        }
        let mut seen = HashSet::new();
        let failures_before = stats.failed;
        let entries = WalkDir::new(&root)
            .max_depth(depth)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                if source == "codex" {
                    return !e.file_name().to_string_lossy().starts_with('.');
                }
                match source {
                    "claude-code" => !e.file_name().to_string_lossy().starts_with('.'),
                    "antigravity" => match e.depth() {
                        2 => e.file_name() == ".system_generated",
                        3 => e.file_name() == "logs",
                        _ => true,
                    },
                    _ => e.depth() != 2 || e.file_name() == "chats",
                }
            });
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    stats.failed += 1;
                    eprintln!("{source}: {e}");
                    continue;
                }
            };
            let path = entry.path();
            let allowed = if source == "codex" {
                path.extension().is_some_and(|s| s == "jsonl")
            } else if source == "claude-code" {
                entry.depth() == 2 && path.extension().is_some_and(|s| s == "jsonl")
            } else if source == "antigravity" {
                entry.depth() == 4
                    && match entry.file_name().to_str() {
                        Some(name @ ("transcript_full.jsonl" | "transcript.jsonl")) => {
                            let other_name = if name == "transcript_full.jsonl" {
                                "transcript.jsonl"
                            } else {
                                "transcript_full.jsonl"
                            };
                            let other = fs::metadata(path.with_file_name(other_name))
                                .ok()
                                .filter(|m| m.is_file() && m.len() > 0);
                            let own = entry.metadata()?;
                            own.len() > 0
                                && other.is_none_or(|m| {
                                    if name == "transcript_full.jsonl" {
                                        own.modified().ok() >= m.modified().ok()
                                    } else {
                                        own.modified().ok() > m.modified().ok()
                                    }
                                })
                        }
                        _ => false,
                    }
            } else {
                entry.depth() == 3 && path.extension().is_some_and(|s| s == "json")
            };
            if !entry.file_type().is_file() || !allowed {
                continue;
            }
            seen.insert(path.to_path_buf());
            match import(conn, &root, path, source, archived, full) {
                Ok(true) => stats.imported += 1,
                Ok(false) => stats.skipped += 1,
                Err(e) => {
                    stats.failed += 1;
                    eprintln!("{source}: {}: {e:#}", path.display());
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
    if !config.disabled_sources.contains("zcode") {
        let file = home.join(".zcode/cli/db/db.sqlite");
        let started = std::time::Instant::now();
        let before = (stats.imported, stats.skipped, stats.failed);
        if let Err(e) = crate::zcode::run(conn, &file, full, &mut stats) {
            stats.failed += 1;
            eprintln!("zcode: {e:#}");
        }
        let z = stats.sources.get_mut("zcode").expect("registered source");
        z.duration_ms = started.elapsed().as_millis();
        z.imported = stats.imported - before.0;
        z.skipped = stats.skipped - before.1;
        z.failed = stats.failed - before.2;
        z.detected = file.is_file();
    }
    if !config.disabled_sources.contains("antigravity") {
        match crate::backup::legacy(home, &data_home.join("backups/antigravity")) {
            Ok(count) => stats.backed_up = count,
            Err(e) => {
                stats.failed += 1;
                stats
                    .sources
                    .get_mut("antigravity")
                    .expect("registered source")
                    .failed += 1;
                eprintln!("legacy archive: {e:#}");
            }
        }
    }
    stats.finished_at =
        Some(chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).to_rfc3339());
    Ok(stats)
}
