//! Swarms: named groups of shikigami that share one goal and one message board.
//! A swarm's state lives in swarms.json next to workers.json; a member carries its swarm id in its worker record.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::events::EventLog;
use crate::util::{JsonSaver, as_text, chars, hex, now, random_bytes};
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
    // Drop fenced code blocks line by line, then inline backtick spans, before scanning words.
    let mut plain = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let indent = body.bytes().take_while(|&b| b == b' ').count();
        let rest = if indent <= 3 { &body[indent..] } else { "" };
        let marker = rest.as_bytes().first().copied().filter(|c| *c == b'`' || *c == b'~');
        let run = marker.map_or(0, |c| rest.bytes().take_while(|&b| b == c).count());
        if let Some((ch, len)) = fence {
            if marker == Some(ch) && run >= len && rest[run..].trim().is_empty() {
                fence = None;
            }
            plain.push('\n');
            continue;
        }
        if let Some(ch) = marker
            && run >= 3
            && (ch != b'`' || !rest.as_bytes()[run..].contains(&b'`'))
        {
            fence = Some((ch, run));
            plain.push('\n');
            continue;
        }
        plain.push_str(line);
    }
    let bytes = plain.as_bytes();
    let mut scan = |segment: &str| {
        for word in segment.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '@')) {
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
    };
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let mut n = 1;
        while i + n < bytes.len() && bytes[i + n] == b'`' {
            n += 1;
        }
        let mut k = i + n;
        let mut close = None;
        while k < bytes.len() {
            if bytes[k] != b'`' {
                k += 1;
                continue;
            }
            let mut m = 1;
            while k + m < bytes.len() && bytes[k + m] == b'`' {
                m += 1;
            }
            if m == n {
                close = Some(k + m);
                break;
            }
            k += m;
        }
        if let Some(end) = close {
            scan(&plain[start..i]);
            start = end;
            i = end;
        } else {
            i += n;
        }
    }
    scan(&plain[start..]);
    out
}

/// Minimum interval between background cost refreshes triggered by swarm snapshots.
const COST_REFRESH_COOLDOWN: u64 = 10;

/// Every swarm, in swarms.json; the pool and the tools share one.
pub struct Swarms {
    me: Weak<Swarms>,
    path: PathBuf,
    saver: JsonSaver,
    /// Serializes snapshot-to-enqueue so an older list never overwrites a newer one.
    save_serial: Mutex<()>,
    events: Arc<EventLog>,
    list: Mutex<Vec<Swarm>>,
    /// The pool, for the live member states in a row; set by the wiring once both exist.
    pool: OnceLock<Weak<Pool>>,
    cost_refresh_at: AtomicU64,
    cost_refreshing: AtomicBool,
}

impl Swarms {
    pub fn open(path: &Path, events: Arc<EventLog>) -> Arc<Swarms> {
        // read_state, like workers.json: a corrupt file is kept as swarms.json.bad, not silently dropped.
        let list = crate::util::read_state(path)
            .and_then(|v| serde_json::from_value::<Vec<Swarm>>(v).ok())
            .unwrap_or_default();
        Arc::new_cyclic(|me| Swarms {
            me: me.clone(),
            path: path.into(),
            saver: JsonSaver::new(path),
            save_serial: Mutex::new(()),
            events,
            list: Mutex::new(list),
            pool: OnceLock::new(),
            cost_refresh_at: AtomicU64::new(0),
            cost_refreshing: AtomicBool::new(false),
        })
    }

    pub fn set_pool(&self, pool: &Arc<Pool>) {
        let _ = self.pool.set(Arc::downgrade(pool));
    }

    fn pool(&self) -> Option<Arc<Pool>> {
        self.pool.get().and_then(Weak::upgrade)
    }

    fn save(&self) {
        let _serial = self.save_serial.lock().unwrap();
        let list = self.list.lock().unwrap().clone();
        self.saver.save_owned(list);
    }

    /// Writes any debounced save now; small inline saves are already on disk.
    pub fn flush(&self) {
        let _ = &self.path;
        self.saver.flush();
    }

