//! History search: the messages of the chat, the side threads and the shikigami that hold every word of a query, newest first.

use std::io::{Read, Seek, SeekFrom};

use crate::events::EventLog;
use serde_json::{Value, json};

/// The kinds of event a search reads: what was said, reports, notes and captions; tool calls and their output stay out.
const KINDS: [&str; 7] = ["user", "assistant", "voice", "worker", "system", "image", "file"];
/// A snippet's characters before its first match, and in all.
const BEFORE: usize = 40;
const WIDTH: usize = 180;
/// The longest query read, in characters.
const MAX_QUERY: usize = 200;

/// One event log searched directly from disk without loading all events into memory.
pub struct LogSource<'a> {
    /// "chat", "thread" or "worker".
    pub kind: &'static str,
    /// Empty for the chat.
    pub id: String,
    pub name: String,
    pub log: &'a EventLog,
    /// Optional in-RAM newest timestamp hint (e.g. `rec.updated`) to sort and skip stale logs without opening them.
    pub newest_hint: Option<f64>,
}

#[derive(serde::Deserialize)]
struct SearchRow {
    id: Option<Value>,
    #[serde(default)]
    t: f64,
    #[serde(rename = "type")]
    kind: Option<String>,
    lane: Option<String>,
    text: Option<String>,
    caption: Option<String>,
    who: Option<Value>,
}

struct Hit {
    t: f64,
    source: usize,
    id: Value,
    kind: String,
    lane: String,
    parts: Vec<String>,
    who: Option<Value>,
}

#[derive(serde::Deserialize)]
struct TimeRow {
    #[serde(default)]
    t: f64,
}

#[cfg(test)]
static TAIL_OPENS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The newest timestamp a log can hold and its file mtime, read from the tail without scanning the file.
fn newest_time(log: &EventLog) -> (f64, f64) {
    #[cfg(test)]
    TAIL_OPENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let Ok(mut file) = std::fs::File::open(log.path()) else { return (0.0, 0.0) };
    let Ok(meta) = file.metadata() else { return (0.0, 0.0) };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    let len = meta.len();
    let mut newest = mtime;
    if len > 0 {
        let window = len.min(16 * 1024);
        if file.seek(SeekFrom::Start(len - window)).is_ok() {
            let mut buf = vec![0u8; window as usize];
            if file.read_exact(&mut buf).is_ok() {
                for line in buf.rsplit(|&b| b == b'\n') {
                    let trimmed = line.trim_ascii();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(row) = serde_json::from_slice::<TimeRow>(trimmed)
                        && row.t > 0.0
                    {
                        newest = row.t;
                        break;
                    }
                }
            }
        }
    }
    (newest, mtime)
}

/// Extracts the top-level `t` number cheaply so older lines can stop the reverse scan before word checks.
fn raw_t(line: &[u8]) -> Option<f64> {
    let at = memchr::memmem::find(line, b"\"t\":")?;
    let rest = &line[at + 4..];
    let start = rest.iter().position(|b| !b.is_ascii_whitespace())?;
    let mut end = start;
    while end < rest.len() && (rest[end].is_ascii_digit() || matches!(rest[end], b'.' | b'-' | b'+' | b'e' | b'E')) {
        end += 1;
    }
    std::str::from_utf8(&rest[start..end]).ok()?.parse().ok()
}

/// ASCII case-insensitive substring check on raw bytes without allocating.
fn contains_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    let n = needle_lower.len();
    if n == 0 {
        return true;
    }
    if hay.len() < n {
        return false;
    }
    let first = needle_lower[0];
    let first_up = first.to_ascii_uppercase();
    let end = hay.len() - n + 1;
    let mut i = 0;
    while i < end {
        let off = if first == first_up {
            memchr::memchr(first, &hay[i..end])
        } else {
            memchr::memchr2(first, first_up, &hay[i..end])
        };
        let Some(rel) = off else { return false };
        let at = i + rel;
        if hay[at..at + n].eq_ignore_ascii_case(needle_lower) {
            return true;
        }
        i = at + 1;
    }
    false
}

