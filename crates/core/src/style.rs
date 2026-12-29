//! The user's writing style: style.md in seimei's state folder, the one place its rules live.
//! It rides on every message seimei and the shikigami get, and comes back every EVERY tool calls of a long turn, for the model only.

use std::path::Path;

use serde_json::{Value, json};

use crate::util::chars;

/// Past this it is cut.
pub const MAX: usize = 1000;
/// A long turn hears the style again this many tool calls in.
pub const EVERY: u64 = 10;

/// style.md as it is now; "" when missing or empty. Cached by mtime and size.
pub fn text(state: &Path) -> String {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{LazyLock, Mutex};
    type StyleCache = HashMap<PathBuf, (Option<(std::time::SystemTime, u64)>, String)>;
    static CACHE: LazyLock<Mutex<StyleCache>> = LazyLock::new(Default::default);
    let path = state.join("style.md");
    let sig = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((prev_sig, val)) = CACHE.lock().unwrap().get(&path)
        && *prev_sig == sig
    {
        return val.clone();
    }
    let raw = sig.and_then(|_| std::fs::read_to_string(&path).ok()).unwrap_or_default();
    let trimmed = raw.trim();
    let val = if trimmed.chars().count() > MAX {
        eprintln!("seimei: style.md is {} chars; only the first {MAX} are sent", trimmed.chars().count());
        chars(trimmed, MAX)
    } else {
        trimmed.to_string()
    };
    let mut cache = CACHE.lock().unwrap();
    if cache.len() >= 16 {
        cache.clear();
    }
    cache.insert(path, (sig, val.clone()));
    val
}

/// A message with the style after it.
pub fn with(text: &str, style: &str) -> String {
    if style.is_empty() { text.to_string() } else { format!("{text}\n\n[style]\n{style}") }
}

/// The PostToolUse output for the `calls`th tool call: the style on every EVERYth, else nothing.
pub fn reminder(calls: u64, state: &Path) -> Value {
    if calls == 0 || !calls.is_multiple_of(EVERY) {
        return json!({});
    }
    let style = text(state);
    if style.is_empty() {
        return json!({});
    }
    crate::workers::harness::after_tool_context(&format!("[style]\n{style}"))
}

/// True when `style` forbids em dashes (for example "no em dashes" or "no em dash").
pub fn forbids_em_dash(style: &str) -> bool {
    let low = style.to_ascii_lowercase();
    [
        "no em dash",
        "no em-dash",
        "zero em dash",
        "zero em-dash",
        "avoid em dash",
        "avoid em-dash",
        "never use em dash",
        "never use em-dash",
        "no unicode em dash",
    ]
    .iter()
    .any(|p| low.contains(p))
}

/// Fence delimiter (`fence_char`, `fence_len`) at the start of a line with up to 3 leading spaces.
fn fence_open(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let ch = *bytes.get(i)?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == ch {
        i += 1;
    }
    let len = i - start;
    if len < 3 {
        return None;
    }
    // CommonMark: backtick fence info strings cannot contain backticks.
    if ch == b'`' && bytes[i..].contains(&b'`') {
        return None;
    }
    Some((ch, len))
}

/// True when `line` closes an open fenced code block of `(fence_char, fence_len)`.
fn fence_close(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == fence_char {
        i += 1;
    }
    if i - start < fence_len {
        return false;
    }
    bytes[i..].iter().all(|b| *b == b' ' || *b == b'\t')
}

