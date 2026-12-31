//! Swarms: named groups of shikigami that share one goal and one message board.
//! A swarm's state lives in swarms.json next to workers.json; a member carries its swarm id in its worker record.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::events::EventLog;
use crate::util::{as_text, hex, now, random_bytes, save_json};
use crate::workers::Pool;

/// The hop budget a swarm gets unless create names one.
pub const DEFAULT_MAX_HOPS: u32 = 24;
/// No swarm may raise max_hops past this: a board two agents talk on must not loop forever.
pub const HARD_MAX_HOPS: u32 = 100;
/// The worker states in which a member counts as still working.
const BUSY: [&str; 3] = ["starting", "running", "asking"];

/// One shikigami in a swarm: its worker id and the name it answers to on the board.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SwarmMember {
    pub worker_id: String,
    pub name: String,
    pub role: String,
    pub workspace: String,
    pub branch: String,
}

/// One message on a swarm's board.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SwarmPost {
    pub id: u64,
    /// The roster name that wrote it, or "coordinator" (seimei or the user).
    pub from: String,
    pub text: String,
    pub mentions: Vec<String>,
    pub ts: f64,
}

/// A swarm as swarms.json keeps it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Swarm {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub cwd: String,
    /// running | paused | done | stopped
    pub status: String,
    pub members: Vec<SwarmMember>,
    pub board: Vec<SwarmPost>,
    pub hop_count: u32,
    pub max_hops: u32,
    pub created_at: f64,
    pub updated_at: f64,
    /// Owning project thread id; None for swarms created from Main.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_thread: Option<String>,
    /// Set when every member has ended and the coordinator was told; cleared by the next post or member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<f64>,
    /// Set when the hop budget ran out and the coordinator was told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capped_at: Option<f64>,
}

impl Swarm {
    /// The next board post id.
    fn next_post_id(&self) -> u64 {
        self.board.iter().map(|p| p.id).max().unwrap_or(0) + 1
    }
}