/// True when `word` is pure printable ASCII without JSON-escaped chars (`"` or `\`).
fn is_plain_ascii(word: &str) -> bool {
    word.bytes().all(|b| (0x20..=0x7e).contains(&b) && b != b'"' && b != b'\\')
}

/// Matches every query word in `text`, avoiding a full `to_lowercase()` allocation when all words are ASCII.
fn matches_all(text: &str, words: &[String], all_ascii: bool) -> bool {
    if all_ascii {
        let bytes = text.as_bytes();
        words.iter().all(|w| contains_ascii_ci(bytes, w.as_bytes()))
    } else {
        let low = text.to_lowercase();
        words.iter().all(|w| low.contains(w.as_str()))
    }
}

/// Scans logs newest first from disk, prefiltering raw bytes before JSON parsing, and returns up to `limit` hits newest first.
/// Stops a source once its lines fall before the page floor and skips older sources, so a full page returns without reading every log.
pub fn search_logs(sources: &[LogSource<'_>], query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
    let words = words(query);
    if words.is_empty() || limit == 0 {
        return (vec![], false);
    }
    let all_ascii = words.iter().all(|w| w.is_ascii());
    // Plain ASCII words must appear case-insensitively in the raw JSON unless the line uses `\u` escapes.
    let raw_words: Vec<&[u8]> = words.iter().filter(|w| is_plain_ascii(w)).map(String::as_bytes).collect();
    // Bounded top-K buffer sorted newest-first once trimmed; `floor_t` is the oldest timestamp that can still make the page.
    let mut found: Vec<Hit> = Vec::with_capacity(limit.min(256) * 2);
    let mut floor_t: Option<f64> = None;
    let mut more = false;
    let trim_at = limit.saturating_mul(4).max(128);
    let compact = |found: &mut Vec<Hit>, floor_t: &mut Option<f64>, more: &mut bool| {
        if found.len() < limit {
            return;
        }
        found.sort_by(|a, b| b.t.total_cmp(&a.t));
        let mut end = limit;
        while end < found.len() && found[end].t == found[end - 1].t {
            end += 1;
        }
        if end < found.len() {
            *more = true;
        }
        *floor_t = found.get(end - 1).map(|h| h.t);
        if found.len() >= trim_at {
            found.truncate(end);
        }
    };
    let mut order: Vec<(usize, f64, f64)> = sources
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let (newest, mtime) = match src.newest_hint.filter(|t| t.is_finite() && *t > 0.0) {
                Some(t) => (t, t),
                None => newest_time(src.log),
            };
            (i, newest, mtime)
        })
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.2.total_cmp(&a.2)).then_with(|| a.0.cmp(&b.0)));
    for (s_idx, newest, _) in order {
        if more && floor_t.is_some_and(|ft| newest < ft) {
            break;
        }
        let src = &sources[s_idx];
        src.log.for_each_line_rev(|line| {
            if let Some(ft) = floor_t
                && raw_t(line).is_some_and(|t| t < ft)
                && serde_json::from_slice::<TimeRow>(line).is_ok_and(|r| r.t < ft)
            {
                if more {
                    return false;
                }
                // Below the floor while more is still false: look for a genuine older hit before stopping.
                let candidate = raw_words.is_empty()
                    || memchr::memmem::find(line, b"\\u").is_some()
                    || raw_words.iter().all(|w| contains_ascii_ci(line, w));
                if candidate
                    && let Ok(row) = serde_json::from_slice::<SearchRow>(line)
                    && !before.is_some_and(|b| row.t >= b)
                    && let Some(kind) = row.kind.filter(|k| KINDS.contains(&k.as_str()))
                {
                    let text = if kind == "image" || kind == "file" { row.caption } else { row.text };
                    if text.filter(|s| !s.is_empty()).is_some_and(|text| matches_all(&text, &words, all_ascii)) {
                        more = true;
                        return false;
                    }
                }
                return true;
            }
            if !raw_words.is_empty() && memchr::memmem::find(line, b"\\u").is_none() {
                for &w in &raw_words {
                    if !contains_ascii_ci(line, w) {
                        return true;
                    }
                }
            }
            let Ok(row) = serde_json::from_slice::<SearchRow>(line) else { return true };
            if before.is_some_and(|b| row.t >= b) {
                return true;
            }
            if floor_t.is_some_and(|ft| row.t < ft) {
                if more {
                    return false;
                }
                if let Some(kind) = row.kind.filter(|k| KINDS.contains(&k.as_str())) {
                    let text = if kind == "image" || kind == "file" { row.caption } else { row.text };
                    if text.filter(|s| !s.is_empty()).is_some_and(|text| matches_all(&text, &words, all_ascii)) {
                        more = true;
                        return false;
                    }
                }
                return true;
            }
            let Some(kind) = row.kind.filter(|k| KINDS.contains(&k.as_str())) else { return true };
            let text = if kind == "image" || kind == "file" { row.caption } else { row.text };
            let Some(text) = text.filter(|s| !s.is_empty()) else { return true };
            if matches_all(&text, &words, all_ascii) {
                let snippet = parts(&text, &words);
                let t = row.t;
                found.push(Hit {
                    t,
                    source: s_idx,
                    id: row.id.unwrap_or(Value::Null),
                    kind,
                    lane: row.lane.unwrap_or_else(|| "c".into()),
                    parts: snippet,
                    who: row.who,
                });
                if (found.len() >= limit && (floor_t.is_none() || t > floor_t.unwrap_or(0.0))) || found.len() >= trim_at
                {
                    compact(&mut found, &mut floor_t, &mut more);
                }
            }
            true
        });
    }
    found.sort_by(|a, b| b.t.total_cmp(&a.t));
    // A page ends after every hit with its last hit's time, so the next page (before that time) skips none and repeats none.
    let mut end = found.len().min(limit);
    while end > 0 && end < found.len() && found[end].t == found[end - 1].t {
        end += 1;
    }
    let has_more = more || end < found.len();
    let hits = found
        .into_iter()
        .take(end)
        .map(|h| {
            let src = &sources[h.source];
            let mut hit = json!({"in": src.kind, "log": src.id, "name": src.name, "id": h.id, "t": h.t,
                "type": h.kind, "lane": h.lane, "parts": h.parts});
            if h.kind == "voice" {
                hit["who"] = h.who.unwrap_or(Value::Null);
            }
            hit
        })
        .collect();
    (hits, has_more)
}

