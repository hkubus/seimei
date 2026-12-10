//! What the dispatcher must not lose to a compaction: the checklist its PreCompact hook hands the compactor, and the block seimei puts back on the first message after one (notes, open board items, running shikigami, the user's last words).
//! Compaction is lossy and the built-in re-attachment goes by recency, so the must-keep state comes back deterministically.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::events::Event;
use crate::util::{chars, local_time, now};

/// The compaction hook prints this; the harness appends it to the compactor's instructions.
const CHECKLIST: &str = include_str!("checklist.md");
const NOTES_MAX: usize = 8000;
const CHAT_LAST: usize = 10;
/// Recent chat messages together, chars (about 2k tokens).
const CHAT_MAX: usize = 8000;
const CHAT_ONE: usize = 1500;

/// The dispatcher's own settings: the deny rules, and a compaction hook that prints the checklist, which no shikigami and none of the user's sessions get.
pub fn settings(path: &Path, deny: &[String]) -> String {
    let _ = std::fs::write(path, CHECKLIST);
    crate::workers::harness::settings(deny, Some(path))
}

fn clip(text: &str, n: usize, more: &str) -> String {
    if text.chars().count() <= n { text.into() } else { format!("{}\n[... {more}]", chars(text, n).trim_end()) }
}

/// Recent chat-lane user and assistant messages, oldest first, within CHAT_MAX (the newest are kept).
fn chat_lines(events: &[Event]) -> Vec<String> {
    let mut superseded: HashSet<i64> = HashSet::new();
    let mut cmd_users: HashSet<i64> = HashSet::new();
    for e in events {
        if let Some(prev) = e["replaces"].as_i64() {
            superseded.insert(prev);
        }
        if e["type"] == "assistant"
            && e.get("command").is_some()
            && let Some(uid) = e["re"].as_i64()
        {
            cmd_users.insert(uid);
        }
    }
    let said: Vec<&Value> = events
        .iter()
        .map(|e| &**e)
        .filter(|e| {
            let kind = e["type"].as_str().unwrap_or("");
            if !matches!(kind, "user" | "assistant") {
                return false;
            }
            if e.get("lane").and_then(Value::as_str) == Some("t") {
                return false;
            }
            if e["text"].as_str().is_none_or(|t| t.trim().is_empty()) {
                return false;
            }
            let id = e["id"].as_i64().unwrap_or(0);
            if kind == "user" && cmd_users.contains(&id) {
                return false;
            }
            if kind == "assistant" && (e.get("command").is_some() || superseded.contains(&id)) {
                return false;
            }
            true
        })
        .collect();
    let (mut out, mut size) = (vec![], 0);
    for e in said.iter().rev().take(CHAT_LAST) {
        let t = e["t"].as_f64().unwrap_or_else(now);
        let role = if e["type"] == "user" { "user" } else { "assistant" };
        let text = clip(e["text"].as_str().unwrap_or("").trim(), CHAT_ONE, "cut here");
        let line = format!("[{}] {role}: {text}", local_time(t, "%a %H:%M"));
        if !out.is_empty() && size + line.chars().count() > CHAT_MAX {
            break;
        }
        size += line.chars().count();
        out.push(line);
    }
    out.reverse();
    out
}

/// The [seimei] After compaction: block. state: the open board items and the running shikigami.
/// recap: optional short summary written by the previous session right before rollover.
pub fn block(notes: &Path, events: &[Event], state: &str, recap: Option<&str>) -> String {
    let text = std::fs::read(notes).map(|b| String::from_utf8_lossy(&b).trim().to_string()).unwrap_or_default();
    let mut parts = vec![
        "[seimei] After compaction: what must survive it, put back by seimei (no need to re-read these now)."
            .to_string(),
    ];
    if let Some(summary) = recap.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("## Recap from previous session\n{summary}"));
    }
    let shown = if text.is_empty() {
        "(empty)".into()
    } else {
        clip(&text, NOTES_MAX, &format!("the rest is in {}", notes.display()))
    };
    parts.push(format!("## {}\n{shown}", notes.display()));
    if !state.is_empty() {
        parts.push(state.into());
    }
    let lines = chat_lines(events);
    if !lines.is_empty() {
        parts.push(format!("## Recent chat messages, oldest first\n{}", lines.join("\n\n")));
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    #[test]
    fn block_includes_recap_notes_state_and_last_ten_chat_messages() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "Keep port 8417 open.").unwrap();

        let mut evs = vec![];
        // 6 pairs = 12 chat messages; only the newest 10 should appear.
        for i in 1..=6 {
            evs.push(Arc::new(json!({"id": i * 10, "t": 1700000000.0 + i as f64, "type": "user", "text": format!("user msg {i}"), "lane": "c"})));
            evs.push(Arc::new(json!({"id": i * 10 + 1, "t": 1700000000.5 + i as f64, "type": "assistant", "text": format!("reply {i}"), "lane": "c"})));
        }
        // Trajectory assistant message and slash-command pair must be excluded.
        evs.push(Arc::new(
            json!({"id": 200, "t": 1700000100.0, "type": "assistant", "text": "internal trace", "lane": "t"}),
        ));
        evs.push(Arc::new(json!({"id": 201, "t": 1700000101.0, "type": "user", "text": "/new", "lane": "c"})));
        evs.push(Arc::new(json!({"id": 202, "t": 1700000101.5, "type": "assistant", "text": "Started a fresh session.", "lane": "c", "re": 201, "command": "new"})));
        // Interim reply superseded by final reply must be excluded.
        evs.push(Arc::new(
            json!({"id": 300, "t": 1700000200.0, "type": "assistant", "text": "interim check", "lane": "c"}),
        ));
        evs.push(Arc::new(json!({"id": 301, "t": 1700000201.0, "type": "assistant", "text": "final answer", "lane": "c", "replaces": 300})));

        let out = block(&notes, &evs, "## Open board items\n- #1 Ship rollover", Some("- Active: finishing rollover"));
        assert!(out.starts_with("[seimei] After compaction"));
        assert!(out.contains("## Recap from previous session\n- Active: finishing rollover"));
        assert!(out.contains("Keep port 8417 open."));
        assert!(out.contains("## Open board items\n- #1 Ship rollover"));
        assert!(out.contains("## Recent chat messages, oldest first"));
        assert!(!out.contains("user msg 1"), "oldest pair should be trimmed beyond 10: {out}");
        assert!(!out.contains("reply 1"), "oldest pair should be trimmed beyond 10: {out}");
        assert!(!out.contains("user msg 2"), "11th-oldest message should be trimmed beyond 10: {out}");
        assert!(out.contains("assistant: reply 2"), "{out}");
        assert!(out.contains("user: user msg 6"), "{out}");
        assert!(out.contains("assistant: final answer"), "{out}");
        assert!(!out.contains("interim check"), "{out}");
        assert!(!out.contains("internal trace"), "{out}");
        assert!(!out.contains("/new"), "{out}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