    pub fn all(&self) -> Vec<Swarm> {
        self.list.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<Swarm> {
        self.list.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }

    /// A swarm by id without its board: members, status and metadata only.
    pub fn get_meta(&self, id: &str) -> Option<Swarm> {
        let list = self.list.lock().unwrap();
        let s = list.iter().find(|s| s.id == id)?;
        Some(Swarm { board: vec![], ..s.clone() })
    }

    /// The title of a swarm by id, without cloning its board.
    pub fn title(&self, id: &str) -> Option<String> {
        self.list.lock().unwrap().iter().find(|s| s.id == id).map(|s| s.title.clone())
    }

    /// The status of a swarm by id, without cloning its board.
    pub fn status(&self, id: &str) -> Option<String> {
        self.list.lock().unwrap().iter().find(|s| s.id == id).map(|s| s.status.clone())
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

    /// Removes members by worker id in one save; used to roll back a failed batch.
    pub fn remove_members(&self, id: &str, worker_ids: &[String]) {
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return };
        let before = s.members.len();
        s.members.retain(|m| !worker_ids.contains(&m.worker_id));
        if s.members.len() == before {
            return;
        }
        s.updated_at = now();
        drop(list);
        self.save();
        self.changed();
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
        self.add_members(id, [member])
    }

    /// Adds members in one save; a duplicate worker rejects the whole batch unchanged.
    pub fn add_members(&self, id: &str, members: impl IntoIterator<Item = SwarmMember>) -> Result<Swarm, String> {
        let members: Vec<SwarmMember> = members.into_iter().collect();
        let mut list = self.list.lock().unwrap();
        let Some(s) = list.iter_mut().find(|s| s.id == id) else { return Err("no such swarm".into()) };
        let mut seen: std::collections::HashSet<String> =
            s.members.iter().map(|m| m.worker_id.clone()).filter(|w| !w.is_empty()).collect();
        for member in &members {
            if !member.worker_id.is_empty() && !seen.insert(member.worker_id.clone()) {
                return Err(format!("{} is in this swarm already", member.name));
            }
        }
        s.members.extend(members);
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
        let fresh = at.is_some() && s.settled_at.is_none() && s.status == "running";
        if fresh {
            s.settled_at = at;
            s.status = "done".into();
            s.updated_at = now();
        } else if at.is_none() {
            s.settled_at = None;
        }
        let changed = fresh || at.is_none();
        drop(list);
        if changed {
            self.save();
            self.changed();
        }
        fresh
    }

    /// Refresh cost on a blocking thread and flash swarms once fresh spend is loaded.
    fn refresh_cost_async(&self, pool: &Pool, unloaded: bool) {
        let Some(cost) = pool.cost.get().cloned() else { return };
        let now_s = now() as u64;
        let last = self.cost_refresh_at.load(Ordering::Relaxed);
        if !unloaded && last > 0 && now_s.saturating_sub(last) < COST_REFRESH_COOLDOWN {
            return;
        }
        if self.cost_refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        self.cost_refresh_at.store(now_s.max(1), Ordering::Relaxed);
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.cost_refreshing.store(false, Ordering::Release);
            return;
        };
        let me = self.me.clone();
        rt.spawn(async move {
            let changed = tokio::task::spawn_blocking(move || cost.refresh_changed()).await.unwrap_or(false);
            if let Some(swarms) = me.upgrade() {
                swarms.cost_refresh_at.store((now() as u64).max(1), Ordering::Relaxed);
                swarms.cost_refreshing.store(false, Ordering::Release);
                if (changed || unloaded) && swarms.events.has_subscribers() {
                    swarms.changed();
                }
            }
        });
    }

    /// The list snapshot the pages get on every change, with boards for all clients.
    pub fn snapshot(&self, pool: &Pool) -> Value {
        let swarms = self.all();
        let member_snaps: Vec<Vec<MemberSnap>> = swarms.iter().map(|s| snapshot_members(s, pool)).collect();
        let mut sids_seen: HashSet<&str> = HashSet::new();
        let mut sids: Vec<&str> = Vec::new();
        for group in &member_snaps {
            for snap in group {
                if !snap.session_id.is_empty() && sids_seen.insert(snap.session_id.as_str()) {
                    sids.push(snap.session_id.as_str());
                }
            }
        }
        let spend = if sids.is_empty() {
            Some(HashMap::new())
        } else {
            pool.cost.get().and_then(|c| c.try_sessions_for(&sids))
        };
        if !sids.is_empty() {
            self.refresh_cost_async(pool, spend.is_none());
        }
        let rows: Vec<Value> = swarms
            .iter()
            .zip(member_snaps.iter())
            .map(|(s, snaps)| row_with_snaps(s, snaps, pool, spend.as_ref(), true))
            .collect();
        json!({"type": "swarms", "list": rows})
    }