/// The `@name`, `@all` and `@coordinator` tokens a post carries, as roster names ("coordinator" for seimei).
/// A word that matches no roster name is no mention.
pub fn parse_mentions(text: &str, roster: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '@')) {
        let Some(name) = word.strip_prefix('@') else { continue };
        if name.is_empty() {
            continue;
        }
        let name = if name.eq_ignore_ascii_case("all") {
            "all".to_string()
        } else if name.eq_ignore_ascii_case("coordinator") {
            "coordinator".to_string()
        } else {
            match roster.iter().find(|n| n.eq_ignore_ascii_case(name)) {
                Some(n) => n.clone(),
                None => continue,
            }
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Every swarm, in swarms.json; the pool and the tools share one.
pub struct Swarms {
    path: PathBuf,
    events: Arc<EventLog>,
    list: Mutex<Vec<Swarm>>,
    /// The pool, for the live member states in a row; set by the wiring once both exist.
    pool: OnceLock<Weak<Pool>>,
}

impl Swarms {
    pub fn open(path: &Path, events: Arc<EventLog>) -> Arc<Swarms> {
        // read_state, like workers.json: a corrupt file is kept as swarms.json.bad, not silently dropped.
        let list = crate::util::read_state(path)
            .and_then(|v| serde_json::from_value::<Vec<Swarm>>(v).ok())
            .unwrap_or_default();
        Arc::new(Swarms { path: path.into(), events, list: Mutex::new(list), pool: OnceLock::new() })
    }

    pub fn set_pool(&self, pool: &Arc<Pool>) {
        let _ = self.pool.set(Arc::downgrade(pool));
    }

    fn pool(&self) -> Option<Arc<Pool>> {
        self.pool.get().and_then(Weak::upgrade)
    }

    fn save(&self) {
        save_json(&self.path, &*self.list.lock().unwrap());
    }

    pub fn all(&self) -> Vec<Swarm> {
        self.list.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<Swarm> {
        self.list.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }

    /// A swarm by id, or by title when the id matches nothing.
    pub fn find(&self, key: &str) -> Option<Swarm> {
        let list = self.list.lock().unwrap();
        list.iter().find(|s| s.id == key).or_else(|| list.iter().find(|s| s.title == key)).cloned()
    }

    fn emit_for(&self, owner: Option<&str>, ev: Value) {
        let log = self.pool().map(|p| p.events_for(owner)).unwrap_or_else(|| self.events.clone());
        let _ = log.add(ev);
    }

    pub fn create(&self, title: &str, goal: &str, cwd: &str, max_hops: Option<u32>) -> Result<Swarm, String> {
        self.create_for(title, goal, cwd, max_hops, None)
    }

    pub fn create_for(
        &self,
        title: &str,
        goal: &str,
        cwd: &str,
        max_hops: Option<u32>,
        owner_thread: Option<String>,
    ) -> Result<Swarm, String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("a swarm needs a title".into());
        }
        let max_hops = match max_hops {
            None => DEFAULT_MAX_HOPS,
            Some(n) if (1..=HARD_MAX_HOPS).contains(&n) => n,
            Some(_) => return Err(format!("max_hops must be between 1 and {HARD_MAX_HOPS}")),
        };
        let at = now();
        let swarm = Swarm {
            id: hex(&random_bytes(4)),
            title: title.into(),
            goal: goal.trim().into(),
            cwd: cwd.trim().into(),
            status: "running".into(),
            max_hops,
            created_at: at,
            updated_at: at,
            owner_thread,
            ..Swarm::default()
        };
        self.list.lock().unwrap().push(swarm.clone());
        self.save();
        self.emit_for(
            swarm.owner_thread.as_deref(),
            json!({"type": "swarm", "event": "created", "swarm": swarm.id, "title": swarm.title}),
        );
        self.changed();
        Ok(swarm)
    }

    /// Reassigns swarms owned by a deleted thread back to Main so future events still land cleanly.
    pub fn reassign_owner(&self, deleted_thread: &str) {
        let mut changed = false;
        {
            let mut list = self.list.lock().unwrap();
            for s in list.iter_mut() {
                if s.owner_thread.as_deref() == Some(deleted_thread) {
                    s.owner_thread = None;
                    changed = true;
                }
            }
        }
        if changed {
            self.save();
            self.changed();
        }
    }

    /// Adds a member; Err when the worker already sits in this swarm.
    /// A new member reopens a swarm that had settled: there is work again.
    pub fn add_member(&self, id: &str, member: SwarmMember) -> Result<Swarm, String> {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return Err("no such swarm".into()) };
        if s.members.iter().any(|m| m.worker_id == member.worker_id) {
            return Err(format!("{} is in this swarm already", member.name));
        }
        s.members.push(member);
        s.updated_at = now();
        s.settled_at = None;
        if s.status == "done" {
            s.status = "running".into();
        }
        let swarm = s.clone();
        drop(list);
        self.save();
        self.changed();
        Ok(swarm)
    }

    /// Appends a board post and moves the hop counter; Err when the swarm is paused, stopped or gone.
    /// A post on a settled (done) swarm is new work: it reopens the swarm.
    /// Ok((swarm, capped)) with capped true when this post spent the last hop.
    pub fn post(&self, id: &str, from: &str, text: &str, mentions: Vec<String>) -> Result<(Swarm, bool), String> {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return Err("no such swarm".into()) };
        if s.status == "paused" || s.status == "stopped" {
            return Err(format!("swarm \"{}\" is {}", s.title, s.status));
        }
        if s.status == "done" {
            s.status = "running".into();
            s.settled_at = None;
        }
        let post = SwarmPost { id: s.next_post_id(), from: from.into(), text: text.into(), mentions, ts: now() };
        s.board.push(post.clone());
        s.hop_count = s.hop_count.saturating_add(1);
        s.updated_at = post.ts;
        let capped = s.hop_count >= s.max_hops && s.capped_at.is_none();
        if capped {
            s.capped_at = Some(post.ts);
        }
        let swarm = s.clone();
        drop(list);
        self.save();
        self.emit_for(
            swarm.owner_thread.as_deref(),
            json!({"type": "swarm", "event": "post", "swarm": id, "post": post.id,
                "from": post.from, "text": post.text, "mentions": post.mentions, "hop": swarm.hop_count}),
        );
        self.changed();
        Ok((swarm, capped))
    }

    pub fn set_status(&self, id: &str, status: &str) -> Result<Swarm, String> {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return Err("no such swarm".into()) };
        s.status = status.into();
        s.updated_at = now();
        let swarm = s.clone();
        drop(list);
        self.save();
        self.emit_for(
            swarm.owner_thread.as_deref(),
            json!({"type": "swarm", "event": status, "swarm": id, "title": swarm.title}),
        );
        self.changed();
        Ok(swarm)
    }

    /// Resumes a paused swarm: running again, so board posts are taken. Err when it is not paused.
    pub fn resume(&self, id: &str) -> Result<Swarm, String> {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return Err("no such swarm".into()) };
        if s.status != "paused" {
            return Err(format!("swarm \"{}\" is {}", s.title, s.status));
        }
        s.status = "running".into();
        s.updated_at = now();
        let swarm = s.clone();
        drop(list);
        self.save();
        self.emit_for(
            swarm.owner_thread.as_deref(),
            json!({"type": "swarm", "event": "resumed", "swarm": id, "title": swarm.title}),
        );
        self.changed();
        Ok(swarm)
    }

    /// Removes a swarm from the file; its members' worker records keep their swarm id, now dangling.
    pub fn remove(&self, id: &str) -> Result<Swarm, String> {
        let mut list = self.list.lock().unwrap();
        let Some(i) = list.iter().position(|s| s.id == id) else { return Err("no such swarm".into()) };
        let swarm = list.remove(i);
        drop(list);
        self.save();
        self.emit_for(
            swarm.owner_thread.as_deref(),
            json!({"type": "swarm", "event": "closed", "swarm": id, "title": swarm.title}),
        );
        self.changed();
        Ok(swarm)
    }

    /// Marks the swarm settled (or clears the mark) and says whether the mark is new.
    pub fn mark_settled(&self, id: &str, at: Option<f64>) -> bool {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return false };
        let fresh = at.is_some() && s.settled_at.is_none();
        s.settled_at = at;
        if fresh {
            s.status = "done".into();
            s.updated_at = now();
        }
        let changed = fresh || at.is_none();
        drop(list);
        if changed {
            self.save();
            self.changed();
        }
        fresh
    }

    /// The list snapshot the pages get on every change.
    pub fn snapshot(&self, pool: &Pool) -> Value {
        let rows: Vec<Value> = self.all().iter().map(|s| row(s, pool)).collect();
        json!({"type": "swarms", "list": rows})
    }

    /// Flashes the list snapshot to the live pages; without a pool there is no roll-up yet.
    pub fn changed(&self) {
        if let Some(pool) = self.pool() {
            self.events.flash(self.snapshot(&pool));
        }
    }
}

