use crate::model::truncate;
use serde::Serialize;
use std::{collections::VecDeque, time::SystemTime};

pub type Report<'a> = dyn Fn(Event<'_>) + 'a;

pub struct Event<'a> {
    source: &'a str,
    phase: &'static str,
    id: Option<&'a str>,
    title: Option<&'a str>,
}

impl<'a> Event<'a> {
    pub fn new(source: &'a str, phase: &'static str, id: Option<&'a str>) -> Self {
        Self {
            source,
            phase,
            id,
            title: None,
        }
    }
    pub fn titled(mut self, title: &'a str) -> Self {
        self.title = Some(title);
        self
    }
}

#[derive(Serialize, Clone)]
pub struct Entry {
    source: String,
    phase: &'static str,
    id: Option<String>,
    title: Option<String>,
    time: String,
}

#[derive(Default, Serialize)]
pub struct Activity {
    pub current: Option<Entry>,
    recent: VecDeque<Entry>,
}

impl Activity {
    pub fn record(&mut self, event: Event<'_>) {
        let entry = Entry {
            source: event.source.into(),
            phase: event.phase,
            id: event.id.map(str::to_owned).or_else(|| {
                if event.phase == "failed" {
                    self.current
                        .as_ref()
                        .filter(|e| e.source == event.source)
                        .and_then(|e| e.id.clone())
                } else {
                    None
                }
            }),
            title: event.title.map(|s| truncate(s, 80)),
            time: chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).to_rfc3339(),
        };
        if matches!(event.phase, "saved" | "failed" | "backed_up") {
            self.recent.push_front(entry);
            self.recent.truncate(20);
            self.current = None;
        } else {
            self.current = Some(entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_changes_keep_native_ids_and_survive_the_next_scan() {
        let mut activity = Activity::default();
        for n in 0..23 {
            let id = n.to_string();
            activity.record(Event::new("codex", "writing", Some(&id)).titled("hello"));
            activity.record(Event::new("codex", "saved", Some(&id)).titled("hello"));
        }
        activity.record(Event::new("zcode", "reading", Some("next")));
        assert_eq!(
            activity.current.as_ref().unwrap().id.as_deref(),
            Some("next")
        );
        assert_eq!(activity.recent.len(), 20);
        assert_eq!(activity.recent.front().unwrap().id.as_deref(), Some("22"));
        activity.record(Event::new("zcode", "failed", None));
        assert_eq!(activity.recent.front().unwrap().id.as_deref(), Some("next"));
    }
}