/// Finds the byte index just after a closing run of exactly `ticks` backticks starting at or after `from`.
fn find_inline_code_end(s: &str, from: usize, ticks: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == ticks {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Replaces Unicode em dashes outside fenced code blocks and inline code spans with ` - `, normalizing spacing.
pub fn replace_em_dashes(text: &str) -> String {
    if !text.contains('\u{2014}') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    let mut line_start = true;
    let mut i = 0;
    let len = text.len();
    while i < len {
        if line_start {
            let rest = &text[i..];
            let line_end = rest.find('\n').map(|p| i + p + 1).unwrap_or(len);
            let line = &text[i..line_end];
            if let Some((fc, fl)) = fence {
                out.push_str(line);
                if fence_close(line, fc, fl) {
                    fence = None;
                }
                i = line_end;
                line_start = true;
                continue;
            }
            if let Some(opened) = fence_open(line.trim_end_matches(['\r', '\n'])) {
                fence = Some(opened);
                out.push_str(line);
                i = line_end;
                line_start = true;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        if ch == '`' {
            let start = i;
            while i < len && text.as_bytes()[i] == b'`' {
                i += 1;
            }
            let ticks = i - start;
            if let Some(end) = find_inline_code_end(text, i, ticks) {
                let span = &text[start..end];
                out.push_str(span);
                line_start = span.ends_with('\n');
                i = end;
            } else {
                out.push_str(&text[start..i]);
                line_start = false;
            }
            continue;
        }
        if ch == '\u{2014}' {
            // Trim horizontal spaces before the em dash so spacing normalizes cleanly.
            while out.ends_with(' ') || out.ends_with('\t') {
                out.pop();
            }
            // Skip consecutive em dashes and horizontal spaces after them.
            i += ch.len_utf8();
            while i < len {
                let next = text[i..].chars().next().unwrap();
                if next == '\u{2014}' || next == ' ' || next == '\t' {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
            let at_start = out.is_empty() || out.ends_with('\n');
            let at_end = i >= len || matches!(text.as_bytes()[i], b'\n' | b'\r');
            match (at_start, at_end) {
                (true, true) => out.push('-'),
                (true, false) => out.push_str("- "),
                (false, true) => out.push_str(" -"),
                (false, false) => out.push_str(" - "),
            }
            line_start = false;
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
        line_start = ch == '\n';
    }
    out
}

/// Strips stray mid-line `chat:` prefixes leaked right after sentence punctuation (e.g. `!chat:text`) outside inline code.
fn strip_inline_chat_marker(line: &str) -> String {
    if !line.contains("chat:") {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let len = line.len();
    while i < len {
        let ch = line[i..].chars().next().unwrap();
        if ch == '`' {
            let start = i;
            while i < len && line.as_bytes()[i] == b'`' {
                i += 1;
            }
            let ticks = i - start;
            if let Some(end) = find_inline_code_end(line, i, ticks) {
                out.push_str(&line[start..end]);
                i = end;
            } else {
                out.push_str(&line[start..i]);
            }
            continue;
        }
        if line[i..].starts_with("chat:") && out.chars().last().is_some_and(|p| matches!(p, '!' | '.' | '?' | ')')) {
            i += "chat:".len();
            while i < len && matches!(line.as_bytes()[i], b' ' | b'\t') {
                i += 1;
            }
            if i < len && !matches!(line.as_bytes()[i], b'\n' | b'\r') {
                out.push('\n');
            }
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Strips stray `chat:` prefixes and standalone `trajectory:` marker lines outside fenced code blocks.
pub fn strip_stray_markers(text: &str) -> String {
    if !text.contains("chat:") && !text.contains("trajectory:") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for segment in text.split_inclusive('\n') {
        let (body, nl) = match segment.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (segment, ""),
        };
        let (body, cr) = match body.strip_suffix('\r') {
            Some(b) => (b, "\r"),
            None => (body, ""),
        };
        if let Some((fc, fl)) = fence {
            out.push_str(segment);
            if fence_close(segment, fc, fl) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = fence_open(body) {
            fence = Some(opened);
            out.push_str(segment);
            continue;
        }
        let lead = body.trim_start();
        if let Some(after) = lead.strip_prefix("chat:") {
            let clean = after.trim_start_matches([' ', '\t']);
            if clean.is_empty() {
                continue;
            }
            out.push_str(&strip_inline_chat_marker(clean));
            out.push_str(cr);
            out.push_str(nl);
            continue;
        }
        if lead == "trajectory:" {
            continue;
        }
        out.push_str(&strip_inline_chat_marker(body));
        out.push_str(cr);
        out.push_str(nl);
    }
    out
}

/// Applies server-side marker stripping and style guards (em-dash replacement when style forbids them).
pub fn guard_reply_with_style(text: &str, style: &str) -> String {
    let cleaned = strip_stray_markers(text);
    if forbids_em_dash(style) { replace_em_dashes(&cleaned) } else { cleaned }
}

/// Applies server-side marker stripping and style guards using `<state>/style.md`.
pub fn guard_reply(body: &str, state: &Path) -> String {
    let style = text(state);
    guard_reply_with_style(body, &style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tenth_call_hears_the_style() {
        let dir = std::env::temp_dir().join(format!("seimei-style-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(reminder(EVERY, &dir), json!({}), "no style.md, no reminder");
        std::fs::write(dir.join("style.md"), "  lowercase.\n").unwrap();
        assert_eq!(with("hi", &text(&dir)), "hi\n\n[style]\nlowercase.");
        assert_eq!(reminder(EVERY - 1, &dir), json!({}));
        let r = reminder(2 * EVERY, &dir);
        assert_eq!(r["hookSpecificOutput"]["additionalContext"], "[style]\nlowercase.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn em_dash_guard_normalizes_prose_and_preserves_code() {
        assert!(forbids_em_dash("- No em dashes anywhere."));
        assert!(forbids_em_dash("no em dash in replies"));
        assert!(!forbids_em_dash("- Be concise."));

        let style = "- No em dashes anywhere.";
        assert_eq!(guard_reply_with_style("alpha\u{2014}beta", style), "alpha - beta");
        assert_eq!(guard_reply_with_style("alpha \u{2014} beta", style), "alpha - beta");
        assert_eq!(guard_reply_with_style("alpha\u{2014} beta and \u{2014}gamma", style), "alpha - beta and - gamma");
        assert_eq!(guard_reply_with_style("a\u{2014}\u{2014}b", style), "a - b");

        // Inline code spans keep em dashes verbatim while surrounding prose is rewritten.
        assert_eq!(
            guard_reply_with_style("keep `a\u{2014}b` and ``c\u{2014}d`` but fix x\u{2014}y", style),
            "keep `a\u{2014}b` and ``c\u{2014}d`` but fix x - y"
        );

        // Fenced code blocks (backticks and tildes) keep em dashes verbatim.
        let fenced = "before\u{2014}one\n```rust\nlet s = \"keep\u{2014}me\";\n```\nafter\u{2014}two\n~~~\nkeep\u{2014}tilde\n~~~\nend\u{2014}three";
        let expected = "before - one\n```rust\nlet s = \"keep\u{2014}me\";\n```\nafter - two\n~~~\nkeep\u{2014}tilde\n~~~\nend - three";
        assert_eq!(guard_reply_with_style(fenced, style), expected);

        // Without the rule, em dashes pass through unchanged.
        assert_eq!(guard_reply_with_style("alpha\u{2014}beta", "- Be concise."), "alpha\u{2014}beta");
    }

    #[test]
    fn stray_chat_and_trajectory_markers_are_stripped_outside_code() {
        assert_eq!(strip_stray_markers("line one\nchat: line two"), "line one\nline two");
        assert_eq!(strip_stray_markers("chat:\nhello"), "hello");
        assert_eq!(strip_stray_markers("done!chat:merged and pushed"), "done!\nmerged and pushed");
        assert_eq!(strip_stray_markers("trajectory:\nhello"), "hello");
        // Lowercase prose starting with "trajectory: " stays intact.
        assert_eq!(strip_stray_markers("trajectory: looks clean and green"), "trajectory: looks clean and green");
        // Code fences preserve literal markers verbatim.
        let code = "```\nchat: keep\ntrajectory:\n```";
        assert_eq!(strip_stray_markers(code), code);
        // Inline code preserves !chat: verbatim.
        assert_eq!(strip_stray_markers("literal `!chat:keep` here"), "literal `!chat:keep` here");
    }
}
