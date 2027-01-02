//! What the dispatcher must not lose to a compaction: the checklist its PreCompact hook hands the compactor, and the block seimei puts back on the first message after one (notes, open board items, running shikigami, the user's last words).
//! Compaction is lossy and the built-in re-attachment goes by recency, so the must-keep state comes back deterministically.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate};
use regex::Regex;
use serde_json::Value;

use crate::events::Event;
use crate::util::{chars, local_time, now};

/// The compaction hook prints this; the harness appends it to the compactor's instructions.
const CHECKLIST: &str = include_str!("checklist.md");
/// Compact core dispatcher rules and top MCP tool signatures re-injected after compaction so compaction never wipes them.
const CORE_RULES: &str = "\
## Core dispatcher rules
- Replies go to a phone: answer first, keep short, avoid wide tables, follow [style].
- Markers at start of a reply (removed, any order): `chat:` sends to chat, `trajectory:` keeps in trajectory, first line `re: <5-60 exact words>` quotes a user message.
- Delegate multi-step coding, research or >5 tool calls to a shikigami via mcp__seimei__summon (worktree for concurrent edits, ask user before >5 running). Answer opinion questions yourself.
- Worker reports already reach the user as cards: add only what the card lacks or what is next.
- Never paste secrets in chat: use mcp__seimei__secret and pass only the file path.
- Never stop, close, attach, delete or resume the user's own sessions without asking first.

## Top MCP tool signatures (mcp__seimei__*)
- summon(name*, task*, cwd*, model*, [effort, context, role=build|gate, worktree, task_id, project, mode, tools, harness, quiet, ephemeral, handoff_from, confirmed])
- message(worker*, text*, [task_id, rotate])
- peek(worker*, [count=30, full=false])
- tasks(action*=list|add|update|done|remove|order|project, [id, ids, title, project, owner, state, worker, note, numbered, name, paused, color, q])
- send_file(path*, [caption])
- show_image(path*, [caption])
- workers([archived, metrics, worker])
- watch(action*=list|add|remove|after_restart, [trigger, target, title, body, level, key, reply, hours, repeat, note, bundle, every, session, message, id])
- recall(q*, [scope, limit])";
const RULES_MAX: usize = 8000;
const STATE_MAX: usize = 8000;
const ASSETS_MAX: usize = 4000;
const NOTES_MAX: usize = 8000;
const AGY_RECALL_HINT: &str = "note: compaction summary may drop unpromoted details; call mcp__seimei__recall(q) before claiming an asset/design does not exist.";
const CHAT_LAST: usize = 10;
/// Recent chat messages together, chars (about 2k tokens).
const CHAT_MAX: usize = 8000;
const CHAT_ONE: usize = 1500;
/// Sections in state.md older than this many days get a concise stale-state hint.
pub const STATE_STALE_DAYS: i64 = 10;
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").unwrap());

/// The dispatcher's own settings: the deny rules, and a compaction hook that prints the checklist, which no shikigami and none of the user's sessions get.
pub fn settings(path: &Path, deny: &[String]) -> String {
    let _ = std::fs::write(path, CHECKLIST);
    crate::workers::harness::settings(deny, Some(path))
}

fn clip(text: &str, n: usize, more: &str) -> String {
    if text.chars().count() <= n { text.into() } else { format!("{}\n[... {more}]", chars(text, n).trim_end()) }
}

fn heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes).is_some_and(|b| b.is_ascii_whitespace()) {
        let rest = trimmed[hashes..].trim();
        (!rest.is_empty()).then_some(rest)
    } else {
        None
    }
}

fn section_label(heading: &str, date: &str) -> String {
    let stripped = heading.replace(&format!("({date})"), "").replace(&format!("[{date}]"), "").replace(date, "");
    stripped.trim().trim_end_matches(['-', ':', '|', ',']).trim().to_string()
}

