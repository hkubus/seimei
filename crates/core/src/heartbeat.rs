//! The heartbeat: every 30 minutes seimei looks, in Rust and with no model, for trouble that nothing else reports.
//! A finding seen at two looks in a row reaches the dispatcher once, and again only after it went away and came back.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, json};

use crate::util::{chars, now, read_state, save_json, sha256_hex};
use crate::workers::{Pool, Record};

pub const EVERY: f64 = 1800.0;
/// How long a finding must have been seen before it is told, so a passing state is no finding.
const HOLD: f64 = EVERY - 120.0;
/// Pushes to a device that failed this many times in a row.
const PUSH_FAILS: u32 = 3;
/// Less free space than this on the state folder's disk.
const DISK_LOW: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub key: String,
    pub text: String,
    /// It wakes the dispatcher; the rest wait for its next turn.
    pub urgent: bool,
}

fn finding(key: String, text: String, urgent: bool) -> Finding {
    Finding { key, text, urgent }
}

/// heartbeat.json: when it last looked, and each finding by key with when it was first seen and whether it was told.
pub struct Heartbeat {
    path: PathBuf,
}

impl Heartbeat {
    pub fn new(path: &Path) -> Heartbeat {
        Heartbeat { path: path.into() }
    }

    /// When the next look is due.
    pub fn due(&self) -> f64 {
        read_state(&self.path).and_then(|s| s["last"].as_f64()).map_or(0.0, |l| l + EVERY)
    }

    /// One look at `at` with what it found: the findings to tell now. What is gone is forgotten.
    pub fn beat(&self, at: f64, found: Vec<Finding>) -> Vec<Finding> {
        let old = read_state(&self.path).unwrap_or_default();
        let (mut seen, mut tell) = (Map::new(), vec![]);
        for f in found {
            let was = &old["seen"][&f.key];
            let since = was["since"].as_f64().unwrap_or(at);
            let told = was["told"].as_bool().unwrap_or(false);
            let now_told = told || at - since >= HOLD;
            seen.insert(f.key.clone(), json!({"since": since, "told": now_told}));
            if now_told && !told {
                tell.push(f);
            }
        }
        save_json(&self.path, &json!({"last": at, "seen": seen}));
        tell
    }

    /// Looks every 30 minutes, the first a minute after the start, and tells the dispatcher what is new.
    pub async fn run(self, pool: Arc<Pool>, state: PathBuf) {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            let at = now();
            if self.due() <= at {
                for f in self.beat(at, gather(&pool, &state)) {
                    pool.notify(&format!("heartbeat: {}", f.text), f.urgent, Some(&format!("heartbeat:{}", f.key)));
                }
            }
            tokio::time::sleep(Duration::from_secs_f64((self.due() - now()).clamp(60.0, EVERY))).await;
        }
    }
}

/// What is wrong now, from the live parts.
fn gather(pool: &Pool, state: &Path) -> Vec<Finding> {
    let recs: Vec<Record> = pool.all().iter().filter(|w| !w.is_thread()).map(|w| w.rec()).collect();
    let mut out = waiting(&recs);
    if let Some(push) = pool.push.get() {
        out.extend(pushes(&push.failing()));
    }
    out.extend(plugins(&pool.plugins.failed));
    out.extend(free_bytes(state).and_then(disk));
    out
}

/// Shikigami that wait on the user, for a question or a permission card: the dispatcher may answer or ping again.
pub fn waiting(recs: &[Record]) -> Vec<Finding> {
    let what = |r: &Record| match (&r.card, &r.question) {
        (Some(card), _) => Some(format!("a permission card: {card}")),
        (None, Some(q)) if r.state == "asking" => Some(format!("an answer: {q}")),
        _ => None,
    };
    let found = |r: &Record| {
        let w = what(r)?;
        let key = format!("waits:{}:{}", r.id, &sha256_hex(w.as_bytes())[..12]);
        Some(finding(key, format!("shikigami {} has waited half an hour or more for {}", r.name, chars(&w, 300)), true))
    };
    recs.iter().filter_map(found).collect()
}

