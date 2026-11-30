use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Tool {
    pub name: String,
    pub brief: String,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
    pub created_at: Option<String>,
    pub tools: Vec<Tool>,
    pub thinking: Option<String>,
}

impl Message {
    pub fn new(role: &'static str, content: &str, timestamp: Option<&str>) -> Self {
        Self {
            role,
            content: content.to_owned(),
            created_at: timestamp.map(String::from),
            tools: vec![],
            thinking: None,
        }
    }
}

pub struct Session {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub started: Option<String>,
    pub ended: Option<String>,
    pub messages: Vec<Message>,
}

pub fn truncate(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.encode_utf16().count() <= max {
        return text;
    }
    let mut size = 0;
    let mut truncated: String = text
        .chars()
        .take_while(|c| {
            size += c.len_utf16();
            size < max
        })
        .collect();
    truncated.push('…');
    truncated
}
