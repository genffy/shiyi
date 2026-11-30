use crate::model::{Message, Session, Tool, truncate};
use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

pub fn timestamp(v: &Value) -> Option<String> {
    let t = if let Some(s) = v.as_str() {
        DateTime::parse_from_rfc3339(s).ok()?.to_utc()
    } else {
        let n = v.as_i64()?;
        DateTime::from_timestamp_millis(if n > 1_000_000_000_000 {
            n
        } else {
            n.checked_mul(1000)?
        })?
    };
    Some(t.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn session(
    id: String,
    project: Option<String>,
    title: Option<String>,
    messages: Vec<Message>,
) -> Option<Session> {
    if messages.is_empty() {
        return None;
    }
    let title = title
        .filter(|t| !t.is_empty())
        .or_else(|| {
            messages
                .iter()
                .find(|m| m.role == "user")
                .map(|m| truncate(&m.content, 60))
        })
        .unwrap_or_else(|| "（无标题）".into());
    Some(Session {
        id,
        title,
        project,
        started: messages.iter().find_map(|m| m.created_at.clone()),
        ended: messages.iter().rev().find_map(|m| m.created_at.clone()),
        messages,
    })
}

pub fn antigravity(path: &Path, file: File) -> Result<Option<Session>> {
    let mut steps = BTreeMap::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let s: Value = serde_json::from_str(&line)?;
        let Some(index) = s["step_index"].as_i64() else {
            continue;
        };
        steps.remove(&index);
        let raw = s["content"].as_str().unwrap_or("").trim();
        let mut msg = match s["type"].as_str() {
            Some("USER_INPUT") => {
                let text = raw
                    .split_once("<USER_REQUEST>")
                    .and_then(|(_, s)| s.split_once("</USER_REQUEST>"))
                    .map(|(s, _)| s)
                    .unwrap_or_else(|| raw.split("<ADDITIONAL_METADATA>").next().unwrap_or(""))
                    .trim();
                if text.is_empty() {
                    continue;
                }
                Message::new("user", text, None)
            }
            Some("PLANNER_RESPONSE") => {
                let mut m = Message::new("assistant", raw, None);
                m.thinking = s["thinking"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                for call in s["tool_calls"].as_array().into_iter().flatten() {
                    if let Some(name) = call["name"].as_str() {
                        let brief = [
                            "CommandLine",
                            "AbsolutePath",
                            "TargetFile",
                            "SearchDirectory",
                        ]
                        .iter()
                        .find_map(|k| call["args"][k].as_str())
                        .unwrap_or("");
                        m.tools.push(Tool {
                            name: name.into(),
                            brief: truncate(brief, 80),
                        });
                    }
                }
                if raw.is_empty() && m.tools.is_empty() && m.thinking.is_none() {
                    continue;
                }
                m
            }
            _ => continue,
        };
        msg.created_at = timestamp(&s["created_at"]);
        steps.insert(index, msg);
    }
    let id = path
        .ancestors()
        .nth(3)
        .and_then(Path::file_name)
        .context("missing Antigravity ID")?;
    Ok(session(
        id.to_string_lossy().into_owned(),
        None,
        None,
        steps.into_values().collect(),
    ))
}

pub fn claude(path: &Path, file: File) -> Result<Option<Session>> {
    let mut messages: Vec<Message> = Vec::new();
    let mut title = None;
    let mut project = None;
    let mut pending = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.len() > 5 * 1024 * 1024 || line.trim().is_empty() {
            continue;
        }
        let s: Value = serde_json::from_str(&line)?;
        if project.is_none() {
            project = s["cwd"].as_str().map(String::from);
        }
        if s["type"] == "ai-title" {
            title = s["aiTitle"].as_str().map(String::from);
            continue;
        }
        if s["isSidechain"] == true {
            continue;
        }
        let c = &s["message"]["content"];
        let text = c.as_str().map(String::from).unwrap_or_else(|| {
            c.as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let ts = s["timestamp"].as_str();
        if s["type"] == "user" {
            let kind = s["origin"]["kind"].as_str();
            if !(kind == Some("human") || kind.is_none() && c.is_string()) {
                continue;
            }
            let t = text.trim();
            if t.is_empty()
                || ["<command-name>", "<local-command", "Caveat:"]
                    .iter()
                    .any(|p| t.starts_with(p))
            {
                continue;
            }
            pending.clear();
            messages.push(Message::new("user", t, ts));
        } else if s["type"] == "assistant" {
            let mut tools = vec![];
            for b in c
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "tool_use")
            {
                let input = &b["input"];
                let brief = [
                    "file_path",
                    "path",
                    "command",
                    "pattern",
                    "url",
                    "query",
                    "description",
                    "skill",
                ]
                .iter()
                .find_map(|k| input[k].as_str().filter(|s| !s.is_empty()))
                .map(|s| s.lines().next().unwrap_or("").to_owned())
                .unwrap_or_else(|| {
                    if input.is_object() {
                        truncate(&input.to_string(), 60)
                    } else {
                        String::new()
                    }
                });
                tools.push(Tool {
                    name: b["name"].as_str().unwrap_or("").into(),
                    brief,
                });
            }
            if !text.is_empty() {
                pending.clear();
                let mut m = Message::new("assistant", &text, ts);
                m.tools = tools;
                messages.push(m);
            } else if let Some(last) = messages.last_mut().filter(|m| m.role == "assistant") {
                last.tools.extend(tools);
            } else {
                pending.extend(tools);
            }
        }
    }
    let fallback = path.parent().and_then(Path::file_name).map(|s| {
        format!(
            "/{}",
            s.to_string_lossy()
                .trim_start_matches('-')
                .replace('-', "/")
        )
    });
    Ok(session(
        path.file_stem()
            .context("missing Claude ID")?
            .to_string_lossy()
            .into_owned(),
        project.or(fallback),
        title,
        messages,
    ))
}
