use crate::model::{Message, Session, truncate};
use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use std::{fs::File, io::BufReader, path::Path};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chat {
    session_id: Option<String>,
    start_time: Option<String>,
    last_updated: Option<String>,
    #[serde(default)]
    messages: Vec<Turn>,
}
#[derive(Deserialize)]
struct Turn {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    content: Value,
    timestamp: Option<String>,
}

pub fn parse(path: &Path, file: File) -> Result<Option<Session>> {
    let chat: Chat = serde_json::from_reader(BufReader::new(file))?;
    let messages: Vec<_> = chat
        .messages
        .into_iter()
        .filter_map(|turn| {
            let role = match turn.kind.as_deref()? {
                "user" => "user",
                "model" => "assistant",
                _ => return None,
            };
            let text = turn.content.as_str()?.trim();
            (!text.is_empty()).then(|| Message::new(role, text, turn.timestamp.as_deref()))
        })
        .collect();
    let Some(first) = messages.first() else {
        return Ok(None);
    };
    let title = messages
        .iter()
        .find(|m| m.role == "user")
        .map(|m| truncate(&m.content, 60))
        .unwrap_or_else(|| "（无标题）".into());
    Ok(Some(Session {
        id: chat.session_id.unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }),
        title,
        project: path
            .ancestors()
            .nth(2)
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned()),
        started: chat.start_time.or_else(|| first.created_at.clone()),
        ended: chat
            .last_updated
            .or_else(|| messages.last()?.created_at.clone()),
        messages,
    }))
}