    /// Flashes the list snapshot to the live pages; without a pool there is no roll-up yet.
    pub fn changed(&self) {
        if !self.events.has_subscribers() {
            return;
        }
        if let Some(pool) = self.pool() {
            self.events.flash(self.snapshot(&pool));
        }
    }

    /// Whether a running swarm owned by `owner` still has a member working.
    pub fn active_members_for(&self, owner: Option<&str>, pool: &Pool) -> bool {
        self.list.lock().unwrap().iter().any(|s| {
            s.owner_thread.as_deref() == owner
                && s.status == "running"
                && s.members.iter().any(|m| {
                    pool.get(&m.worker_id).is_some_and(|w| {
                        let st = w.state();
                        crate::workers::ACTIVE.contains(&st.as_str()) || st == "starting"
                    })
                })
        })
    }
}

/// One-pass worker snapshot for a swarm member so `Record` is cloned once per member.
struct MemberSnap {
    state: String,
    summary: String,
    session_id: String,
}

fn snapshot_members(s: &Swarm, pool: &Pool) -> Vec<MemberSnap> {
    s.members
        .iter()
        .map(|m| {
            pool.get(&m.worker_id)
                .map(|w| {
                    let rec = w.rec();
                    MemberSnap { state: rec.state, summary: rec.summary, session_id: rec.session_id }
                })
                .unwrap_or_else(|| MemberSnap {
                    state: "gone".into(),
                    summary: String::new(),
                    session_id: String::new(),
                })
        })
        .collect()
}

/// A swarm as the pages and the status action see it: its state plus the live roll-up of its members.
pub fn row(s: &Swarm, pool: &Pool) -> Value {
    row_single(s, pool, true)
}

/// A swarm row without its board, for list snapshots and status summaries.
pub fn row_summary(s: &Swarm, pool: &Pool) -> Value {
    row_single(s, pool, false)
}

fn row_single(s: &Swarm, pool: &Pool, board: bool) -> Value {
    let snaps = snapshot_members(s, pool);
    let sids: Vec<&str> = snaps.iter().map(|m| m.session_id.as_str()).filter(|sid| !sid.is_empty()).collect();
    let spend = if sids.is_empty() {
        Some(HashMap::new())
    } else {
        let got = pool.cost.get().and_then(|c| c.try_sessions_for(&sids));
        if got.is_none() {
            pool.refresh_cost_async();
        }
        got
    };
    row_with_snaps(s, &snaps, pool, spend.as_ref(), board)
}

fn row_with_snaps(
    s: &Swarm,
    snaps: &[MemberSnap],
    pool: &Pool,
    spend: Option<&HashMap<String, crate::cost::Spend>>,
    board: bool,
) -> Value {
    let members: Vec<Value> = s
        .members
        .iter()
        .zip(snaps.iter())
        .map(|(m, snap)| {
            json!({"worker_id": m.worker_id, "name": m.name, "role": m.role, "workspace": m.workspace,
                "branch": m.branch, "state": snap.state, "summary": snap.summary})
        })
        .collect();
    let (cost, tokens) = match spend {
        Some(spend) => {
            let (mut usd, mut tokens) = (0.0, 0u64);
            for snap in snaps {
                if let Some(sp) = spend.get(&snap.session_id) {
                    usd += sp.usd;
                    tokens += sp.input + sp.output + sp.cache_read + sp.cache_write;
                }
            }
            (usd, tokens)
        }
        None => (0.0, 0),
    };
    let owner_thread_name = s.owner_thread.as_deref().and_then(|id| pool.thread_name(id));
    let mut out = json!({"id": s.id, "title": s.title, "goal": s.goal, "cwd": s.cwd, "status": s.status,
        "members": members, "hop_count": s.hop_count, "max_hops": s.max_hops, "post_count": s.board.len(),
        "created_at": s.created_at, "updated_at": s.updated_at,
        "settled_at": s.settled_at, "capped_at": s.capped_at, "cost_usd": cost, "tokens": tokens,
        "owner_thread": s.owner_thread, "owner_thread_name": owner_thread_name});
    if board {
        out["board"] = json!(s.board);
    }
    out
}

