//! Session locations shared by discovery, the native watcher, and metadata polling.
use std::{fs, path::Path};
use walkdir::{DirEntry, WalkDir};

pub const TRANSCRIPTS: &[(&str, &str, usize, bool)] = &[
    ("codex", ".codex/sessions", 6, false),
    ("codex", ".codex/archived_sessions", 6, true),
    ("gemini-cli", ".gemini/tmp", 3, false),
    ("claude-code", ".claude/projects", 2, false),
    ("antigravity", ".gemini/antigravity/brain", 4, false),
    ("antigravity", ".gemini/antigravity-cli/brain", 4, false),
    ("antigravity", ".gemini/antigravity-ide/brain", 4, false),
];
pub const ANTIGRAVITY_INSTALLS: &[&str] = &["antigravity", "antigravity-cli", "antigravity-ide"];
pub const ZCODE_DIR: &str = ".zcode/cli/db";

pub fn transcripts<'a>(
    root: &Path,
    source: &'a str,
    depth: usize,
) -> impl Iterator<Item = walkdir::Result<DirEntry>> + 'a {
    WalkDir::new(root)
        .max_depth(depth)
        .into_iter()
        .filter_entry(move |e| {
            if e.depth() == 0 {
                return true;
            }
            match source {
                "codex" | "claude-code" => !e.file_name().to_string_lossy().starts_with('.'),
                "antigravity" => match e.depth() {
                    2 => e.file_name() == ".system_generated",
                    3 => e.file_name() == "logs",
                    _ => true,
                },
                _ => e.depth() != 2 || e.file_name() == "chats",
            }
        })
        .filter(move |entry| {
            let Ok(e) = entry else { return true };
            if !e.file_type().is_file() {
                return false;
            }
            let ext = e.path().extension().and_then(|s| s.to_str());
            match source {
                "codex" => ext == Some("jsonl"),
                "claude-code" => e.depth() == 2 && ext == Some("jsonl"),
                "antigravity" => {
                    e.depth() == 4
                        && matches!(
                            e.file_name().to_str(),
                            Some("transcript_full.jsonl" | "transcript.jsonl")
                        )
                }
                _ => e.depth() == 3 && ext == Some("json"),
            }
        })
}

pub fn legacy_archives(
    dir: &Path,
) -> std::io::Result<impl Iterator<Item = std::io::Result<fs::DirEntry>>> {
    Ok(fs::read_dir(dir)?.filter_map(|entry| {
        let e = match entry {
            Ok(e) => e,
            Err(err) => return Some(Err(err)),
        };
        if e.path().extension().is_none_or(|s| s != "pb") {
            return None;
        }
        match e.file_type() {
            Ok(t) if t.is_file() => Some(Ok(e)),
            Ok(_) => None,
            Err(err) => Some(Err(err)),
        }
    }))
}
