use crate::model::{Message, Session, Tool, truncate};
use anyhow::{Context, Result};
use regex::Regex;
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
    sync::LazyLock,
};

static FILENAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"rollout-\d{4}-\d{2}-\d{2}T[\d-]+-(.+)$").unwrap());
static MARKUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x{e200}[^\x{e201}]*\x{e201}|[\x{e200}-\x{e2ff}]").unwrap());
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(#\s*AGENTS\.md instructions|<permissions instructions>|(?i:<environment_context>)|<user_instructions>|<turn_context>|# Instructions for |<codex_internal_context|<ide_opened_file>|# Context from my IDE setup|<ide_selection>)").unwrap()
});

fn content(payload: &Value, kind: &str) -> String {
    payload["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == kind)
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool(payload: &Value, kind: &str) -> Tool {
    let args = payload["arguments"].as_str().unwrap_or("");
    let brief = match serde_json::from_str::<Value>(args) {
        Ok(v) => {
            let cmd = v.get("cmd").or_else(|| v.get("command"));
            if let Some(parts) = cmd.and_then(Value::as_array) {
                truncate(
                    &parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" "),
                    80,
                )
            } else {
                let target = cmd
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        ["file_path", "path", "pattern", "query", "url"]
                            .iter()
                            .find_map(|k| v[k].as_str().filter(|s| !s.is_empty()))
                    });
                truncate(target.unwrap_or(""), 80)
            }
        }
        Err(_) => truncate(args, 60),
    };
    Tool {
        name: payload["name"].as_str().unwrap_or(kind).to_owned(),
        brief,
    }
}

fn attach(messages: &mut [Message], pending: &mut Vec<Tool>) {
    if let Some(last) = messages.last_mut().filter(|m| m.role == "assistant") {
        last.tools.append(pending);
    }
}

pub fn parse(path: &Path, file: File) -> Result<Option<Session>> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut user_items = Vec::new();
    let mut pending = Vec::new();
    let mut project = None;
    const LIMIT: u64 = 2 * 1024 * 1024;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(LIMIT + 2)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.strip_suffix(b"\n").unwrap_or(&line).len() as u64 > LIMIT {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let row: Value = serde_json::from_slice(&line).context("invalid Codex JSONL record")?;
        let p = &row["payload"];
        let ts = row["timestamp"].as_str();
        match (row["type"].as_str(), p["type"].as_str(), p["role"].as_str()) {
            (Some("session_meta"), _, _) => {
                if project.is_none() {
                    project = p["cwd"].as_str().map(String::from);
                }
            }
            (Some("event_msg"), Some("user_message"), _) => {
                let text = MARKUP.replace_all(p["message"].as_str().unwrap_or(""), "");
                if !text.trim().is_empty() && !NOISE.is_match(text.trim()) {
                    events.push(Message::new("user", text.trim(), ts));
                }
            }
            (Some("response_item"), Some("message"), Some("user")) => {
                let text = content(p, "input_text");
                if !text.trim().is_empty() && !NOISE.is_match(text.trim()) {
                    user_items.push(Message::new("user", text.trim(), ts));
                }
            }
            (Some("response_item"), Some("message"), Some("assistant")) => {
                let raw = content(p, "output_text");
                let text = MARKUP.replace_all(&raw, "");
                if !text.trim().is_empty() {
                    attach(&mut messages, &mut pending);
                    messages.push(Message::new("assistant", text.trim(), ts));
                    attach(&mut messages, &mut pending);
                }
            }
            (
                Some("response_item"),
                Some(kind @ ("function_call" | "web_search_call" | "local_shell_call")),
                _,
            ) => pending.push(tool(p, kind)),
            _ => {}
        }
    }
    attach(&mut messages, &mut pending);
    messages.extend(if events.is_empty() {
        user_items
    } else {
        events
    });
    if messages.is_empty() {
        return Ok(None);
    }
    // Keep records without a timestamp in place; sort the dated runs stably.
    for run in messages.split_mut(|m| m.created_at.is_none()) {
        run.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    }
    let first_user = messages.iter().filter(|m| m.role == "user");
    let title = first_user
        .clone()
        .find(|m| !m.content.starts_with("<image"))
        .or_else(|| first_user.into_iter().next())
        .unwrap_or(&messages[0]);
    let id = native_id(path);
    Ok(Some(Session {
        id,
        title: truncate(&title.content, 60),
        project,
        started: messages[0].created_at.clone(),
        ended: messages.last().and_then(|m| m.created_at.clone()),
        messages,
    }))
}

pub fn native_id(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    FILENAME
        .captures(&stem)
        .and_then(|c| c.get(1))
        .map_or(stem.as_ref(), |m| m.as_str())
        .to_owned()
}
