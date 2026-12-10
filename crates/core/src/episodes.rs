//! Closed dispatcher episodes: event-id boundaries and recaps for folding older chat sessions.
//! Each entry marks a finished episode covering events from `start_id` through `end_id` (inclusive).
//! Events with ids after the last entry's `end_id` belong to the current open session.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::events::EventLog;
use crate::util::{has_bytes, now, read_json, write_json};

/// Maximum characters kept in a fallback fold label derived from the first user message.
const MAX_FALLBACK: usize = 120;
/// Recent episodes always included alongside range-matched ones so cache-warm starts stay in sync.
const RECENT_KEEP: usize = 50;

/// One finished dispatcher episode persisted in `episodes.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub id: i64,
    pub start_id: i64,
    pub end_id: i64,
    pub ended_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

/// Persisted list of closed episodes in rising `end_id` order.
pub struct Episodes {
    path: PathBuf,
    list: Mutex<Vec<Episode>>,
}

/// Collapses whitespace and trims a user message to a single-line fallback label.
pub fn fallback_text(text: &str) -> Option<String> {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let count = flat.chars().count();
    if count <= MAX_FALLBACK {
        return Some(flat);
    }
    let prefix: String = flat.chars().take(MAX_FALLBACK - 1).collect();
    Some(format!("{}\u{2026}", prefix.trim_end()))
}

fn is_rollover_notice(ev: &Value) -> bool {
    if ev["type"] != "system" {
        return false;
    }
    let text = ev["text"].as_str().unwrap_or("");
    text.starts_with("Started a fresh session") || text == "Session reset; next turn starts a fresh session."
}

fn is_slash_command_text(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix('/') else { return false };
    let cmd = rest.split_whitespace().next().unwrap_or("");
    matches!(
        cmd.to_ascii_lowercase().as_str(),
        "new" | "compact" | "stop" | "model" | "task" | "thread" | "usage" | "workers" | "watches" | "help"
    )
}

struct RangeMeta {
    has_content: bool,
    started_at: Option<f64>,
    fallback: Option<String>,
}

fn inspect_range(events: &EventLog, start_id: i64, end_id: i64) -> RangeMeta {
    let mut rows: Vec<Value> = Vec::new();
    let mut cmd_users: HashSet<i64> = HashSet::new();
    events.for_each_in_range(start_id, end_id, |ev| {
        if ev["type"] == "assistant"
            && ev.get("command").is_some()
            && let Some(uid) = ev["re"].as_i64()
        {
            cmd_users.insert(uid);
        }
        rows.push(ev.clone());
    });
    let mut has_content = false;
    let mut started_at: Option<f64> = None;
    let mut fallback: Option<String> = None;
    for ev in &rows {
        let lane = ev.get("lane").and_then(Value::as_str);
        if lane == Some("t") {
            continue;
        }
        let kind = ev["type"].as_str().unwrap_or("");
        let eid = ev["id"].as_i64().unwrap_or(0);
        let is_cmd_user = kind == "user"
            && (ev.get("command").is_some()
                || cmd_users.contains(&eid)
                || ev["text"].as_str().is_some_and(is_slash_command_text));
        let is_cmd_reply = kind == "assistant" && ev.get("command").is_some();
        let visible_chat = matches!(
            kind,
            "user" | "assistant" | "worker" | "approval" | "image" | "file" | "artifact" | "voice" | "rate_limit"
        ) || (kind == "system" && ev.get("quiet").and_then(Value::as_bool) != Some(true));
        if visible_chat && !is_cmd_user && !is_cmd_reply {
            has_content = true;
            if started_at.is_none() {
                started_at = ev["t"].as_f64();
            }
        }
        if fallback.is_none()
            && kind == "user"
            && !is_cmd_user
            && let Some(t) = ev["text"].as_str()
        {
            fallback = fallback_text(t);
        }
    }
    RangeMeta { has_content, started_at, fallback }
}