/// Parses `state.md` sections carrying `YYYY-MM-DD` dates and returns `(section, date)` pairs older than `STATE_STALE_DAYS`.
pub fn stale_state_sections(text: &str, today: NaiveDate) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    let mut pending: Option<String> = None;
    let mut record = |name: String, date_str: &str| {
        if name.is_empty() {
            return;
        }
        let Ok(date) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else { return };
        if (today - date).num_days() > STATE_STALE_DAYS && seen.insert(name.clone()) {
            out.push((name, date_str.to_string()));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(h) = heading_text(trimmed) {
            if let Some(m) = DATE_RE.find(h) {
                let d = m.as_str();
                record(section_label(h, d), d);
                pending = None;
            } else {
                pending = Some(h.to_string());
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(name) = pending.take()
            && let Some(m) = DATE_RE.find(trimmed)
        {
            record(name, m.as_str());
        }
    }
    out
}

/// One concise stale-state hint line for `state.md` sections older than `STATE_STALE_DAYS`, or None.
pub fn stale_state_hint(text: &str, today: NaiveDate) -> Option<String> {
    let stale = stale_state_sections(text, today);
    if stale.is_empty() {
        return None;
    }
    let items: Vec<String> = stale.into_iter().map(|(name, d)| format!("{name} ({d})")).collect();
    Some(format!("stale state (>{STATE_STALE_DAYS}d): {}", items.join(", ")))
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

fn read_trimmed(path: &Path) -> String {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).trim().to_string()).unwrap_or_default()
}

/// Reads `<rules_dir>/rules.md` trimmed and capped to `RULES_MAX`, returning empty string if missing or empty.
pub fn read_rules(rules_dir: &Path) -> String {
    let path = rules_dir.join("rules.md");
    if !path.is_file() {
        return String::new();
    }
    let text = read_trimmed(&path);
    if text.is_empty() {
        return String::new();
    }
    clip(&text, RULES_MAX, &format!("clipped at {RULES_MAX} chars; read {} for the rest", path.display()))
}

fn bounded_section(path: &Path, text: &str, cap: usize) -> (String, Option<String>) {
    let count = text.chars().count();
    if count <= cap {
        return (format!("## {}\n{text}", path.display()), None);
    }
    let dropped = count - cap;
    let warn = format!(
        "WARNING: {} overflow ({count} > {cap} chars, {dropped} clipped) - trim or archive it.",
        path.display()
    );
    let shown = clip(text, cap, &format!("OVERFLOW {count}/{cap} chars; {dropped} clipped in {}", path.display()));
    (format!("## {}\n{shown}\n{warn}", path.display()), Some(warn))
}

/// Keeps the newest `cap` characters of a state file, preferring a markdown section boundary near the cut.
fn tail_keep(text: &str, cap: usize) -> String {
    let count = text.chars().count();
    if count <= cap {
        return text.to_string();
    }
    let cut = count - cap;
    let byte = text.char_indices().nth(cut).map_or(text.len(), |(i, _)| i);
    let slice = &text[byte..];
    let start = slice.find("\n## ").filter(|i| *i <= slice.len() / 4).map_or(byte, |i| byte + i + 1);
    text[start..].trim_start().to_string()
}

fn bounded_state_section(path: &Path, text: &str, cap: usize) -> (String, Option<String>) {
    let count = text.chars().count();
    if count <= cap {
        return (format!("## {}\n{text}", path.display()), None);
    }
    let kept = tail_keep(text, cap);
    let kept_count = kept.chars().count();
    let dropped = count.saturating_sub(kept_count);
    let warn = format!(
        "WARNING: {} overflow ({count} > {cap} chars, {dropped} older chars clipped) - trim or archive it.",
        path.display()
    );
    let shown = format!("[newest {kept_count} chars kept; {dropped} older chars clipped]\n{kept}");
    (format!("## {}\n{shown}\n{warn}", path.display()), Some(warn))
}

fn paused_items_from_disk(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("tasks.json")).ok()?;
    let val = serde_json::from_slice::<Value>(&bytes).ok()?;
    let mut held: Vec<&str> = vec![];
    if let Some(projects) = val["projects"].as_array() {
        for p in projects {
            if p["paused"].as_bool() == Some(true)
                && let Some(name) = p["name"].as_str()
            {
                held.push(name);
            }
        }
    }
    let mut items: Vec<String> = vec![];
    if let Some(tasks) = val["tasks"].as_array() {
        for t in tasks {
            if t["state"].as_str() == Some("paused") {
                let id = t["id"].as_str().unwrap_or("");
                let project = t["project"].as_str().unwrap_or("");
                items.push(format!("{id} ({project})"));
            }
        }
    }
    for name in held {
        items.push(format!("project:{name}"));
    }
    (!items.is_empty()).then(|| items.join(", "))
}