/// Whether every member has ended: no member is starting, running or asking.
pub fn all_ended(s: &Swarm, pool: &Pool) -> bool {
    !s.members.is_empty()
        && s.members.iter().all(|m| pool.get(&m.worker_id).map(|w| !BUSY.contains(&w.state().as_str())).unwrap_or(true))
}

/// Board posts after `since`, bounded by `limit` (0 for all) and `max_chars`, newest kept; returns (posts, truncated).
pub fn board_page(s: &Swarm, since: u64, limit: usize, max_chars: usize) -> (Vec<Value>, bool) {
    let all: Vec<&SwarmPost> = s.board.iter().filter(|p| p.id > since).collect();
    let total = all.len();
    let mut picked: Vec<(&SwarmPost, String)> = vec![];
    let mut used = 0usize;
    let mut text_clipped = false;
    for p in all.iter().rev() {
        if limit > 0 && picked.len() >= limit {
            break;
        }
        let clipped = max_chars > 0 && p.text.chars().count() > max_chars;
        let text = if clipped {
            text_clipped = true;
            chars(&p.text, max_chars)
        } else {
            p.text.clone()
        };
        let size = text.chars().count() + p.from.chars().count() + 96;
        if !picked.is_empty() && max_chars > 0 && used + size > max_chars {
            break;
        }
        used += size;
        picked.push((p, text));
    }
    picked.reverse();
    let truncated = picked.len() < total || text_clipped;
    let posts = picked
        .into_iter()
        .map(|(p, text)| json!({"id": p.id, "from": p.from, "text": text, "mentions": p.mentions, "ts": p.ts}))
        .collect();
    (posts, truncated)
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
    use futures_util::stream::{self, StreamExt};
    let jobs: Vec<(usize, String, Arc<crate::workers::Worker>)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, name)| {
            let m = s.members.iter().find(|m| &m.name == name)?;
            let w = pool.get(&m.worker_id)?;
            let state = w.state();
            if crate::workers::ACTIVE.contains(&state.as_str()) || state == "starting" {
                return None;
            }
            Some((i, name.clone(), w))
        })
        .collect();
    let mut results: Vec<(usize, Option<String>)> = stream::iter(jobs)
        .map(|(i, name, w)| {
            let note = note.to_string();
            async move { (i, w.send(&note, None, vec![]).await.ok().map(|()| name)) }
        })
        .buffer_unordered(6)
        .collect()
        .await;
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().filter_map(|(_, name)| name).collect()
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
    fn mentions_skip_inline_code_spans_and_fenced_blocks() {
        assert_eq!(parse_mentions("ping `@all` not @fixer", &roster()), vec!["fixer"]);
        assert_eq!(parse_mentions("use `` `@all` `` then @scout-2", &roster()), vec!["scout-2"]);
        assert_eq!(parse_mentions("```\n@all @scout-1\n```\n@fixer", &roster()), vec!["fixer"]);
        assert_eq!(parse_mentions("~~~\n@all\n~~~\n@scout-1", &roster()), vec!["scout-1"]);
        assert_eq!(parse_mentions("```rust\n@all\n```\n@coordinator", &roster()), vec!["coordinator"]);
        assert_eq!(parse_mentions("```@all``` @fixer", &roster()), vec!["fixer"]);
        // An unmatched backtick is literal text, so later mentions still count.
        assert_eq!(parse_mentions("`broken @fixer", &roster()), vec!["fixer"]);
    }

    #[test]
    fn title_lookup_snapshot_keeps_board_and_summary_omits_it() {
        let dir = std::env::temp_dir().join(format!("seimei-swarm-snap-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&dir.join("swarms.json"), events.clone());
        let s = swarms.create("demo", "goal", "/tmp", None).unwrap();
        swarms.post(&s.id, "coordinator", "hello", vec![]).unwrap();
        assert_eq!(swarms.title(&s.id).as_deref(), Some("demo"));
        let board = Arc::new(Mutex::new(crate::tasks::Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(crate::usage::Usage::new(&dir, None));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let audit = Arc::new(crate::audit::Audit::new(&dir));
        let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), &dir, &[]));
        let parts = crate::workers::Parts { events, board, usage, approvals, audit, terminal: String::new(), plugins };
        let pool = Pool::new(&dir, "default", "test", parts).unwrap();
        let snap = swarms.snapshot(&pool);
        let snap_row = &snap["list"][0];
        assert_eq!(snap_row["board"].as_array().unwrap().len(), 1, "snapshot keeps boards for clients");
        assert_eq!(snap_row["post_count"], json!(1));
        assert_eq!(snap_row["title"], json!("demo"));
        let current = swarms.get(&s.id).unwrap();
        let summary = row_summary(&current, &pool);
        assert!(summary.get("board").is_none(), "status summary omits the board: {summary}");
        assert_eq!(summary["post_count"], json!(1));
        let detail = row(&current, &pool);
        assert_eq!(detail["board"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn board_page_marks_text_clipping_as_truncated() {
        let s = Swarm {
            board: vec![SwarmPost { id: 1, from: "scout".into(), text: "x".repeat(100), ..Default::default() }],
            ..Default::default()
        };
        let (posts, truncated) = board_page(&s, 0, 10, 10);
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0]["text"].as_str().unwrap().chars().count(), 10);
        assert!(truncated);
        let (_, clean) = board_page(&s, 0, 10, 1000);
        assert!(!clean);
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

    #[tokio::test]
    async fn snapshot_never_blocks_on_unloaded_cost_and_flashes_after_async_refresh() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("seimei-swarm-cost-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let swarms = Swarms::open(&dir.join("swarms.json"), events.clone());
        let board = Arc::new(Mutex::new(crate::tasks::Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(crate::usage::Usage::new(&dir, None));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let audit = Arc::new(crate::audit::Audit::new(&dir));
        let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), &dir, &[]));
        let parts = crate::workers::Parts {
            events: events.clone(),
            board,
            usage,
            approvals,
            audit,
            terminal: String::new(),
            plugins,
        };
        // Seed a worker record with a known session_id in workers.json before opening Pool.
        std::fs::write(
            dir.join("workers.json"),
            json!([{
                "id": "w1",
                "name": "scout-1",
                "task": "audit",
                "cwd": "/tmp",
                "model": "opus",
                "session_id": "sess-1",
                "started": true,
                "state": "done",
                "created": 100.0,
                "updated": 100.0,
                "summary": "audited"
            }])
            .to_string(),
        )
        .unwrap();
        let pool = Pool::new(&dir, "default", "test", parts).unwrap();
        swarms.set_pool(&pool);

        let model = crate::cost::PRICES[0].0;
        let ts = chrono::Utc::now().to_rfc3339();
        let mut f = std::fs::File::create(projects.join("sess-1.jsonl")).unwrap();
        writeln!(
            f,
            "{}",
            json!({
                "timestamp": ts,
                "sessionId": "sess-1",
                "message": {
                    "id": "m-1",
                    "model": model,
                    "usage": {"input_tokens": 1000, "output_tokens": 250}
                }
            })
        )
        .unwrap();
        drop(f);
        let cost = Arc::new(crate::cost::Cost::with_cache(&projects, dir.join("cost-cache.json")));
        let _ = pool.cost.set(cost);

        let s = swarms.create("demo", "goal", "/tmp", None).unwrap();
        swarms
            .add_member(
                &s.id,
                SwarmMember {
                    worker_id: "w1".into(),
                    name: "scout-1".into(),
                    role: "audit".into(),
                    workspace: "inherit".into(),
                    branch: String::new(),
                },
            )
            .unwrap();

        let mut sub = events.subscribe_client();
        let snap = swarms.snapshot(&pool);
        assert_eq!(snap["list"][0]["tokens"], json!(0), "unloaded cost returns immediately without blocking");

        // Async refresh completes on spawn_blocking and flashes updated swarms snapshot to subscribers.
        let mut flashed_tokens = 0u64;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_millis(200), sub.recv()).await else {
                continue;
            };
            if ev["type"] == "swarms"
                && let Some(tok) = ev["list"][0]["tokens"].as_u64()
                && tok > 0
            {
                flashed_tokens = tok;
                break;
            }
        }
        assert_eq!(flashed_tokens, 1250, "background cost refresh should flash updated tokens");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