/// One-time migration for logs that already had rollover notices before `episodes.json` existed.
fn backfill_from_log(events: &EventLog) -> Vec<Episode> {
    let mut boundaries: Vec<(i64, f64, Option<String>)> = Vec::new();
    let mut last_new_user: Option<i64> = None;
    events.for_each_line(|line| {
        let maybe_new = has_bytes(line, b"\"/new\"");
        let maybe_rollover =
            has_bytes(line, b"Started a fresh session") || has_bytes(line, b"Session reset; next turn starts");
        if !maybe_new && !maybe_rollover {
            return;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return };
        let eid = ev["id"].as_i64().unwrap_or(0);
        if ev["type"] == "user" && ev["text"].as_str().is_some_and(|t| t.trim().eq_ignore_ascii_case("/new")) {
            last_new_user = Some(eid);
            return;
        }
        if is_rollover_notice(&ev) && eid > 0 {
            let ended_at = ev["t"].as_f64().unwrap_or_else(now);
            let recap = ev.get("episode").and_then(|e| e["recap"].as_str()).map(String::from);
            let end_id = if let Some(ep_end) = ev.get("episode").and_then(|e| e["end_id"].as_i64()) {
                ep_end
            } else if let Some(uid) = last_new_user.take().filter(|&u| u < eid && eid - u <= 5) {
                uid - 1
            } else {
                eid - 1
            };
            boundaries.push((end_id, ended_at, recap));
        }
    });

    let mut out: Vec<Episode> = Vec::new();
    for (end_id, ended_at, recap) in boundaries {
        let prev_end = out.last().map_or(0, |e| e.end_id);
        if end_id <= prev_end {
            continue;
        }
        let start_id = prev_end + 1;
        let meta = inspect_range(events, start_id, end_id);
        let cleaned = recap.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if !meta.has_content && cleaned.is_none() {
            continue;
        }
        let id = out.last().map_or(1, |e| e.id + 1);
        out.push(Episode {
            id,
            start_id,
            end_id,
            ended_at,
            started_at: meta.started_at,
            recap: cleaned,
            fallback: meta.fallback,
        });
    }
    out
}

impl Episodes {
    /// Opens `episodes.json`, or backfills once from existing rollover notices in `events.jsonl`.
    pub fn open(path: &Path, events: &EventLog) -> Episodes {
        let list = if path.exists() {
            read_json(path).and_then(|v| serde_json::from_value::<Vec<Episode>>(v).ok()).unwrap_or_default()
        } else {
            let migrated = backfill_from_log(events);
            if !migrated.is_empty() {
                let _ = write_json(path, &migrated);
            }
            migrated
        };
        Episodes { path: path.into(), list: Mutex::new(list) }
    }

    /// Closes the current episode through `end_id` (inclusive) and persists it when non-empty.
    pub fn close(&self, end_id: i64, recap: Option<&str>, events: &EventLog) -> Option<Episode> {
        let cleaned = recap.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let mut list = self.list.lock().unwrap();
        let prev_end = list.last().map_or(0, |e| e.end_id);
        if end_id <= prev_end {
            return None;
        }
        let start_id = prev_end + 1;
        let meta = inspect_range(events, start_id, end_id);
        if !meta.has_content && cleaned.is_none() {
            return None;
        }
        let ep = Episode {
            id: list.last().map_or(1, |e| e.id + 1),
            start_id,
            end_id,
            ended_at: now(),
            started_at: meta.started_at,
            recap: cleaned,
            fallback: meta.fallback,
        };
        list.push(ep.clone());
        let _ = write_json(&self.path, &*list);
        Some(ep)
    }

    /// All closed episodes in rising order.
    pub fn list(&self) -> Vec<Episode> {
        self.list.lock().unwrap().clone()
    }

