//! Memory (docs/architecture.md): versions of notes.md and style.md from the state folder, kept in memory.json after each dispatcher turn and on a minute's tick.
//! A restore is a new version, so history only loses its oldest end; seimei reads and writes the files itself, with no link followed.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::events::EventLog;
use crate::util::{local_time, now, open_plain, write_file, write_json};

/// The files with a history, in the state folder.
pub const FILES: [&str; 2] = ["notes.md", "style.md"];
/// How many changes a file's history shows; one more is kept, for the oldest one's diff.
pub const HISTORY: usize = 200;
/// A change named after the user's message takes its first line, up to this many chars.
const SUBJECT: usize = 80;
/// A bigger file gets no versions, and the page does not show it.
const MAX_FILE: u64 = 1 << 20;
/// Lines shown around a change, as git does.
const CONTEXT: usize = 3;
/// Past this many line pairs a diff shows the changed middle as all removed, then all added.
const MAX_PAIRS: usize = 1 << 20;

/// A file as it was after a change.
#[derive(Serialize, Deserialize)]
struct Version {
    id: u64,
    t: f64,
    file: String,
    message: String,
    /// None: the file was gone.
    text: Option<String>,
    added: usize,
    removed: usize,
}

/// memory.json: every file's versions, oldest first.
#[derive(Serialize, Deserialize, Default)]
struct Store {
    versions: Vec<Version>,
}

pub struct Memory {
    state: PathBuf,
    /// One change at a time: a turn's, the tick's and a restore never interleave.
    store: Mutex<Store>,
    /// The newest user message a change was named after.
    named: AtomicI64,
}

/// A file as it is now.
enum Now {
    Text(String),
    Gone,
    /// A link, a folder, a FIFO, too big or not UTF-8: seimei leaves it alone.
    Odd,
}

impl Memory {
    /// The memory of this state folder, with what changed while seimei was off.
    pub fn open(state: &Path) -> Memory {
        let store = load(&state.join("memory.json"));
        let fresh = store.versions.is_empty();
        let m = Memory { state: state.into(), store: Mutex::new(store), named: AtomicI64::new(0) };
        m.commit(if fresh { "The files as they were" } else { "Changed while seimei was off" });
        m
    }

    fn current(&self, file: &str) -> Now {
        let f = match open_plain(&self.state.join(file)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Now::Gone,
            Err(_) => return Now::Odd,
        };
        let mut text = String::new();
        match f.take(MAX_FILE + 1).read_to_string(&mut text) {
            Ok(n) if n as u64 <= MAX_FILE => Now::Text(text),
            _ => Now::Odd,
        }
    }

    /// Keeps a version of each file that changed; the newest one's id, or None when nothing changed.
    pub fn commit(&self, message: &str) -> Option<u64> {
        let mut store = self.store.lock().unwrap();
        self.commit_held(&mut store, message)
    }

    fn commit_held(&self, store: &mut Store, message: &str) -> Option<u64> {
        let mut made = None;
        for file in FILES {
            let text = match self.current(file) {
                Now::Text(s) => Some(s),
                Now::Gone => None,
                Now::Odd => continue,
            };
            let last = store.versions.iter().rev().find(|v| v.file == file);
            if last.map_or(text.is_none(), |v| v.text == text) {
                continue;
            }
            let ops = ops(last.and_then(|v| v.text.as_deref()).unwrap_or(""), text.as_deref().unwrap_or(""));
            let count = |sign: char| ops.iter().filter(|o| o.0 == sign).count();
            let (added, removed) = (count('+'), count('-'));
            let id = store.versions.last().map_or(1, |v| v.id + 1);
            store.versions.push(Version {
                id,
                t: now(),
                file: file.into(),
                message: message.into(),
                text,
                added,
                removed,
            });
            made = Some(id);
        }
        made?;
        for file in FILES {
            let mut extra = store.versions.iter().filter(|v| v.file == file).count().saturating_sub(HISTORY + 1);
            store.versions.retain(|v| {
                let gone = extra > 0 && v.file == file;
                extra -= usize::from(gone);
                !gone
            });
        }
        if let Err(e) = write_json(&self.state.join("memory.json"), &*store) {
            eprintln!("seimei: memory: {e}");
        }
        made
    }

    /// A dispatcher turn ended: what it changed is named after the user's newest message, if it came since the last one named.
    pub fn after_turn(&self, events: &EventLog) -> Option<u64> {
        // A long turn logs many events after the message that started it.
        let said = events.before(None, 5000).into_iter().rev().find(|e| e["type"] == "user");
        let id = said.as_ref().and_then(|e| e["id"].as_i64()).unwrap_or(0);
        let text = said.as_ref().and_then(|e| e["text"].as_str()).unwrap_or("");
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let message = if id > self.named.load(Ordering::Relaxed) && !line.is_empty() {
            format!("After \"{}\"", crate::util::chars(line, SUBJECT))
        } else {
            "After a turn".into()
        };
        let made = self.commit(&message)?;
        self.named.fetch_max(id, Ordering::Relaxed);
        Some(made)
    }