/// A swarm as the pages and the status action see it: its state plus the live roll-up of its members.
pub fn row(s: &Swarm, pool: &Pool) -> Value {
    let members: Vec<Value> = s
        .members
        .iter()
        .map(|m| {
            let w = pool.get(&m.worker_id);
            let (state, summary) =
                w.map(|w| (w.state(), w.rec().summary)).unwrap_or_else(|| ("gone".into(), String::new()));
            json!({"worker_id": m.worker_id, "name": m.name, "role": m.role, "workspace": m.workspace,
                "branch": m.branch, "state": state, "summary": summary})
        })
        .collect();
    let (cost, tokens) = pool.swarm_cost(&s.members.iter().map(|m| m.worker_id.as_str()).collect::<Vec<_>>());
    let owner_thread_name = s.owner_thread.as_deref().and_then(|id| pool.thread_name(id));
    json!({"id": s.id, "title": s.title, "goal": s.goal, "cwd": s.cwd, "status": s.status,
        "members": members, "board": s.board, "hop_count": s.hop_count, "max_hops": s.max_hops,
        "created_at": s.created_at, "updated_at": s.updated_at,
        "settled_at": s.settled_at, "capped_at": s.capped_at, "cost_usd": cost, "tokens": tokens,
        "owner_thread": s.owner_thread, "owner_thread_name": owner_thread_name})
}