/// The [seimei] After compaction: block. state: the open board items and the running shikigami.
/// recap: optional short summary written by the previous session right before rollover.
pub fn block(notes: &Path, events: &[Event], state: &str, recap: Option<&str>) -> String {
    block_at(notes, events, state, recap, Local::now().date_naive())
}

/// Like `block`, reading global standing rules from `rules_dir/rules.md` alongside per-thread `notes`.
pub fn block_with_rules(rules_dir: &Path, notes: &Path, events: &[Event], state: &str, recap: Option<&str>) -> String {
    block_with_rules_at_for(rules_dir, notes, events, state, recap, Local::now().date_naive(), false)
}

/// Like `block_with_rules`, with an optional post-compaction recall reminder when hooks do not run pre-compact.
pub fn block_with_rules_for(
    rules_dir: &Path,
    notes: &Path,
    events: &[Event],
    state: &str,
    recap: Option<&str>,
    agy_hint: bool,
) -> String {
    block_with_rules_at_for(rules_dir, notes, events, state, recap, Local::now().date_naive(), agy_hint)
}

/// How much of the dispatcher prompt the recall block should duplicate.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlockOpts {
    pub agy_hint: bool,
    /// Fresh-rollover sessions already carry the full prompt, so CORE_RULES is omitted.
    pub is_rollover: bool,
    /// False when the prompt already embeds rules.md (project threads).
    pub include_rules: bool,
}

/// Like `block_with_rules_for`, with explicit rollover and rules-dedup options.
pub fn block_with_rules_opts(
    rules_dir: &Path,
    notes: &Path,
    events: &[Event],
    state: &str,
    recap: Option<&str>,
    today: NaiveDate,
    opts: BlockOpts,
) -> String {
    block_with_rules_at_opts(rules_dir, notes, events, state, recap, today, opts)
}

/// Like `block`, with an explicit `today` date for deterministic stale-state detection.
pub fn block_at(notes: &Path, events: &[Event], state: &str, recap: Option<&str>, today: NaiveDate) -> String {
    let dir = notes.parent().unwrap_or(Path::new("."));
    block_with_rules_at_for(dir, notes, events, state, recap, today, false)
}

/// Like `block_at`, with an optional 1-line post-compaction recall reminder when hooks do not run pre-compact.
pub fn block_at_for(notes: &Path, events: &[Event], state: &str, today: NaiveDate, agy_hint: bool) -> String {
    let dir = notes.parent().unwrap_or(Path::new("."));
    block_with_rules_at_for(dir, notes, events, state, None, today, agy_hint)
}

/// Core builder for the post-compaction recall block.
pub fn block_with_rules_at_for(
    rules_dir: &Path,
    notes: &Path,
    events: &[Event],
    state: &str,
    recap: Option<&str>,
    today: NaiveDate,
    agy_hint: bool,
) -> String {
    block_with_rules_at_opts(
        rules_dir,
        notes,
        events,
        state,
        recap,
        today,
        BlockOpts { agy_hint, is_rollover: false, include_rules: true },
    )
}