    /// Each file as it is now (null when gone or not a plain text file), with when its last change was kept.
    pub fn files(&self) -> Vec<Value> {
        let store = self.store.lock().unwrap();
        (FILES.iter())
            .map(|f| {
                let text = match self.current(f) {
                    Now::Text(s) => Some(s),
                    Now::Gone | Now::Odd => None,
                };
                let t = store.versions.iter().rev().find(|v| v.file == *f).map(|v| v.t);
                json!({"file": f, "text": text, "t": t})
            })
            .collect()
    }

    /// The changes to a file, newest first: `{id, t, message, added, removed}`.
    pub fn log(&self, file: &str) -> Result<Vec<Value>, String> {
        let file = known(file)?;
        let store = self.store.lock().unwrap();
        Ok((store.versions.iter().rev().filter(|v| v.file == file).take(HISTORY))
            .map(|v| json!({"id": v.id, "t": v.t, "message": v.message, "added": v.added, "removed": v.removed}))
            .collect())
    }

    /// What a change did to a file, as unified diff hunks.
    pub fn diff(&self, id: u64, file: &str) -> Result<String, String> {
        let file = known(file)?;
        let store = self.store.lock().unwrap();
        let at = store.versions.iter().position(|v| v.id == id && v.file == file).ok_or("No such change")?;
        let before = store.versions[..at].iter().rev().find(|v| v.file == file).and_then(|v| v.text.as_deref());
        Ok(unified(before.unwrap_or(""), store.versions[at].text.as_deref().unwrap_or("")))
    }

    /// Puts a file back as it was after a change, as a new version (what changed since is kept first, so it stays in the history).
    /// Returns the new version's id and message, or None when the file is like that already.
    pub fn restore(&self, id: u64, file: &str) -> Result<Option<(u64, String)>, String> {
        let file = known(file)?;
        let mut store = self.store.lock().unwrap();
        let v = store.versions.iter().find(|v| v.id == id && v.file == file).ok_or("No such change")?;
        let (when, text) = (v.t, v.text.clone().ok_or_else(|| format!("{file} was not there then"))?);
        self.commit_held(&mut store, "Changed between turns");
        match self.current(file) {
            Now::Text(s) if s == text => return Ok(None),
            Now::Odd => return Err(format!("{file} is not a plain text file now, so seimei leaves it alone")),
            _ => {}
        }
        // A new file renamed into place: a link there is replaced, and what it pointed to stays as it was.
        write_file(&self.state.join(file), text.as_bytes()).map_err(|e| format!("{file}: {e}"))?;
        let message = format!("Restored {file} as of {}", local_time(when, "%b %-d, %H:%M"));
        Ok(self.commit_held(&mut store, &message).map(|id| (id, message)))
    }
}

/// memory.json as it was left; one that does not parse is kept as memory.json.bad and the history starts afresh.
fn load(path: &Path) -> Store {
    let mut bytes = vec![];
    if open_plain(path).and_then(|mut f| f.read_to_end(&mut bytes)).is_err() {
        return Store::default();
    }
    match serde_json::from_slice::<Store>(&bytes) {
        Ok(mut s) => {
            s.versions.retain(|v| FILES.contains(&v.file.as_str()));
            s
        }
        Err(e) => {
            eprintln!("seimei: {} does not parse ({e}); it is kept as memory.json.bad", path.display());
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            Store::default()
        }
    }
}

fn known(file: &str) -> Result<&'static str, String> {
    FILES.into_iter().find(|f| *f == file).ok_or_else(|| format!("{file} is not under memory"))
}