    /// Closed episodes overlapping `[min_id, max_id]` plus the newest `RECENT_KEEP` episodes.
    pub fn for_range(&self, min_id: Option<i64>, max_id: Option<i64>) -> Vec<Episode> {
        let list = self.list.lock().unwrap();
        if list.len() <= RECENT_KEEP {
            return list.clone();
        }
        let recent_start = list.len().saturating_sub(RECENT_KEEP);
        let mut out = Vec::new();
        for (idx, ep) in list.iter().enumerate() {
            let overlaps = match (min_id, max_id) {
                (Some(lo), Some(hi)) => ep.end_id >= lo && ep.start_id <= hi,
                _ => false,
            };
            if overlaps || idx >= recent_start {
                out.push(ep.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("seimei-episodes-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn closes_persists_and_uses_first_non_command_user_fallback() {
        let dir = temp_dir("basic");
        let events = EventLog::open(&dir.join("events.jsonl")).unwrap();
        let eps = Episodes::open(&dir.join("episodes.json"), &events);

        // Slash command before the first real user message must be ignored for fallback.
        let cmd_u = events.add(json!({"type": "user", "text": "/usage", "lane": "c", "command": "usage"}));
        events
            .add(json!({"type": "assistant", "text": "Today: 1k", "lane": "c", "re": cmd_u["id"], "command": "usage"}));
        let u1 = events.add(json!({"type": "user", "text": "  deploy   nginx\nwith tls  ", "lane": "c"}));
        let a1 = events.add(json!({"type": "assistant", "text": "Done.", "lane": "c", "re": u1["id"]}));

        let ep1 = eps.close(a1["id"].as_i64().unwrap(), Some("Deployed nginx with TLS."), &events).unwrap();
        assert_eq!(ep1.id, 1);
        assert_eq!(ep1.start_id, 1);
        assert_eq!(ep1.end_id, a1["id"].as_i64().unwrap());
        assert_eq!(ep1.recap.as_deref(), Some("Deployed nginx with TLS."));
        assert_eq!(ep1.fallback.as_deref(), Some("deploy nginx with tls"));
        assert!(ep1.started_at.is_some());

        // Double rollover with only /new command and no recap skips creating an empty episode.
        let new_u = events.add(json!({"type": "user", "text": "/new", "lane": "c", "command": "new"}));
        let new_a = events
            .add(json!({"type": "assistant", "text": "Started.", "lane": "c", "re": new_u["id"], "command": "new"}));
        assert!(eps.close(new_a["id"].as_i64().unwrap(), None, &events).is_none());

        // Second episode without a recap keeps a clipped 120-char fallback.
        let long_msg = "a".repeat(150);
        let u2 = events.add(json!({"type": "user", "text": long_msg, "lane": "c"}));
        let a2 = events.add(json!({"type": "assistant", "text": "ok", "lane": "c", "re": u2["id"]}));
        let ep2 = eps.close(a2["id"].as_i64().unwrap(), None, &events).unwrap();
        assert_eq!(ep2.id, 2);
        assert_eq!(ep2.start_id, ep1.end_id + 1);
        assert!(ep2.recap.is_none());
        let fb = ep2.fallback.as_deref().unwrap();
        assert_eq!(fb.chars().count(), MAX_FALLBACK);
        assert!(fb.ends_with('\u{2026}'));

        // Reopening loads persisted episodes from disk.
        let reopened = Episodes::open(&dir.join("episodes.json"), &events);
        assert_eq!(reopened.list(), vec![ep1, ep2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfills_historical_rollover_notices_once_and_leaves_plain_logs_unfolded() {
        let dir = temp_dir("backfill");
        let log_path = dir.join("events.jsonl");
        let events = EventLog::open(&log_path).unwrap();
        events.add(json!({"type": "user", "text": "legacy message", "lane": "c"}));
        events.add(json!({"type": "assistant", "text": "legacy reply", "lane": "c"}));
        let plain = Episodes::open(&dir.join("episodes.json"), &events);
        assert!(plain.list().is_empty());
        assert!(!dir.join("episodes.json").exists());

        // Add a pre-feature /new + quiet rollover notice, then a newer episode.
        let new_u = events.add(json!({"type": "user", "text": "/new", "lane": "c"}));
        events.add(json!({"type": "system", "lane": "t", "quiet": true, "text": "Started a fresh session."}));
        events.add(json!({"type": "assistant", "text": "Started a fresh session.", "lane": "c", "re": new_u["id"], "command": "new"}));
        events.add(json!({"type": "user", "text": "current message", "lane": "c"}));

        let migrated = Episodes::open(&dir.join("episodes.json"), &events);
        let list = migrated.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].start_id, 1);
        assert_eq!(list[0].end_id, new_u["id"].as_i64().unwrap() - 1);
        assert_eq!(list[0].fallback.as_deref(), Some("legacy message"));
        assert!(list[0].recap.is_none());
        assert!(dir.join("episodes.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn for_range_returns_overlapping_old_episodes_plus_recent_tail() {
        let dir = temp_dir("range");
        let events = EventLog::open(&dir.join("events.jsonl")).unwrap();
        let eps = Episodes::open(&dir.join("episodes.json"), &events);

        // Create 60 closed episodes (exceeds RECENT_KEEP = 50).
        for i in 1..=60 {
            let u = events.add(json!({"type": "user", "text": format!("msg {i}"), "lane": "c"}));
            let a = events.add(json!({"type": "assistant", "text": format!("reply {i}"), "lane": "c", "re": u["id"]}));
            eps.close(a["id"].as_i64().unwrap(), Some(&format!("Recap {i}")), &events).unwrap();
        }
        // Cache-warm (None, None) returns the newest RECENT_KEEP episodes.
        let recent = eps.for_range(None, None);
        assert_eq!(recent.len(), RECENT_KEEP);
        assert_eq!(recent.first().unwrap().id, 11);
        assert_eq!(recent.last().unwrap().id, 60);

        // Older pagination page overlapping episode 2 includes episode 2 plus the recent tail.
        let older = eps.for_range(Some(3), Some(4));
        assert_eq!(older.first().unwrap().id, 2);
        assert_eq!(older.len(), RECENT_KEEP + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