/// Whether every member has ended: no member is starting, running or asking.
pub fn all_ended(s: &Swarm, pool: &Pool) -> bool {
    !s.members.is_empty()
        && s.members.iter().all(|m| pool.get(&m.worker_id).map(|w| !BUSY.contains(&w.state().as_str())).unwrap_or(true))
}

/// Parses `@mentions` from `body` against `s`'s roster and merges any explicit `extra` names.
pub fn collect_mentions(s: &Swarm, body: &str, extra: Option<&[Value]>) -> Vec<String> {
    let roster: Vec<String> = s.members.iter().map(|m| m.name.clone()).collect();
    let mut mentions = parse_mentions(body, &roster);
    if let Some(extra) = extra {
        for m in extra.iter().map(as_text) {
            let m = m.trim().trim_start_matches('@').to_string();
            if !m.is_empty() && !mentions.contains(&m) {
                mentions.push(m);
            }
        }
    }
    mentions
}

/// Member names a list of mentions should wake (`@all` expands to every member; `"coordinator"` and `exclude` are skipped).
pub fn wake_targets(s: &Swarm, mentions: &[String], exclude: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for m in mentions {
        if m == "all" {
            names.extend(s.members.iter().map(|m| m.name.clone()));
        } else if m != "coordinator" {
            names.push(m.clone());
        }
    }
    if let Some(ex) = exclude {
        names.retain(|n| n != ex);
    }
    names.sort();
    names.dedup();
    names
}