fn block_with_rules_at_opts(
    rules_dir: &Path,
    notes: &Path,
    events: &[Event],
    state: &str,
    recap: Option<&str>,
    today: NaiveDate,
    opts: BlockOpts,
) -> String {
    let notes_dir = notes.parent().unwrap_or(Path::new("."));
    let agy_hint = opts.agy_hint;
    let same_dir = notes_dir == rules_dir;
    let rules_path = rules_dir.join("rules.md");
    let state_path = notes_dir.join("state.md");
    let assets_path = notes_dir.join("assets.md");
    let has_split = rules_path.is_file() || (same_dir && (state_path.is_file() || assets_path.is_file()));
    let notes_text = read_trimmed(notes);
    let mut warnings: Vec<String> = vec![];
    let mut body_parts: Vec<String> = vec![];
    if !has_split {
        if notes_text.is_empty() {
            body_parts.push(format!("## {}\n(empty)", notes.display()));
        } else {
            let (sec, warn) = bounded_section(notes, &notes_text, NOTES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
        }
    } else {
        let rules_text = if rules_path.is_file() { read_trimmed(&rules_path) } else { String::new() };
        let state_text = if same_dir && state_path.is_file() { read_trimmed(&state_path) } else { String::new() };
        let assets_text = if same_dir && assets_path.is_file() { read_trimmed(&assets_path) } else { String::new() };
        let mut added = false;
        if opts.include_rules && !rules_text.is_empty() {
            let (sec, warn) = bounded_section(&rules_path, &rules_text, RULES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !state_text.is_empty() {
            let (mut sec, warn) = bounded_state_section(&state_path, &state_text, STATE_MAX);
            if let Some(hint) = stale_state_hint(&state_text, today) {
                sec.push_str(&format!("\n\n{hint}"));
            }
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !assets_text.is_empty() {
            let (sec, warn) = bounded_section(&assets_path, &assets_text, ASSETS_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !notes_text.is_empty() && notes_text != rules_text && notes_text != state_text && notes_text != assets_text {
            let (sec, warn) = bounded_section(notes, &notes_text, NOTES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !added {
            body_parts.push(format!("## {}\n(empty)", notes.display()));
        }
    }
    let mut parts = vec![
        "[seimei] After compaction: what must survive it, put back by seimei (no need to re-read these now)."
            .to_string(),
    ];
    if agy_hint {
        parts.push(AGY_RECALL_HINT.to_string());
    }
    if !warnings.is_empty() {
        parts.push(warnings.join("\n"));
    }
    if !opts.is_rollover {
        parts.push(CORE_RULES.to_string());
    }
    if let Some(summary) = recap.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("## Recap from previous session\n{summary}"));
    }
    parts.extend(body_parts);
    if !state.is_empty() {
        parts.push(state.into());
    }
    if same_dir
        && !state.contains("## Paused board items")
        && let Some(paused) = paused_items_from_disk(rules_dir)
    {
        parts.push(format!("## Paused board items\n{paused}"));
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

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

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

    #[test]
    fn notes_only_stays_backwards_compatible() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-legacy-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");

        let empty = block_at(&notes, &[], "", None, ymd(2026, 12, 10));
        assert!(empty.contains(&format!("## {}\n(empty)", notes.display())), "{empty}");

        std::fs::write(&notes, "Keep replies short.\n").unwrap();
        let full = block_at(&notes, &[], "## Open board items\n#1 open", None, ymd(2026, 12, 10));
        assert!(full.contains(&format!("## {}\nKeep replies short.", notes.display())), "{full}");
        assert!(full.contains("## Open board items\n#1 open"), "{full}");
        assert!(!full.contains("stale state"), "{full}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_and_state_split_injects_in_order_and_flags_stale_sections() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-split-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        let rules = dir.join("rules.md");
        let state = dir.join("state.md");

        std::fs::write(&rules, "- Always verify before reporting.\n").unwrap();
        std::fs::write(
            &state,
            "## seimei (2026-12-10)\nActive branch.\n\n\
             ## boundary [2026-11-30]\nExactly 10 days old, still fresh.\n\n\
             ## yah (2026-11-23)\nWaiting on upstream.\n\n\
             ### dsh-web [2026-11-23]\nParked.\n\n\
             ## legacy-section\nupdated: 2026-11-20\nOld body.\n",
        )
        .unwrap();

        let out = block_at(&notes, &[], "", None, ymd(2026, 12, 10));
        let r_pos = out.find(&format!("## {}", rules.display())).expect("rules section");
        let s_pos = out.find(&format!("## {}", state.display())).expect("state section");
        assert!(r_pos < s_pos, "rules must precede state:\n{out}");
        assert!(!out.contains(&format!("## {}", notes.display())), "empty notes omitted when split exists:\n{out}");
        assert!(
            out.contains("stale state (>10d): yah (2026-11-23), dsh-web (2026-11-23), legacy-section (2026-11-20)"),
            "{out}"
        );
        assert!(!out.contains("boundary (2026-11-30)"), "10d exact is not >10d:\n{out}");
        assert!(!out.contains("seimei (2026-12-10),"), "{out}");

        // When notes.md also exists with distinct content, all three appear in order without duplication.
        std::fs::write(&notes, "Extra scratch notes.\n").unwrap();
        let with_notes = block_at(&notes, &[], "", None, ymd(2026, 12, 10));
        let n_pos = with_notes.find(&format!("## {}", notes.display())).expect("notes section");
        assert!(s_pos < n_pos, "state must precede notes:\n{with_notes}");

        // Identical content in notes.md is not duplicated.
        std::fs::write(&notes, "- Always verify before reporting.\n").unwrap();
        let dedup = block_at(&notes, &[], "", None, ymd(2026, 12, 10));
        assert!(!dedup.contains(&format!("## {}", notes.display())), "{dedup}");

        // Core dispatcher rules and top MCP signatures are always re-injected after compaction.
        assert!(dedup.contains("## Core dispatcher rules"), "{dedup}");
        for tool in
            ["summon(", "message(", "peek(", "tasks(", "send_file(", "show_image(", "workers(", "watch(", "recall("]
        {
            assert!(dedup.contains(tool), "missing {tool} in recall block:\n{dedup}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn assets_overflow_warning_paused_items_and_agy_hint() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-tier2-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        std::fs::write(dir.join("rules.md"), "- rule one\n").unwrap();
        let big_assets = "a".repeat(ASSETS_MAX + 37);
        std::fs::write(dir.join("assets.md"), &big_assets).unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#42","project":"demo","state":"paused"}],"projects":[{"name":"parked-proj","paused":true}]}"##,
        )
        .unwrap();

        let out = block_at_for(&notes, &[], "", ymd(2026, 12, 24), true);
        assert!(out.contains(AGY_RECALL_HINT), "{out}");
        assert!(out.contains(&format!("overflow ({} > {ASSETS_MAX} chars, 37 clipped)", ASSETS_MAX + 37)), "{out}");
        assert!(out.contains("## Paused board items\n#42 (demo), project:parked-proj"), "{out}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollover_omits_duplicate_rules_and_state_keeps_its_tail() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-rollover-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        std::fs::write(dir.join("rules.md"), "- Standing rule one.\n").unwrap();
        let state = format!("{}\n## latest [2026-12-10]\nNEWEST-MARKER\n", "old state line\n".repeat(1200));
        std::fs::write(dir.join("state.md"), state).unwrap();
        let base = BlockOpts { agy_hint: false, is_rollover: false, include_rules: true };
        let thread_rollover = block_with_rules_opts(
            &dir,
            &notes,
            &[],
            "",
            None,
            ymd(2026, 12, 10),
            BlockOpts { is_rollover: true, include_rules: false, ..base },
        );
        assert!(!thread_rollover.contains("## Core dispatcher rules"), "{thread_rollover}");
        assert!(!thread_rollover.contains("Standing rule one"), "{thread_rollover}");
        assert!(thread_rollover.contains("NEWEST-MARKER"), "{thread_rollover}");
        assert!(thread_rollover.contains("older chars clipped"), "{thread_rollover}");
        assert!(thread_rollover.matches("old state line").count() < 700, "{thread_rollover}");
        let compaction = block_with_rules_opts(&dir, &notes, &[], "", None, ymd(2026, 12, 10), base);
        assert!(compaction.contains("## Core dispatcher rules"), "{compaction}");
        assert!(compaction.contains("Standing rule one"), "{compaction}");
        assert!(compaction.contains("NEWEST-MARKER"), "{compaction}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_keep_ignores_a_heading_only_near_the_end() {
        let text = format!("{}\n## tiny\nlast", "a".repeat(10_000));
        let kept = tail_keep(&text, 8000);
        assert!(kept.chars().count() > 7000, "late heading must not discard most of the tail");
        let early = format!("{}\n## next\n{}", "a".repeat(200), "b".repeat(7900));
        let kept = tail_keep(&early, 8000);
        assert!(kept.starts_with("## next\n"), "{kept}");
    }
}