/// The query's words, lowercased.
fn words(query: &str) -> Vec<String> {
    let query: String = query.chars().take(MAX_QUERY).collect();
    let mut words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    words.sort();
    words.dedup();
    words
}

/// A snippet of `text` around its first match, split into plain and matched parts, plain first.
fn parts(text: &str, words: &[String]) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (low, from) = folded(&text);
    // The matches as byte ranges of `text`, merged where they touch.
    let mut hits: Vec<(usize, usize)> = vec![];
    for w in words {
        for (a, m) in low.match_indices(w.as_str()) {
            let last = from[a + m.len() - 1];
            hits.push((from[a], last + text[last..].chars().next().map_or(1, char::len_utf8)));
        }
    }
    hits.sort();
    let mut merged: Vec<(usize, usize)> = vec![];
    for (a, b) in hits {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let first = merged.first().map_or(0, |m| m.0);
    let start = text[..first].char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
    let end = text[start..].char_indices().nth(WIDTH).map_or(text.len(), |(i, _)| start + i);
    let mut out = vec![if start > 0 { "...".to_string() } else { String::new() }];
    let mut at = start;
    for (a, b) in merged.into_iter().filter(|m| m.0 < end) {
        let b = b.min(end);
        out.last_mut().unwrap().push_str(&text[at..a]);
        out.push(text[a..b].to_string());
        out.push(String::new());
        at = b;
    }
    out.last_mut().unwrap().push_str(&text[at..end]);
    if end < text.len() {
        out.last_mut().unwrap().push_str("...");
    }
    out
}