/// What changed from `a` to `b`, line by line: ' ' kept, '-' removed, '+' added; each line keeps its "\n".
fn ops<'a>(a: &'a str, b: &'a str) -> Vec<(char, &'a str)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split_inclusive('\n').collect(), b.split_inclusive('\n').collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<(char, &str)> = a[..head].iter().map(|l| (' ', *l)).collect();
    if x.len().saturating_mul(y.len()) > MAX_PAIRS {
        out.extend(x.iter().map(|l| ('-', *l)));
        out.extend(y.iter().map(|l| ('+', *l)));
    } else {
        // common[i * w + j]: the most lines x[i..] and y[j..] have in common, in order.
        let w = y.len() + 1;
        let mut common = vec![0u32; (x.len() + 1) * w];
        for i in (0..x.len()).rev() {
            for j in (0..y.len()).rev() {
                common[i * w + j] = if x[i] == y[j] {
                    common[(i + 1) * w + j + 1] + 1
                } else {
                    common[(i + 1) * w + j].max(common[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < x.len() || j < y.len() {
            if i < x.len() && j < y.len() && x[i] == y[j] {
                out.push((' ', x[i]));
                (i, j) = (i + 1, j + 1);
            } else if j == y.len() || (i < x.len() && common[(i + 1) * w + j] >= common[i * w + j + 1]) {
                out.push(('-', x[i]));
                i += 1;
            } else {
                out.push(('+', y[j]));
                j += 1;
            }
        }
    }
    out.extend(a[a.len() - tail..].iter().map(|l| (' ', *l)));
    out
}

/// The changes from `a` to `b` as git prints them: hunks with 3 lines around, and "\ No newline at end of file" after a last line without one.
fn unified(a: &str, b: &str) -> String {
    let ops = ops(a, b);
    let changed: Vec<usize> = (0..ops.len()).filter(|&k| ops[k].0 != ' ').collect();
    let mut out = String::new();
    let mut k = 0;
    while k < changed.len() {
        // Changes with at most twice the context between them share a hunk.
        let mut last = k;
        while last + 1 < changed.len() && changed[last + 1] - changed[last] <= 2 * CONTEXT + 1 {
            last += 1;
        }
        let (from, to) = (changed[k].saturating_sub(CONTEXT), (changed[last] + CONTEXT + 1).min(ops.len()));
        let side = |skip: char| {
            let start = ops[..from].iter().filter(|o| o.0 != skip).count();
            match ops[from..to].iter().filter(|o| o.0 != skip).count() {
                0 => format!("{start},0"),
                1 => format!("{}", start + 1),
                n => format!("{},{n}", start + 1),
            }
        };
        out += &format!("@@ -{} +{} @@\n", side('+'), side('-'));
        for (sign, line) in &ops[from..to] {
            out.push(*sign);
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
        k = last + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-memory-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn said(m: &Memory, file: &str) -> Vec<String> {
        (m.log(file).unwrap().iter()).map(|c| c["message"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn only_the_two_files_have_versions() {
        let dir = state("files");
        std::fs::write(dir.join("notes.md"), "- likes tea\n").unwrap();
        std::fs::write(dir.join("events.jsonl"), "{}\n").unwrap();
        let m = Memory::open(&dir);
        assert_eq!(said(&m, "notes.md"), ["The files as they were"]);
        assert!(said(&m, "style.md").is_empty(), "no style.md yet");
        assert_eq!(m.commit("nothing new"), None);
        std::fs::write(dir.join("style.md"), "short sentences\n").unwrap();
        assert!(m.commit("a style").is_some());
        std::fs::remove_file(dir.join("style.md")).unwrap();
        assert!(m.commit("gone").is_some(), "a removal is a change too");
        assert_eq!(said(&m, "style.md"), ["gone", "a style"]);
        drop(m);
        std::fs::write(dir.join("notes.md"), "- likes cats\n").unwrap();
        let m = Memory::open(&dir);
        assert_eq!(said(&m, "notes.md"), ["Changed while seimei was off", "The files as they were"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_diff_and_restore() {
        let dir = state("restore");
        std::fs::write(dir.join("notes.md"), "- likes tea\n").unwrap();
        let m = Memory::open(&dir);
        std::fs::write(dir.join("notes.md"), "- likes coffee\n").unwrap();
        let second = m.commit("After \"coffee now\"").unwrap();
        let log = m.log("notes.md").unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0]["id"], second);
        assert_eq!(log[0]["message"], "After \"coffee now\"");
        assert_eq!((log[0]["added"].as_u64(), log[0]["removed"].as_u64()), (Some(1), Some(1)));
        assert_eq!(m.diff(second, "notes.md").unwrap(), "@@ -1 +1 @@\n-- likes tea\n+- likes coffee\n");
        let first = log[1]["id"].as_u64().unwrap();
        assert_eq!(m.diff(first, "notes.md").unwrap(), "@@ -0,0 +1 @@\n+- likes tea\n");

        // Edited by hand since: that edit is kept in the history before the restore.
        std::fs::write(dir.join("notes.md"), "- likes water\n").unwrap();
        assert!(m.restore(first, "notes.md").unwrap().is_some());
        assert_eq!(std::fs::read_to_string(dir.join("notes.md")).unwrap(), "- likes tea\n");
        let said = said(&m, "notes.md");
        assert_eq!(said[1..], ["Changed between turns", "After \"coffee now\"", "The files as they were"]);
        assert!(said[0].starts_with("Restored notes.md as of "), "{said:?}");
        assert_eq!(m.restore(first, "notes.md").unwrap(), None, "already like that");

        // The history outlives seimei.
        drop(m);
        let m = Memory::open(&dir);
        assert_eq!(m.log("notes.md").unwrap().len(), 4, "nothing changed while it was off");
        assert_eq!(m.diff(second, "notes.md").unwrap(), "@@ -1 +1 @@\n-- likes tea\n+- likes coffee\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn links_are_never_followed() {
        let dir = state("links");
        let outside = dir.join("bashrc");
        std::fs::write(&outside, "export PATH=/bin\n").unwrap();
        std::fs::write(dir.join("notes.md"), "- likes tea\n").unwrap();
        let m = Memory::open(&dir);
        let first = m.log("notes.md").unwrap()[0]["id"].as_u64().unwrap();
        std::fs::write(dir.join("notes.md"), "- likes coffee\n").unwrap();
        m.commit("coffee").unwrap();

        std::fs::remove_file(dir.join("notes.md")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("notes.md")).unwrap();
        assert_eq!(m.commit("a link"), None, "a link is no version");
        assert_eq!(m.files()[0]["text"], Value::Null, "the page does not show what a link points to");
        assert!(m.restore(first, "notes.md").is_err(), "restore does not write through a link");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "export PATH=/bin\n");

        std::fs::remove_file(dir.join("notes.md")).unwrap();
        std::fs::hard_link(&outside, dir.join("notes.md")).unwrap();
        assert_eq!(m.files()[0]["text"], Value::Null, "nor a hard link's");
        assert!(m.restore(first, "notes.md").is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "export PATH=/bin\n");

        std::fs::remove_file(dir.join("notes.md")).unwrap();
        assert!(m.restore(first, "notes.md").unwrap().is_some());
        assert_eq!(std::fs::read_to_string(dir.join("notes.md")).unwrap(), "- likes tea\n");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "export PATH=/bin\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_files_and_ids_are_refused() {
        let dir = state("refuse");
        let m = Memory::open(&dir);
        assert!(m.log("auth.json").is_err());
        assert!(m.diff(1, "notes.md").is_err());
        assert!(m.restore(1, "notes.md").is_err());
        assert!(m.restore(1, "../notes.md").is_err());
        std::fs::write(dir.join("memory.json"), "{not json").unwrap();
        let m = Memory::open(&dir);
        assert!(m.log("notes.md").unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("memory.json.bad")).unwrap(), "{not json", "kept aside");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turn_is_named_after_the_newest_message() {
        let dir = state("turn");
        let m = Memory::open(&dir);
        let events = EventLog::open(&dir.join("events.jsonl")).unwrap();
        events.add(json!({"type": "user", "text": "\nremember I moved to Kyoto\nand more"}));
        std::fs::write(dir.join("notes.md"), "- lives in Kyoto\n").unwrap();
        m.after_turn(&events).unwrap();
        std::fs::write(dir.join("notes.md"), "- lives in Kyoto\n- has a cat\n").unwrap();
        m.after_turn(&events).unwrap();
        assert_eq!(said(&m, "notes.md"), ["After a turn", "After \"remember I moved to Kyoto\""]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_history_keeps_its_newest() {
        let dir = state("prune");
        let m = Memory::open(&dir);
        for n in 0..HISTORY + 5 {
            std::fs::write(dir.join("notes.md"), format!("{n}\n")).unwrap();
            m.commit(&format!("change {n}")).unwrap();
        }
        let log = m.log("notes.md").unwrap();
        assert_eq!(log.len(), HISTORY);
        assert_eq!(log[0]["message"], format!("change {}", HISTORY + 4));
        // The oldest shown still has the one before it to diff against.
        let oldest = log[HISTORY - 1]["id"].as_u64().unwrap();
        assert_eq!(m.diff(oldest, "notes.md").unwrap(), "@@ -1 +1 @@\n-4\n+5\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diffs_read_like_git() {
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n";
        let b = "1\n2\nthree\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n16\n17";
        let want = "@@ -1,6 +1,6 @@\n 1\n 2\n-3\n+three\n 4\n 5\n 6\n\
                    @@ -12,5 +12,5 @@\n 12\n 13\n 14\n-15\n 16\n+17\n\\ No newline at end of file\n";
        assert_eq!(unified(a, b), want);
        // Changes with 6 lines between share a hunk; with 7 they do not.
        assert_eq!(unified("a\n1\n2\n3\n4\n5\n6\nb\n", "A\n1\n2\n3\n4\n5\n6\nB\n").matches("@@").count(), 2);
        assert_eq!(unified("a\n1\n2\n3\n4\n5\n6\n7\nb\n", "A\n1\n2\n3\n4\n5\n6\n7\nB\n").matches("@@").count(), 4);
        assert_eq!(unified("gone\n", ""), "@@ -1 +0,0 @@\n-gone\n");
        assert_eq!(unified("same\n", "same\n"), "");
        assert_eq!(unified("a\nb\n", "a\nb"), "@@ -1,2 +1,2 @@\n a\n-b\n+b\n\\ No newline at end of file\n");
    }
}