/// Devices whose pushes keep failing: the user may miss pings there.
pub fn pushes(failing: &[(String, String, u32)]) -> Vec<Finding> {
    let found = |(dev, name, n): &(String, String, u32)| {
        let text = format!("the last {n} pushes to {name} failed, so the user may miss pings there");
        (*n >= PUSH_FAILS).then(|| finding(format!("push:{dev}"), text, false))
    };
    failing.iter().filter_map(found).collect()
}

/// Plugins enabled in config that could not load.
pub fn plugins(failed: &[(String, String)]) -> Vec<Finding> {
    let found = |(name, e): &(String, String)| {
        finding(format!("plugin:{name}"), format!("the {name} plugin did not load: {}", chars(e, 300)), false)
    };
    failed.iter().map(found).collect()
}

/// The state folder's disk nearly full: seimei cannot save its chat and rules once it is.
pub fn disk(free: u64) -> Option<Finding> {
    let text = format!(
        "the disk with seimei's state folder has {} MB free; when it fills, seimei stops saving the chat and its rules",
        free >> 20
    );
    (free < DISK_LOW).then(|| finding("disk".into(), text, true))
}

fn free_bytes(path: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(key: &str) -> Finding {
        finding(key.into(), format!("{key} is wrong"), false)
    }

    #[test]
    fn a_finding_is_told_once_at_the_second_look_and_again_after_it_came_back() {
        let path = std::env::temp_dir().join(format!("seimei-heartbeat-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let h = Heartbeat::new(&path);
        assert_eq!(h.due(), 0.0);
        assert!(h.beat(1000.0, vec![f("disk")]).is_empty());
        assert_eq!(h.due(), 1000.0 + EVERY);
        // Gone at the next look before it was told: no finding.
        assert!(h.beat(1000.0 + EVERY, vec![]).is_empty());
        assert!(h.beat(1000.0 + 2.0 * EVERY, vec![f("disk"), f("push:a")]).is_empty());
        assert_eq!(h.beat(1000.0 + 3.0 * EVERY, vec![f("disk"), f("push:a")]), vec![f("disk"), f("push:a")]);
        assert!(h.beat(1000.0 + 4.0 * EVERY, vec![f("disk")]).is_empty());
        // push:a went away, so it is told again once it is back for long enough.
        assert!(h.beat(1000.0 + 5.0 * EVERY, vec![f("disk"), f("push:a")]).is_empty());
        assert_eq!(h.beat(1000.0 + 6.0 * EVERY, vec![f("push:a")]), vec![f("push:a")]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn what_it_looks_for() {
        let rec = |id: &str, state: &str, question: Option<&str>, card: Option<&str>| Record {
            id: id.into(),
            name: format!("{id}-name"),
            state: state.into(),
            question: question.map(String::from),
            card: card.map(String::from),
            ..Default::default()
        };
        let recs = [
            rec("a", "asking", Some("which branch?"), None),
            rec("b", "running", Some("an old question"), None),
            rec("c", "running", None, Some("run cargo publish")),
            rec("d", "done", None, None),
        ];
        let w = waiting(&recs);
        assert_eq!(w.len(), 2);
        assert!(w[0].key.starts_with("waits:a:") && w[0].urgent);
        assert_eq!(w[0].text, "shikigami a-name has waited half an hour or more for an answer: which branch?");
        assert_eq!(
            w[1].text,
            "shikigami c-name has waited half an hour or more for a permission card: run cargo publish"
        );
        // Another question is another finding.
        assert_ne!(w[0].key, waiting(&[rec("a", "asking", Some("which file?"), None)])[0].key);

        let p = pushes(&[("d1".into(), "Pixel".into(), 3), ("b:x".into(), "a browser".into(), 2)]);
        assert_eq!(
            p,
            vec![finding(
                "push:d1".into(),
                "the last 3 pushes to Pixel failed, so the user may miss pings there".into(),
                false
            )]
        );
        assert_eq!(plugins(&[("music".into(), "no mpd".into())])[0].text, "the music plugin did not load: no mpd");
        assert!(disk(2 << 30).is_none());
        assert!(disk(300 << 20).unwrap().text.starts_with("the disk with seimei's state folder has 300 MB free"));
        assert!(free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
    }
}