/// The text lowercased, and for each byte of that the byte of `text` its character came from.
fn folded(text: &str) -> (String, Vec<usize>) {
    let mut low = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        low.extend(c.to_lowercase());
        from.resize(low.len(), i);
    }
    (low, from)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestLogs {
        dir: std::path::PathBuf,
        entries: Vec<(&'static str, String, EventLog)>,
    }

    impl TestLogs {
        fn new(specs: &[(&'static str, &str, Vec<Value>)]) -> TestLogs {
            let dir = std::env::temp_dir().join(format!("seimei-search-{}", crate::util::uuid4()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut entries = Vec::with_capacity(specs.len());
            for (i, (kind, id, events)) in specs.iter().enumerate() {
                let p = dir.join(format!("{i}.jsonl"));
                let body: String = events.iter().map(|e| format!("{e}\n")).collect();
                std::fs::write(&p, body).unwrap();
                entries.push((*kind, (*id).into(), EventLog::open_cold(&p).unwrap()));
            }
            TestLogs { dir, entries }
        }

        fn search(&self, query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
            let sources: Vec<LogSource<'_>> = self
                .entries
                .iter()
                .map(|(kind, id, log)| LogSource { kind, id: id.clone(), name: id.clone(), log, newest_hint: None })
                .collect();
            search_logs(&sources, query, before, limit)
        }
    }

    impl Drop for TestLogs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn ev(id: i64, t: f64, kind: &str, text: &str) -> Value {
        json!({"id": id, "t": t, "type": kind, "text": text})
    }

    fn ids(hits: &[Value]) -> Vec<(String, i64)> {
        hits.iter().map(|h| (h["in"].as_str().unwrap().to_string(), h["id"].as_i64().unwrap())).collect()
    }

    #[test]
    fn every_word_must_match_in_any_case() {
        let logs = TestLogs::new(&[(
            "chat",
            "",
            vec![ev(1, 1.0, "user", "Find me a ThinkPad X1"), ev(2, 2.0, "assistant", "a thinkpad")],
        )]);
        let (hits, more) = logs.search("x1 THINKPAD", None, 50);
        assert_eq!(ids(&hits), [("chat".to_string(), 1)]);
        assert!(!more);
    }

    #[test]
    fn tool_calls_stay_out_and_captions_count() {
        let logs = TestLogs::new(&[(
            "chat",
            "",
            vec![
                ev(1, 1.0, "tool", "grep deal"),
                ev(2, 2.0, "tool_result", "deal"),
                json!({"id": 3, "t": 3.0, "type": "image", "file": "a.png", "caption": "the deal"}),
            ],
        )]);
        assert_eq!(ids(&logs.search("deal", None, 50).0), [("chat".to_string(), 3)]);
    }

    #[test]
    fn newest_first_across_logs_and_paged_by_time() {
        let logs = TestLogs::new(&[
            ("chat", "", vec![ev(1, 1.0, "user", "deal"), ev(2, 4.0, "user", "deal")]),
            ("thread", "t1", vec![ev(1, 3.0, "assistant", "deal")]),
            ("worker", "w1", vec![ev(5, 2.0, "assistant", "deal")]),
        ]);
        let (page, more) = logs.search("deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 2), ("thread".to_string(), 1)]);
        assert!(more);
        let (page, more) = logs.search("deal", page[1]["t"].as_f64(), 2);
        assert_eq!(ids(&page), [("worker".to_string(), 5), ("chat".to_string(), 1)]);
        assert!(!more);
    }

    #[test]
    fn a_page_keeps_every_hit_of_its_last_time() {
        let logs = TestLogs::new(&[
            ("chat", "", vec![ev(1, 1.0, "user", "deal"), ev(2, 2.0, "user", "deal")]),
            ("thread", "t1", vec![ev(1, 2.0, "user", "deal")]),
        ]);
        let (page, more) = logs.search("deal", None, 1);
        assert_eq!(page.len(), 2);
        assert!(more);
    }

    #[test]
    fn an_empty_query_finds_nothing() {
        let logs = TestLogs::new(&[("chat", "", vec![ev(1, 1.0, "user", "deal")])]);
        assert!(logs.search("  ", None, 50).0.is_empty());
    }

    #[test]
    fn snippets_mark_the_matches() {
        assert_eq!(parts("Buy the\n  ThinkPad now", &words("thinkpad buy")), ["", "Buy", " the ", "ThinkPad", " now"]);
    }

    #[test]
    fn long_text_is_cut_around_the_first_match() {
        let text = format!("{} deal {}", "a".repeat(100), "b".repeat(300));
        let p = parts(&text, &words("deal"));
        assert_eq!(p.len(), 3);
        assert!(p[0].starts_with("...") && p[0].ends_with(" "));
        assert_eq!(p[0].len(), 3 + BEFORE);
        assert_eq!(p[1], "deal");
        assert!(p[2].ends_with("..."));
    }

    #[test]
    fn case_folding_that_changes_length_keeps_the_marks_right() {
        // The Turkish dotted I lowercases to two characters.
        assert_eq!(parts("İstanbul deal", &words("deal")), ["İstanbul ", "deal", ""]);
        assert_eq!(parts("Grüße", &words("grü")), ["", "Grü", "ße"]);
    }

    #[test]
    fn reverse_scan_returns_newest_hits_and_pages_into_older_logs() {
        let logs = TestLogs::new(&[
            (
                "chat",
                "",
                vec![
                    ev(1, 1.0, "user", "deal one"),
                    ev(2, 2.0, "user", "deal two"),
                    ev(3, 3.0, "user", "deal three"),
                    ev(4, 4.0, "user", "deal four"),
                    ev(5, 5.0, "user", "deal five"),
                ],
            ),
            ("worker", "w1", vec![ev(1, 0.5, "assistant", "old deal")]),
        ]);
        let (page, more) = logs.search("deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 5), ("chat".to_string(), 4)]);
        assert!(more);
        let (page, more) = logs.search("deal", page[1]["t"].as_f64(), 2);
        assert_eq!(ids(&page), [("chat".to_string(), 3), ("chat".to_string(), 2)]);
        assert!(more);
        let (page, more) = logs.search("deal", page[1]["t"].as_f64(), 2);
        assert_eq!(ids(&page), [("chat".to_string(), 1), ("worker".to_string(), 1)]);
        assert!(!more);
    }

    #[test]
    fn reverse_scan_orders_sources_by_their_newest_timestamp_not_file_order() {
        let logs = TestLogs::new(&[
            ("chat", "", vec![ev(1, 1.0, "user", "deal old")]),
            ("thread", "t1", vec![ev(1, 9.0, "assistant", "deal newest")]),
            ("worker", "w1", vec![ev(1, 5.0, "assistant", "deal middle")]),
        ]);
        let (page, more) = logs.search("deal", None, 2);
        assert_eq!(ids(&page), [("thread".to_string(), 1), ("worker".to_string(), 1)]);
        assert!(more);
    }

    #[test]
    fn older_non_matching_lines_and_sources_keep_more_false() {
        let logs = TestLogs::new(&[
            (
                "chat",
                "",
                vec![
                    ev(1, 7.0, "user", "noise seven"),
                    ev(2, 8.0, "user", "noise eight"),
                    ev(3, 9.0, "user", "deal page one"),
                    ev(4, 10.0, "user", "deal page two"),
                ],
            ),
            ("worker", "w1", vec![ev(1, 5.0, "assistant", "older noise only")]),
        ]);
        let (page, more) = logs.search("deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 4), ("chat".to_string(), 3)]);
        assert!(!more, "older non-matching lines and sources are not more hits");

        let tool_only = TestLogs::new(&[(
            "chat",
            "",
            vec![ev(1, 1.0, "tool_result", "deal old tool"), ev(2, 2.0, "user", "deal newest")],
        )]);
        let (page, more) = tool_only.search("deal", None, 1);
        assert_eq!(ids(&page), [("chat".to_string(), 2)]);
        assert!(!more, "a tool_result below the floor is not a hit");
    }

    #[test]
    fn genuine_older_hits_set_more() {
        let logs =
            TestLogs::new(&[("chat", "", vec![ev(1, 1.0, "user", "deal old"), ev(2, 2.0, "user", "deal newest")])]);
        let (page, more) = logs.search("deal", None, 1);
        assert_eq!(ids(&page), [("chat".to_string(), 2)]);
        assert!(more);

        let older_source = TestLogs::new(&[
            ("chat", "", vec![ev(1, 2.0, "user", "deal newest")]),
            ("worker", "w1", vec![ev(1, 1.0, "assistant", "deal older source")]),
        ]);
        let (page, more) = older_source.search("deal", None, 1);
        assert_eq!(ids(&page), [("chat".to_string(), 1)]);
        assert!(more, "a genuine older source hit sets more");
    }

    #[test]
    fn non_matching_lines_below_floor_do_not_hide_older_hits() {
        let separated = TestLogs::new(&[(
            "chat",
            "",
            vec![
                ev(1, 1.0, "user", "deal oldest"),
                ev(2, 1.5, "user", "unrelated separator"),
                ev(3, 2.0, "user", "deal page"),
            ],
        )]);
        let (page, more) = separated.search("deal", None, 1);
        assert_eq!(ids(&page), [("chat".to_string(), 3)]);
        assert!(more, "a non-matching line below floor must not stop the scan");

        let older_source = TestLogs::new(&[
            ("chat", "", vec![ev(1, 5.0, "user", "deal page")]),
            ("worker", "w1", vec![ev(1, 1.0, "assistant", "deal older"), ev(2, 2.0, "user", "non-matching newest")]),
        ]);
        let (page, more) = older_source.search("deal", None, 1);
        assert_eq!(ids(&page), [("chat".to_string(), 1)]);
        assert!(more, "an older source's non-matching newest line must not hide its older hit");
    }

    #[test]
    fn nested_t_keys_do_not_trigger_premature_early_stop() {
        let logs = TestLogs::new(&[
            ("chat", "", vec![ev(1, 95.0, "user", "deal chat older"), ev(2, 110.0, "user", "deal chat newest")]),
            (
                "thread",
                "t1",
                vec![json!({"id": 1, "input": {"t": 0}, "t": 100.0, "type": "user", "text": "deal nested t"})],
            ),
        ]);
        let (page, more) = logs.search("deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 2), ("thread".to_string(), 1)]);
        assert!(more);
    }

    #[test]
    fn newest_hint_skips_stale_logs_without_opening_them() {
        let logs = TestLogs::new(&[
            (
                "chat",
                "",
                vec![
                    ev(1, 5.0, "user", "deal older in chat"),
                    ev(2, 10.0, "user", "deal page two"),
                    ev(3, 20.0, "user", "deal page one"),
                ],
            ),
            // If this stale source were opened, its t=50.0 event would surface ahead of chat.
            ("worker", "stale", vec![ev(99, 50.0, "assistant", "deal hidden in stale file")]),
        ]);
        let before_opens = TAIL_OPENS.load(std::sync::atomic::Ordering::Relaxed);
        let sources = vec![
            LogSource {
                kind: "chat",
                id: String::new(),
                name: String::new(),
                log: &logs.entries[0].2,
                newest_hint: Some(20.0),
            },
            LogSource {
                kind: "worker",
                id: "stale".into(),
                name: "stale".into(),
                log: &logs.entries[1].2,
                newest_hint: Some(1.0),
            },
        ];
        let (page, more) = search_logs(&sources, "deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 3), ("chat".to_string(), 2)]);
        assert!(more);
        assert_eq!(
            TAIL_OPENS.load(std::sync::atomic::Ordering::Relaxed),
            before_opens,
            "sources with newest_hint must not open files for tail timestamp probing"
        );
    }
}