/// Sends `note` to every idle member in `names` and returns the names that were woken.
pub async fn wake_idle(s: &Swarm, pool: &Pool, names: &[String], note: &str) -> Vec<String> {
    let mut woken: Vec<String> = vec![];
    for name in names {
        let Some(m) = s.members.iter().find(|m| &m.name == name) else { continue };
        let Some(w) = pool.get(&m.worker_id) else { continue };
        let state = w.state();
        if crate::workers::ACTIVE.contains(&state.as_str()) || state == "starting" {
            continue;
        }
        if w.send(note, None, vec![]).await.is_ok() {
            woken.push(name.clone());
        }
    }
    woken
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster() -> Vec<String> {
        vec!["scout-1".into(), "scout-2".into(), "fixer".into()]
    }

    #[test]
    fn mentions_pick_roster_names_all_and_coordinator() {
        assert_eq!(parse_mentions("hey @scout-1 and @fixer", &roster()), vec!["scout-1", "fixer"]);
        assert_eq!(parse_mentions("@all look at this", &roster()), vec!["all"]);
        assert_eq!(parse_mentions("@coordinator help", &roster()), vec!["coordinator"]);
        assert_eq!(parse_mentions("mail me @ home", &roster()), Vec::<String>::new());
        assert_eq!(parse_mentions("@nobody here", &roster()), Vec::<String>::new());
        assert_eq!(parse_mentions("@SCOUT-1 @scout-1", &roster()), vec!["scout-1"]);
        // A name that is only a prefix of a roster name is no mention: "@scout" matches no "scout-1".
        assert_eq!(parse_mentions("@scout", &roster()), Vec::<String>::new());
        assert_eq!(parse_mentions("@scout-1x", &roster()), Vec::<String>::new());
        assert_eq!(parse_mentions("@scout-1x hi @scout-1", &roster()), vec!["scout-1"]);
    }

    #[test]
    fn persistence_round_trip() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events.clone());
        let s = swarms.create("demo", "goal here", "/tmp", None).unwrap();
        assert_eq!(s.max_hops, DEFAULT_MAX_HOPS);
        swarms
            .add_member(
                &s.id,
                SwarmMember {
                    worker_id: "w1".into(),
                    name: "scout-1".into(),
                    role: "build".into(),
                    workspace: "worktree".into(),
                    branch: "swarm-x".into(),
                },
            )
            .unwrap();
        let (s2, capped) = swarms.post(&s.id, "scout-1", "hello @coordinator", vec!["coordinator".into()]).unwrap();
        assert!(!capped);
        assert_eq!(s2.hop_count, 1);
        assert_eq!(s2.board[0].id, 1);
        // A fresh open reads the same state back.
        let again = Swarms::open(&path, events);
        let back = again.get(&s.id).unwrap();
        assert_eq!(back.title, "demo");
        assert_eq!(back.members.len(), 1);
        assert_eq!(back.board.len(), 1);
        assert_eq!(back.board[0].mentions, vec!["coordinator".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_timeout_mins_field_is_ignored() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-legacy-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        let legacy = json!([{
            "id": "abc", "title": "demo", "goal": "g", "cwd": "/tmp", "status": "running",
            "max_hops": 24, "timeout_mins": 30, "created_at": 1.0, "updated_at": 1.0
        }]);
        std::fs::write(&path, legacy.to_string()).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events);
        let s = swarms.get("abc").expect("legacy swarm loads");
        assert_eq!(s.title, "demo");
        assert_eq!(s.max_hops, 24);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hop_cap_is_enforced_once() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events);
        let s = swarms.create("demo", "g", "/tmp", Some(2)).unwrap();
        assert!(swarms.create("bad", "g", "/tmp", Some(HARD_MAX_HOPS + 1)).is_err());
        let (_, capped) = swarms.post(&s.id, "coordinator", "one", vec![]).unwrap();
        assert!(!capped);
        let (_, capped) = swarms.post(&s.id, "coordinator", "two", vec![]).unwrap();
        assert!(capped);
        // The cap is reported once, not on every later post.
        let (_, capped) = swarms.post(&s.id, "coordinator", "three", vec![]).unwrap();
        assert!(!capped);
        assert_eq!(swarms.get(&s.id).unwrap().hop_count, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lifecycle_pause_stop_close() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events);
        let s = swarms.create("demo", "g", "/tmp", None).unwrap();
        swarms.set_status(&s.id, "paused").unwrap();
        // A paused swarm takes no posts.
        assert!(swarms.post(&s.id, "coordinator", "hi", vec![]).is_err());
        // resume only works from paused, and puts the swarm back to running.
        assert!(swarms.resume(&s.id).is_ok());
        assert_eq!(swarms.get(&s.id).unwrap().status, "running");
        assert!(swarms.resume(&s.id).is_err(), "a running swarm is not paused");
        assert!(swarms.post(&s.id, "coordinator", "hi", vec![]).is_ok());
        swarms.set_status(&s.id, "paused").unwrap();
        swarms.set_status(&s.id, "running").unwrap();
        assert!(swarms.post(&s.id, "coordinator", "hi", vec![]).is_ok());
        swarms.set_status(&s.id, "stopped").unwrap();
        assert!(swarms.post(&s.id, "coordinator", "hi", vec![]).is_err());
        let removed = swarms.remove(&s.id).unwrap();
        assert_eq!(removed.id, s.id);
        assert!(swarms.get(&s.id).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settled_mark_is_set_once() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events);
        let s = swarms.create("demo", "g", "/tmp", None).unwrap();
        assert!(swarms.mark_settled(&s.id, Some(now())));
        assert!(!swarms.mark_settled(&s.id, Some(now())));
        assert_eq!(swarms.get(&s.id).unwrap().status, "done");
        // A new post clears the mark so the next completion notifies again.
        swarms.set_status(&s.id, "running").unwrap();
        swarms.post(&s.id, "coordinator", "more work", vec![]).unwrap();
        swarms.mark_settled(&s.id, None);
        assert!(swarms.get(&s.id).unwrap().settled_at.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_kept_as_bad() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("swarms.json");
        std::fs::write(&path, b"{not json").unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&path, events);
        assert!(swarms.all().is_empty());
        // The corrupt bytes are backed up next to the file, like workers.json does.
        let mut bad = path.as_os_str().to_owned();
        bad.push(".bad");
        assert_eq!(std::fs::read(&bad).unwrap(), b"{not json");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
