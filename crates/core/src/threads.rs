//! Per-project persistent threads: first-class parallel chats backed by the shared `Dispatcher` engine.
//!
//! Each thread stores metadata in `threads.json`, its event log in `threads/<id>.jsonl`, and its session state
//! and durable notes in `threads/<id>/`. Threads connect on demand and disconnect after an idle spell while keeping
//! their resumable harness session.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::approvals::Approvals;
use crate::audit::Audit;
use crate::cost::Cost;
use crate::dispatcher::{self, Dispatcher, ThreadScope};
use crate::events::{CACHE, EventLog};
use crate::paths::{expand, home};
use crate::permissions::MODES;
use crate::push::Push;
use crate::sessions::Own;
use crate::tasks::Board;
use crate::tools::Tools;
use crate::transcripts::brief;
use crate::usage::{SessionMeta, Usage};
use crate::util::{JsonSaver, as_text, chars, hex, now, random_bytes, read_state, save_json};
use crate::workers::{EFFORTS, MODELS, Pool, first_line, harness};

/// Maximum live connected project threads kept warm at once; oldest idle threads park first.
pub const WARM_CAP: usize = 4;
/// Maximum transcript length returned by `ThreadManager::transcript`, newest kept.
const TRANSCRIPT_MAX: usize = 20_000;
/// Maximum length of per-thread custom prompt instructions or lead goal.
const INSTRUCTIONS_MAX: usize = 4000;
/// Maximum length of a thread icon key or emoji, counted in Unicode scalar values.
const ICON_MAX: usize = 32;
/// Hard ceiling for a project-lead thread's concurrent worker budget.
pub const MAX_WORKER_BUDGET: u32 = 12;

fn is_false(b: &bool) -> bool {
    !*b
}

/// Persisted metadata for one project thread in `threads.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadMeta {
    pub id: String,
    pub name: String,
    pub project: String,
    pub cwd: String,
    pub harness: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Optional project-lead goal set when Main spawns or assigns a lead thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Optional per-thread concurrent shikigami budget (bounded by global daemon caps).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_budget: Option<u32>,
    /// "main" when Main spawned this thread as a project lead; None when created by the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<String>,
    /// Optional icon key or short emoji for the thread's row; None renders the default folder icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub archived: bool,
    pub created: f64,
    pub updated: f64,
    pub seen: i64,
    pub summary: String,
}

/// Defaults inherited from Main's dispatcher config when a new thread leaves fields unset.
#[derive(Clone, Debug)]
pub struct ThreadDefaults {
    pub about: String,
    pub cwd: PathBuf,
    pub harness: String,
    pub model: String,
    pub explicit_model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub compact_window: i64,
}

impl ThreadDefaults {
    pub fn from_dispatcher(cfg: &dispatcher::Config) -> Self {
        Self {
            about: cfg.about.clone(),
            cwd: cfg.cwd.clone(),
            harness: cfg.harness.clone(),
            model: cfg.model.clone(),
            explicit_model: cfg.explicit_model.clone(),
            effort: cfg.effort.clone(),
            mode: cfg.mode.clone(),
            compact_window: cfg.compact_window,
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "cwd": self.cwd.display().to_string(),
            "harness": self.harness,
            "model": self.explicit_model.as_deref().unwrap_or(&self.model),
            "effort": self.effort,
            "mode": self.mode,
        })
    }
}

/// Parameters for creating a new project thread.
#[derive(Clone, Debug, Default)]
pub struct CreateThread {
    pub name: String,
    pub project: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    pub instructions: Option<String>,
    pub goal: Option<String>,
    pub icon: Option<String>,
    pub worker_budget: Option<u32>,
    pub spawned_by: Option<String>,
    pub pinned: bool,
}

/// Patch fields for updating an existing project thread.
#[derive(Clone, Debug, Default)]
pub struct UpdateThread {
    pub name: Option<String>,
    pub project: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<Option<String>>,
    pub mode: Option<String>,
    pub instructions: Option<Option<String>>,
    pub goal: Option<Option<String>>,
    pub icon: Option<Option<String>>,
    pub worker_budget: Option<Option<u32>>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

/// Whether an event counts toward a thread's unread assistant badge (chat-lane assistant replies only).
fn is_unread_event(ev: &Value) -> bool {
    ev["type"] == "assistant" && ev.get("lane").and_then(Value::as_str) != Some("t")
}

struct UnreadState {
    seen: i64,
    ids: VecDeque<i64>,
}

/// One live project thread: its metadata, append-only event log, and `Dispatcher` runtime.
pub struct ProjectThread {
    pub id: String,
    meta: Mutex<ThreadMeta>,
    pub log: Arc<EventLog>,
    pub dispatcher: Arc<Dispatcher>,
    /// Pending cross-thread reply target (`Some(None)` = Main, `Some(Some(tid))` = another thread).
    reply_to: Mutex<Option<Option<String>>>,
    unread_state: Arc<Mutex<UnreadState>>,
    unread_count: Arc<AtomicUsize>,
    /// Highest event timestamp observed in this thread's log (stored as f64 bits) for `/api/search` pre-filtering.
    last_t: Arc<AtomicU64>,
}

impl ProjectThread {
    pub fn meta(&self) -> ThreadMeta {
        self.meta.lock().unwrap().clone()
    }

    pub fn unread_count(&self) -> usize {
        self.unread_count.load(Ordering::Acquire)
    }

    pub fn last_t(&self) -> f64 {
        f64::from_bits(self.last_t.load(Ordering::Relaxed))
    }

    fn mark_seen(&self, next: i64) {
        let mut u = self.unread_state.lock().unwrap();
        if next > u.seen {
            u.seen = next;
            while u.ids.front().is_some_and(|&eid| eid <= u.seen) {
                u.ids.pop_front();
            }
            self.unread_count.store(u.ids.len(), Ordering::Release);
        }
    }

    pub fn name(&self) -> String {
        self.meta.lock().unwrap().name.clone()
    }

    pub fn project(&self) -> String {
        self.meta.lock().unwrap().project.clone()
    }

    pub fn cwd(&self) -> String {
        self.meta.lock().unwrap().cwd.clone()
    }

    pub fn archived(&self) -> bool {
        self.meta.lock().unwrap().archived
    }

    pub fn worker_budget(&self) -> Option<u32> {
        self.meta.lock().unwrap().worker_budget
    }

    pub fn session_id(&self) -> Option<String> {
        self.dispatcher.session_id()
    }

    pub fn set_reply_to(&self, caller: Option<String>) {
        *self.reply_to.lock().unwrap() = Some(caller);
    }

    pub fn take_reply_to(&self) -> Option<Option<String>> {
        self.reply_to.lock().unwrap().take()
    }

    /// Context fill percent read from the active harness transcript, if available.
    pub fn context_pct(&self) -> Option<i64> {
        let sid = self.session_id()?;
        let cwd = self.cwd();
        let path = harness::transcript(&sid, &cwd)?;
        let b = brief(&path).ok()?;
        b["context"].as_i64().or_else(|| b["context"].as_f64().map(|v| v.round() as i64))
    }
}

/// Derives a task-board project name from a thread's working directory or display name.
pub fn derive_project(cwd: &str, name: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches('/');
    let home_s = home().display().to_string();
    let home_trim = home_s.trim_end_matches('/');
    if !trimmed.is_empty()
        && trimmed != "~"
        && trimmed != home_trim
        && let Some(base) = Path::new(trimmed).file_name().and_then(|n| n.to_str())
        && !base.is_empty()
    {
        return chars(base, 60);
    }
    chars(name.trim(), 60)
}

/// Trims an icon key or emoji and caps its length; blank stays None so a PATCH clears the icon.
fn clean_icon(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| chars(trimmed, ICON_MAX))
}

/// Parses one JSON entry from `threads.json`, migrating legacy side-thread `Record` entries idempotently.
/// Legacy side-threads are auto-archived so project threads under the dispatcher start clean.
fn parse_or_migrate(v: &Value, state: &Path, defaults: &ThreadDefaults) -> Option<(ThreadMeta, bool)> {
    let obj = v.as_object()?;
    let id = as_text(obj.get("id")?).trim().to_string();
    if id.is_empty() {
        return None;
    }
    let is_legacy = obj.get("thread").is_some_and(Value::is_object)
        || (obj.contains_key("session_id") && !obj.contains_key("project"));
    if !is_legacy {
        let mut meta: ThreadMeta = serde_json::from_value(v.clone()).ok()?;
        if meta.name.trim().is_empty() {
            meta.name = meta.id.clone();
        }
        if meta.cwd.trim().is_empty() {
            meta.cwd = defaults.cwd.display().to_string();
        }
        if meta.project.trim().is_empty() {
            meta.project = derive_project(&meta.cwd, &meta.name);
        }
        if meta.harness.trim().is_empty() {
            meta.harness = defaults.harness.clone();
        }
        if meta.model.trim().is_empty() {
            meta.model = defaults.explicit_model.clone().unwrap_or_else(|| defaults.model.clone());
        }
        if !MODES.contains(&meta.mode.as_str()) {
            meta.mode = defaults.mode.clone();
        }
        return Some((meta, false));
    }

    // Legacy side-thread Record migration: preserve id, name, config, seen cursor, session id, and archive state.
    let name = {
        let n = obj.get("name").map(as_text).unwrap_or_default();
        if n.trim().is_empty() { id.clone() } else { chars(n.trim(), 60) }
    };
    let cwd = {
        let c = obj.get("cwd").map(as_text).unwrap_or_default();
        if c.trim().is_empty() { defaults.cwd.display().to_string() } else { expand(c.trim()) }
    };
    let harness_val = obj
        .get("harness")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| defaults.harness.clone());
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| defaults.explicit_model.clone().unwrap_or_else(|| defaults.model.clone()));
    let effort = obj
        .get("effort_next")
        .or_else(|| obj.get("effort"))
        .and_then(Value::as_str)
        .filter(|e| EFFORTS.contains(e))
        .map(String::from);
    let mode = obj
        .get("mode")
        .and_then(Value::as_str)
        .filter(|m| MODES.contains(m))
        .map(String::from)
        .unwrap_or_else(|| defaults.mode.clone());
    let created = obj.get("created").and_then(Value::as_f64).unwrap_or_else(now);
    let updated = obj.get("updated").and_then(Value::as_f64).unwrap_or(created);
    let summary = obj.get("summary").map(as_text).unwrap_or_default();
    let seen = obj.get("thread").and_then(|t| t["seen"].as_i64()).unwrap_or(0);
    let archived = true;
    let project = derive_project(&cwd, &name);

    // Carry over an active resumable harness session id into threads/<id>/session.json once.
    if obj.get("started").and_then(Value::as_bool).unwrap_or(false)
        && let Some(sid) = obj.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty())
    {
        let dir = state.join("threads").join(&id);
        let session_file = dir.join("session.json");
        if !session_file.exists() {
            let _ = std::fs::create_dir_all(&dir);
            save_json(&session_file, &json!({"harness": harness_val, "session": sid}));
        }
    }

    let meta = ThreadMeta {
        id,
        name,
        project,
        cwd,
        harness: harness_val,
        model,
        effort,
        mode,
        instructions: None,
        goal: None,
        icon: None,
        worker_budget: None,
        spawned_by: None,
        pinned: false,
        archived,
        created,
        updated,
        seen,
        summary,
    };
    Some((meta, true))
}

/// Dependencies needed to construct and wire `ThreadManager`.
pub struct Parts {
    pub state: PathBuf,
    pub main_events: Arc<EventLog>,
    pub defaults: ThreadDefaults,
    pub usage: Arc<Usage>,
    pub approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    pub tools: Arc<Tools>,
    pub push: Arc<Push>,
    pub board: Arc<Mutex<Board>>,
    pub pool: Arc<Pool>,
}

/// Manages all persistent per-project threads, their dispatchers, warm pool, and disk persistence.
pub struct ThreadManager {
    me: Weak<ThreadManager>,
    state: PathBuf,
    saver: JsonSaver,
    main_events: Arc<EventLog>,
    defaults: ThreadDefaults,
    usage: Arc<Usage>,
    approvals: Arc<Approvals>,
    audit: Arc<Audit>,
    tools: Arc<Tools>,
    push: Arc<Push>,
    board: Arc<Mutex<Board>>,
    pool: Arc<Pool>,
    list: Mutex<Vec<Arc<ProjectThread>>>,
    warm: Mutex<VecDeque<String>>,
    started: OnceLock<()>,
    saving: Mutex<()>,
}

impl ThreadManager {
    /// Opens (and migrates if needed) `threads.json`, wires approvals/memory/pool hooks, and loads thread logs.
    pub fn open(parts: Parts) -> std::io::Result<Arc<ThreadManager>> {
        let dir = parts.state.join("threads");
        std::fs::create_dir_all(&dir)?;
        let path = parts.state.join("threads.json");
        let raw = read_state(&path);
        let mut migrated = false;
        let mut metas = Vec::new();
        if let Some(arr) = raw.and_then(|v| v.as_array().cloned()) {
            for entry in &arr {
                if let Some((meta, was_legacy)) = parse_or_migrate(entry, &parts.state, &parts.defaults) {
                    migrated |= was_legacy;
                    metas.push(meta);
                }
            }
        }

        let mgr = Arc::new_cyclic(|me: &Weak<ThreadManager>| ThreadManager {
            me: me.clone(),
            state: parts.state.clone(),
            saver: JsonSaver::new(&path),
            main_events: parts.main_events.clone(),
            defaults: parts.defaults.clone(),
            usage: parts.usage.clone(),
            approvals: parts.approvals.clone(),
            audit: parts.audit.clone(),
            tools: parts.tools.clone(),
            push: parts.push.clone(),
            board: parts.board.clone(),
            pool: parts.pool.clone(),
            list: Mutex::new(Vec::new()),
            warm: Mutex::new(VecDeque::new()),
            started: OnceLock::new(),
            saving: Mutex::new(()),
        });

        let mut loaded = Vec::with_capacity(metas.len());
        for meta in metas {
            match mgr.build_thread(meta) {
                Ok(t) => {
                    t.log.close_open_tools("Interrupted by a restart");
                    mgr.approvals.startup_log(&t.log);
                    loaded.push(t);
                }
                Err(e) => eprintln!("seimei: skipping thread log: {e}"),
            }
        }
        *mgr.list.lock().unwrap() = loaded;
        if migrated {
            mgr.save();
        }
        mgr.wire_hooks();
        Ok(mgr)
    }

    fn wire_hooks(self: &Arc<Self>) {
        let _ = self.pool.threads.set(self.clone());

        // Route approval/question/secret cards exclusively to the owning thread's log (or Main when unowned).
        let weak = Arc::downgrade(self);
        let pool = self.pool.clone();
        let main_events = self.main_events.clone();
        let _ = self.approvals.target.set(Box::new(move |owner| {
            let Some(id) = owner else {
                return (None, main_events.clone(), false);
            };
            if let Some(mgr) = weak.upgrade() {
                if let Some(t) = mgr.get(id) {
                    return (Some(t.id.clone()), t.log.clone(), true);
                }
                if let Some(w) = pool.get(id)
                    && let Some(tid) = w.rec().owner_thread.as_deref()
                    && let Some(t) = mgr.get(tid)
                {
                    return (Some(t.id.clone()), t.log.clone(), false);
                }
            }
            (None, main_events.clone(), false)
        }));

        // Refresh thread listing immediately whenever a thread-scoped card opens or settles.
        let weak = Arc::downgrade(self);
        let _ = self.approvals.on_change.set(Box::new(move |tid| {
            if tid.is_some()
                && let Some(mgr) = weak.upgrade()
            {
                mgr.flash_listing();
            }
        }));

        // Index non-archived per-thread notes.md files in memory_search.
        let weak = Arc::downgrade(self);
        let state = self.state.clone();
        self.tools.memory.set_extra_files(move || {
            let Some(mgr) = weak.upgrade() else { return vec![] };
            mgr.list()
                .into_iter()
                .filter(|t| !t.archived())
                .map(|t| {
                    let p = state.join("threads").join(&t.id).join("notes.md");
                    let label = format!("threads/{}/notes.md", t.id);
                    (p, label)
                })
                .collect()
        });
    }

    /// Starts the on-demand dispatcher tasks for all loaded threads; safe to call once on server boot.
    pub fn start(self: &Arc<Self>) {
        if self.started.set(()).is_err() {
            return;
        }
        for t in self.list() {
            tokio::spawn(t.dispatcher.clone().run());
        }
    }

    pub fn defaults(&self) -> &ThreadDefaults {
        &self.defaults
    }

    fn build_thread(&self, meta: ThreadMeta) -> std::io::Result<Arc<ProjectThread>> {
        let id = meta.id.clone();
        let log_path = self.state.join("threads").join(format!("{id}.jsonl"));
        let log = Arc::new(if meta.archived { EventLog::open_cold(&log_path)? } else { EventLog::open(&log_path)? });

        let initial_unread: VecDeque<i64> = if meta.seen >= log.last_id() {
            VecDeque::new()
        } else {
            log.after(meta.seen).into_iter().filter(|e| is_unread_event(e)).filter_map(|e| e["id"].as_i64()).collect()
        };
        let unread_count = Arc::new(AtomicUsize::new(initial_unread.len()));
        let unread_state = Arc::new(Mutex::new(UnreadState { seen: meta.seen, ids: initial_unread }));
        let initial_last_t = if !meta.archived {
            log.before(None, 1).last().and_then(|e| e["t"].as_f64()).unwrap_or(0.0).max(meta.updated)
        } else {
            meta.updated
        };
        let last_t = Arc::new(AtomicU64::new(initial_last_t.to_bits()));

        // Mirror every persisted thread event onto Main's SSE bus and maintain cached unread/last_t counters.
        let main_events = self.main_events.clone();
        let mirror_id = id.clone();
        let unread_state_cb = unread_state.clone();
        let unread_count_cb = unread_count.clone();
        let last_t_cb = last_t.clone();
        log.set_on_add(move |ev| {
            if let Some(t) = ev["t"].as_f64().filter(|t| t.is_finite() && *t > 0.0) {
                let mut cur = last_t_cb.load(Ordering::Relaxed);
                while t > f64::from_bits(cur) {
                    match last_t_cb.compare_exchange_weak(cur, t.to_bits(), Ordering::Relaxed, Ordering::Relaxed) {
                        Ok(_) => break,
                        Err(actual) => cur = actual,
                    }
                }
            }
            if is_unread_event(ev)
                && let Some(eid) = ev["id"].as_i64()
            {
                let mut u = unread_state_cb.lock().unwrap();
                if eid > u.seen && u.ids.back().copied() != Some(eid) {
                    u.ids.push_back(eid);
                    unread_count_cb.store(u.ids.len(), Ordering::Release);
                }
            }
            main_events.flash(json!({"type": "w", "worker": mirror_id, "ev": &**ev}));
        });

        let thread_dir = self.state.join("threads").join(&id);
        let _ = std::fs::create_dir_all(&thread_dir);

        let disp_cfg = self.dispatcher_config(&meta);
        let mgr_change = self.me.clone();
        let mgr_reply = self.me.clone();
        let reply_id = id.clone();
        let mgr_conn = self.me.clone();
        let conn_id = id.clone();

        let scope = Arc::new(ThreadScope {
            id: id.clone(),
            name: Mutex::new(meta.name.clone()),
            project: Mutex::new(meta.project.clone()),
            instructions: Mutex::new(meta.instructions.clone()),
            goal: Mutex::new(meta.goal.clone()),
            worker_budget: Mutex::new(meta.worker_budget),
            main_events: self.main_events.clone(),
            mode_ceiling: self.defaults.mode.clone(),
            on_change: Box::new(move || {
                if let Some(m) = mgr_change.upgrade() {
                    m.flash_listing();
                }
            }),
            on_reply: Box::new(move |text, user_turn| {
                if let Some(m) = mgr_reply.upgrade() {
                    m.on_reply(&reply_id, text, user_turn);
                }
            }),
            on_connect: Box::new(move || {
                if let Some(m) = mgr_conn.upgrade() {
                    m.touch_warm(&conn_id);
                }
            }),
        });

        let dispatcher = Dispatcher::new_thread(
            disp_cfg,
            log.clone(),
            &thread_dir,
            &self.state,
            scope,
            self.usage.clone(),
            self.approvals.clone(),
            self.audit.clone(),
            self.tools.clone(),
        );

        let thread = Arc::new(ProjectThread {
            id: id.clone(),
            meta: Mutex::new(meta),
            log,
            dispatcher: dispatcher.clone(),
            reply_to: Mutex::new(None),
            unread_state,
            unread_count,
            last_t,
        });

        // Scope post-compaction recall and board drift to this thread's project and owned workers.
        let board = self.board.clone();
        let pool = self.pool.clone();
        let weak_t = Arc::downgrade(&thread);
        let _ = dispatcher.recall.set(Box::new(move || {
            let t = weak_t.upgrade()?;
            let proj = t.project();
            let mut parts = vec![];
            let items = board.lock().unwrap().recall_for(Some(&proj));
            if !items.is_empty() {
                parts.push(items);
            }
            let workers = pool.recall_for(Some(&t.id));
            if !workers.is_empty() {
                parts.push(workers);
            }
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }));

        let board = self.board.clone();
        let pool = self.pool.clone();
        let weak_t = Arc::downgrade(&thread);
        let _ = dispatcher.drift.set(Box::new(move || {
            let t = weak_t.upgrade()?;
            let proj = t.project();
            board.lock().unwrap().drift_for(&pool, Some(&proj), Some(&t.id))
        }));

        Ok(thread)
    }

    fn dispatcher_config(&self, meta: &ThreadMeta) -> dispatcher::Config {
        let on_acp = meta.harness.starts_with("acp:");
        let explicit_model = (!meta.model.is_empty())
            .then(|| if on_acp { meta.model.clone() } else { crate::plan::get().model_id(&meta.model) });
        let model = explicit_model.clone().unwrap_or_else(|| self.defaults.model.clone());
        dispatcher::Config::for_thread(
            format!("thread {}", meta.name),
            model,
            explicit_model,
            meta.effort.clone(),
            PathBuf::from(&meta.cwd),
            meta.mode.clone(),
            self.defaults.about.clone(),
            self.defaults.compact_window,
            meta.harness.clone(),
        )
    }

    fn save(&self) {
        let _g = self.saving.lock().unwrap();
        let recs: Vec<ThreadMeta> = self.list.lock().unwrap().iter().map(|t| t.meta()).collect();
        self.saver.save_owned(recs);
    }

    /// Writes any debounced threads.json save now.
    pub fn flush_save(&self) {
        self.saver.flush();
    }

    pub fn flash_listing(&self) {
        self.main_events.flash(self.listing());
    }

    /// Every thread, pinned first, then most recently updated.
    pub fn list(&self) -> Vec<Arc<ProjectThread>> {
        let mut ts: Vec<(bool, f64, f64, Arc<ProjectThread>)> = self
            .list
            .lock()
            .unwrap()
            .iter()
            .map(|t| {
                let m = t.meta();
                (m.pinned, m.updated, m.created, t.clone())
            })
            .collect();
        ts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)).then_with(|| b.2.total_cmp(&a.2)));
        ts.into_iter().map(|(_, _, _, t)| t).collect()
    }

    /// Lookup strictly by thread id.
    pub fn get(&self, id: &str) -> Option<Arc<ProjectThread>> {
        self.list.lock().unwrap().iter().find(|t| t.id == id).cloned()
    }

    /// Lookup by exact id, else case-insensitive name or project (pinned / most recently updated first).
    pub fn find(&self, key: &str) -> Option<Arc<ProjectThread>> {
        let key = key.trim();
        let ts = self.list();
        ts.iter()
            .find(|t| t.id == key)
            .or_else(|| ts.iter().find(|t| t.name().eq_ignore_ascii_case(key)))
            .or_else(|| ts.iter().find(|t| t.project().eq_ignore_ascii_case(key)))
            .cloned()
    }

    /// First non-archived project thread whose `project` matches case-insensitively.
    pub fn find_by_project(&self, project: &str) -> Option<Arc<ProjectThread>> {
        let key = project.trim();
        if key.is_empty() {
            return None;
        }
        self.list().into_iter().find(|t| !t.archived() && t.project().eq_ignore_ascii_case(key))
    }

    /// Display name for a thread id, or None if not found.
    pub fn name_of(&self, id: &str) -> Option<String> {
        self.get(id).map(|t| t.name())
    }

    /// Serialized row for lists, bootstrap, and SSE `threads` updates.
    pub fn row(&self, t: &ProjectThread) -> Value {
        let m = t.meta();
        let unread = t.unread_count();
        let (pending_cards, card) = self.approvals.pending_for(Some(&t.id));
        let busy = t.dispatcher.busy();
        let connected = t.dispatcher.connected();
        let state = if pending_cards > 0 {
            "asking"
        } else if busy {
            "running"
        } else {
            "idle"
        };
        let (model, effort) = t.dispatcher.current_model();
        let progress = t.dispatcher.active_progress();
        let mut row = json!({
            "id": m.id,
            "name": m.name,
            "project": m.project,
            "cwd": m.cwd,
            "harness": m.harness,
            "model": model,
            "effort": effort.unwrap_or_default(),
            "mode": t.dispatcher.mode(),
            "instructions": m.instructions,
            "goal": m.goal,
            "icon": m.icon,
            "worker_budget": m.worker_budget,
            "spawned_by": m.spawned_by,
            "pinned": m.pinned,
            "archived": m.archived,
            "created": m.created,
            "updated": m.updated,
            "last": m.summary,
            "state": state,
            "busy": busy,
            "connected": connected,
            "queued": t.dispatcher.queued_count.load(std::sync::atomic::Ordering::Relaxed),
            "unread": unread,
            "pending_cards": pending_cards,
            "card": card,
        });
        if let Some(p) = progress {
            row["turn_id"] = json!(p.id);
            row["turn_started"] = json!(p.started);
            row["turn_steps"] = json!(p.steps);
            if !p.doing.is_empty() {
                row["turn_doing"] = json!(p.doing);
                row["doing"] = json!(p.doing);
            }
        }
        row
    }

    /// Open (unarchived) threads for the sidebar and stream, plus archived count.
    pub fn listing(&self) -> Value {
        let mut list = vec![];
        let mut archived = 0usize;
        for t in self.list() {
            if t.archived() {
                archived += 1;
                continue;
            }
            list.push(self.row(&t));
        }
        json!({"type": "threads", "list": list, "archived": archived})
    }

    fn validate_harness_model(
        &self,
        harness_raw: &str,
        model_raw: Option<&str>,
        effort_raw: Option<&str>,
    ) -> Result<(String, String, Option<String>), String> {
        let h = harness_raw.trim();
        let harness = if h.is_empty() { self.defaults.harness.clone() } else { h.to_string() };
        if let Some(agent_name) = harness.strip_prefix("acp:") {
            let agent = self
                .pool
                .agents
                .get()
                .and_then(|m| m.get(agent_name))
                .cloned()
                .ok_or_else(|| format!("unknown harness `{harness}`"))?;
            let model = match model_raw.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) if agent.models.is_empty() || agent.models.iter().any(|x| x == m) => m.to_string(),
                Some(m) => {
                    return Err(format!("unknown model `{m}` for harness `{harness}`"));
                }
                None => agent
                    .model
                    .clone()
                    .or_else(|| agent.models.first().cloned())
                    .unwrap_or_else(|| agent_name.to_string()),
            };
            Ok((harness, model, None))
        } else if harness == harness::KIND {
            let model = match model_raw.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) if MODELS.contains(&m) => m.to_string(),
                Some(m) => return Err(format!("unknown model `{m}`")),
                None => crate::plan::get().work.clone(),
            };
            let effort = match effort_raw.map(str::trim).filter(|e| !e.is_empty()) {
                Some(e) if EFFORTS.contains(&e) => Some(e.to_string()),
                Some(e) => return Err(format!("unknown effort `{e}`")),
                None => self.defaults.effort.clone(),
            };
            Ok((harness, model, effort))
        } else {
            Err(format!("unknown harness `{harness}`"))
        }
    }

    /// Creates a new project thread immediately ready to chat (one active thread per project).
    pub fn create(&self, req: CreateThread) -> Result<Arc<ProjectThread>, String> {
        let cwd_raw = req.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let cwd = cwd_raw.map(expand).unwrap_or_else(|| self.defaults.cwd.display().to_string());
        let name_in = chars(req.name.trim(), 60);
        let project = req
            .project
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| chars(p, 60))
            .unwrap_or_else(|| derive_project(&cwd, &name_in));
        let name = if name_in.is_empty() { project.clone() } else { name_in };
        if name.is_empty() || project.is_empty() {
            return Err("Project or folder is required.".into());
        }
        if let Some(existing) = self.find_by_project(&project) {
            return Err(format!("A project thread for \"{}\" already exists.", existing.project()));
        }
        let harness_in = req.harness.as_deref().unwrap_or(&self.defaults.harness);
        let (harness, model, effort) =
            self.validate_harness_model(harness_in, req.model.as_deref(), req.effort.as_deref())?;
        let mode = match req.mode.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) if MODES.contains(&m) => m.to_string(),
            Some(m) => return Err(format!("unknown permission mode `{m}`")),
            None => self.defaults.mode.clone(),
        };
        let instructions =
            req.instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, INSTRUCTIONS_MAX));
        let goal = req.goal.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, INSTRUCTIONS_MAX));
        let icon = req.icon.as_deref().and_then(clean_icon);
        let worker_budget = req.worker_budget.map(|b| b.clamp(1, MAX_WORKER_BUDGET));
        let at = now();
        let meta = ThreadMeta {
            id: hex(&random_bytes(4)),
            name,
            project,
            cwd,
            harness,
            model,
            effort,
            mode,
            instructions,
            goal,
            icon,
            worker_budget,
            spawned_by: req.spawned_by,
            pinned: req.pinned,
            archived: false,
            created: at,
            updated: at,
            seen: 0,
            summary: String::new(),
        };
        let t = self.build_thread(meta).map_err(|e| e.to_string())?;
        self.list.lock().unwrap().push(t.clone());
        if self.started.get().is_some()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(t.dispatcher.clone().run());
        }
        self.save();
        self.flash_listing();
        Ok(t)
    }

    /// Updates a project thread's settings, applying live harness/model/effort/mode changes cleanly.
    pub async fn update(&self, id: &str, patch: UpdateThread) -> Result<Arc<ProjectThread>, String> {
        let t = self.get(id).ok_or_else(|| "no such thread".to_string())?;
        let prev = t.meta();
        let mut next = prev.clone();
        if let Some(name) = patch.name {
            let trimmed = chars(name.trim(), 60);
            if trimmed.is_empty() {
                return Err("Name is required.".into());
            }
            next.name = trimmed;
        }
        if let Some(cwd) = patch.cwd {
            let trimmed = cwd.trim();
            next.cwd = if trimmed.is_empty() { self.defaults.cwd.display().to_string() } else { expand(trimmed) };
        }
        if let Some(project) = patch.project {
            let trimmed = project.trim();
            next.project = if trimmed.is_empty() { derive_project(&next.cwd, &next.name) } else { chars(trimmed, 60) };
        }
        let harness_changed =
            patch.harness.as_deref().is_some_and(|h| !h.trim().is_empty() && h.trim() != prev.harness);
        if patch.harness.is_some() || patch.model.is_some() || patch.effort.is_some() {
            let h_in = patch.harness.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&prev.harness);
            let m_in = match patch.model.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(m) => Some(m),
                None if harness_changed => None,
                None => Some(prev.model.as_str()),
            };
            let e_in = match &patch.effort {
                Some(Some(e)) if !e.trim().is_empty() => Some(e.as_str()),
                Some(_) => None,
                None if harness_changed => None,
                None => prev.effort.as_deref(),
            };
            let (h, m, e) = self.validate_harness_model(h_in, m_in, e_in)?;
            next.harness = h;
            next.model = m;
            next.effort = e;
        }
        if let Some(mode) = patch.mode {
            let m = mode.trim();
            if !MODES.contains(&m) {
                return Err(format!("unknown permission mode `{m}`"));
            }
            next.mode = m.to_string();
        }
        if let Some(instructions) = patch.instructions {
            next.instructions =
                instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, INSTRUCTIONS_MAX));
        }
        if let Some(goal) = patch.goal {
            next.goal = goal.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, INSTRUCTIONS_MAX));
        }
        if let Some(icon) = patch.icon {
            next.icon = icon.as_deref().and_then(clean_icon);
        }
        if let Some(budget) = patch.worker_budget {
            next.worker_budget = budget.map(|b| b.clamp(1, MAX_WORKER_BUDGET));
        }
        if let Some(pinned) = patch.pinned {
            next.pinned = pinned;
        }
        if let Some(archived) = patch.archived {
            next.archived = archived;
        }
        if !next.archived
            && let Some(other) = self.list().into_iter().find(|other| {
                other.id != id && !other.archived() && other.project().eq_ignore_ascii_case(&next.project)
            })
        {
            return Err(format!("A project thread for \"{}\" already exists.", other.project()));
        }
        if let Some(archived) = patch.archived {
            if archived {
                t.dispatcher.evict_idle();
                t.log.set_cache(0);
            } else {
                t.log.set_cache(CACHE);
            }
        }

        let structural = next.harness != prev.harness
            || next.cwd != prev.cwd
            || next.name != prev.name
            || next.project != prev.project
            || next.instructions != prev.instructions
            || next.goal != prev.goal
            || next.worker_budget != prev.worker_budget;
        let model_changed = next.model != prev.model;
        let effort_changed = next.effort != prev.effort;
        let mode_changed = next.mode != prev.mode;

        *t.meta.lock().unwrap() = next.clone();

        if structural {
            let cfg = self.dispatcher_config(&next);
            t.dispatcher.apply_thread_config(
                &next.name,
                &next.project,
                cfg.cwd,
                cfg.harness,
                cfg.model,
                cfg.explicit_model,
                cfg.effort,
                cfg.mode,
                next.instructions.clone(),
                next.goal.clone(),
                next.worker_budget,
            );
        } else {
            if model_changed || effort_changed {
                let m = model_changed.then(|| next.model.clone());
                let e = effort_changed.then(|| next.effort.clone()).flatten();
                if m.is_some() || e.is_some() {
                    let _ = t.dispatcher.tune(m, e).await;
                }
            }
            if mode_changed {
                let _ = t.dispatcher.set_mode(&next.mode).await;
            }
        }

        self.save();
        self.flash_listing();
        Ok(t)
    }

    /// Permanently deletes a project thread, closing its session and reassigning live owned work to Main.
    pub async fn delete(&self, id: &str) -> std::io::Result<()> {
        let removed = {
            let mut list = self.list.lock().unwrap();
            let pos = list.iter().position(|t| t.id == id);
            pos.map(|i| list.remove(i))
        };
        let Some(t) = removed else { return Ok(()) };
        self.warm.lock().unwrap().retain(|x| x != id);
        t.dispatcher.close().await;
        self.pool.plugins.forget(&t.name(), Some(id));
        self.pool.reassign_owner(id);
        if let Some(swarms) = self.pool.swarms.get() {
            swarms.reassign_owner(id);
        }
        if let Some(watches) = self.pool.watches.get() {
            watches.reassign_owner(id);
        }
        let _ = std::fs::remove_file(t.log.path());
        let _ = std::fs::remove_dir_all(self.state.join("threads").join(id));
        self.save();
        self.flash_listing();
        Ok(())
    }

    /// Advances the user's seen cursor on a thread.
    pub fn seen(&self, id: &str, last: i64) {
        let Some(t) = self.get(id) else { return };
        let cap = t.log.last_id();
        let next = {
            let mut m = t.meta.lock().unwrap();
            let next = last.min(cap);
            if next > m.seen {
                m.seen = next;
                Some(next)
            } else {
                None
            }
        };
        if let Some(next) = next {
            t.mark_seen(next);
            self.save();
            self.flash_listing();
        }
    }

    /// Marks activity timestamp when a user message lands on a thread.
    pub fn touch_activity(&self, id: &str) {
        let Some(t) = self.get(id) else { return };
        let seen = {
            let mut m = t.meta.lock().unwrap();
            m.updated = now();
            m.seen = m.seen.max(t.log.last_id());
            m.seen
        };
        t.mark_seen(seen);
        self.save();
        self.flash_listing();
    }

    /// Called when a thread posts a chat-lane assistant reply.
    fn on_reply(&self, id: &str, text: &str, user_turn: bool) {
        let Some(t) = self.get(id) else { return };
        let name = {
            let mut m = t.meta.lock().unwrap();
            m.updated = now();
            m.summary = first_line(text, 160);
            m.name.clone()
        };
        self.save();
        self.flash_listing();

        if let Some(caller) = t.take_reply_to() {
            let line = format!("thread \"{name}\" ({id}) answered your message: {}", chars(text, 3000));
            self.pool.notify_for(caller.as_deref(), &line, true, Some(&format!("thread:{id}")));
            self.seen(id, t.log.last_id());
        } else if user_turn {
            self.push.thread(id, &name, text);
        }
    }

    /// Tracks warm live threads in LRU order and parks the oldest idle thread past `WARM_CAP`.
    fn touch_warm(&self, id: &str) {
        let evict_ids: Vec<String> = {
            let mut q = self.warm.lock().unwrap();
            q.retain(|x| x != id);
            q.push_back(id.to_string());
            let mut out = vec![];
            while q.len() > WARM_CAP {
                if let Some(old) = q.pop_front() {
                    out.push(old);
                }
            }
            out
        };
        for old in evict_ids {
            if let Some(t) = self.get(&old)
                && !t.dispatcher.busy()
            {
                t.dispatcher.evict_idle();
            }
        }
    }

    /// Concise chat transcript of a thread for cross-thread `threads read`.
    pub fn transcript(&self, t: &ProjectThread) -> String {
        let mut lines = vec![];
        for ev in t.log.before(None, 500) {
            if ev.get("lane").and_then(Value::as_str) == Some("t") {
                continue;
            }
            let text = ev["text"].as_str().unwrap_or("");
            match ev["type"].as_str() {
                Some("user") => match ev["from"].as_str() {
                    Some(from) if !from.is_empty() => lines.push(format!("[{from}] {text}")),
                    _ => lines.push(format!("[user] {text}")),
                },
                Some("assistant") => lines.push(format!("[assistant] {text}")),
                Some("worker") => {
                    let who = as_text(&ev["name"]);
                    let kind = as_text(&ev["event"]);
                    lines.push(format!("[shikigami {who} {kind}] {}", first_line(text, 200)));
                }
                _ => {}
            }
        }
        let mut out = vec![];
        let mut size = 0usize;
        for l in lines.iter().rev() {
            size += l.chars().count() + 1;
            if size > TRANSCRIPT_MAX {
                out.push("[... earlier messages omitted]".into());
                break;
            }
            out.push(l.clone());
        }
        out.reverse();
        out.join("\n")
    }

    /// Cost and token metrics for one project thread, matching the Thread Details sheet shape.
    pub fn metrics(&self, cost: &Cost, id: &str) -> Option<Value> {
        let t = self.get(id)?;
        let m = t.meta();
        cost.refresh();
        let mut spend = cost.sessions(0.0, f64::INFINITY);
        let extra = self.usage.extra_sessions(&crate::agy::default_root(), &crate::usage_cache::default_codex_root());
        for (sid, s) in extra {
            spend.entry(sid).or_default().merge(&s);
        }
        let sid = t.session_id().unwrap_or_default();
        let s = spend.get(&sid).cloned().unwrap_or_default();
        let wall = (now() - m.created).max(0.0);
        let (model, effort) = t.dispatcher.current_model();
        Some(json!({
            "id": m.id,
            "name": m.name,
            "model": model,
            "effort": effort,
            "cwd": m.cwd,
            "harness": t.dispatcher.harness_key(),
            "state": if t.dispatcher.busy() { "running" } else { "idle" },
            "created": m.created,
            "wall": wall,
            "busy": 0.0,
            "tokens": {
                "input": s.input,
                "cache_read": s.cache_read,
                "cache_write": s.cache_write,
                "output": s.output,
            },
            "calls": s.calls,
            "usd": (s.usd * 1e4).round() / 1e4,
        }))
    }

    /// Per-session metadata for Usage enrichment across all project threads with a saved session.
    pub fn session_meta(&self) -> Vec<(String, SessionMeta)> {
        let mut out = vec![];
        for t in self.list() {
            let Some(sid) = t.session_id() else { continue };
            let m = t.meta();
            let (model, effort) = t.dispatcher.current_model();
            out.push((
                sid,
                SessionMeta {
                    worker_id: None,
                    thread_id: Some(m.id),
                    state: if t.dispatcher.busy() { "running".into() } else { "idle".into() },
                    model,
                    effort: effort.unwrap_or_default(),
                    context: String::new(),
                    cwd: m.cwd,
                    wall_sec: (now() - m.created).max(0.0),
                    busy_sec: 0.0,
                    reopened: false,
                    followups: 0,
                    followups_seimei: 0,
                    followups_user: 0,
                    asks: 0,
                },
            ));
        }
        out
    }

    /// Session ids held by project threads so session scanners exclude them from user sessions.
    pub fn own_sessions(&self) -> Own {
        let mut out = Own::new();
        for t in self.list() {
            if let Some(sid) = t.session_id() {
                out.insert(sid, format!("thread {}", t.name()));
            }
        }
        out
    }

    /// Whether any project thread currently has an active turn.
    pub fn any_busy(&self) -> bool {
        self.list.lock().unwrap().iter().any(|t| t.dispatcher.busy())
    }

    /// Closes every live project thread cleanly on server shutdown.
    pub async fn close_all(&self) {
        let tasks: Vec<_> =
            self.list().into_iter().map(|t| tokio::spawn(async move { t.dispatcher.close().await })).collect();
        for task in tasks {
            let _ = task.await;
        }
    }

    /// Runs restart handoff on any connected project thread whose harness cannot resume.
    pub async fn handoff_all(&self) {
        let tasks: Vec<_> = self
            .list()
            .into_iter()
            .filter(|t| t.dispatcher.connected())
            .map(|t| tokio::spawn(async move { t.dispatcher.handoff().await }))
            .collect();
        for task in tasks {
            let _ = task.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> ThreadDefaults {
        ThreadDefaults {
            about: "test box".into(),
            cwd: PathBuf::from("/tmp/work"),
            harness: harness::KIND.into(),
            model: "opus".into(),
            explicit_model: Some("opus".into()),
            effort: Some("high".into()),
            mode: "default".into(),
            compact_window: 400_000,
        }
    }

    #[test]
    fn derive_project_uses_folder_basename_or_name() {
        assert_eq!(derive_project("/home/u/seimei", "My Thread"), "seimei");
        assert_eq!(derive_project("/home/u/my-app/", "Ignored"), "my-app");
        assert_eq!(derive_project("~", "homelab"), "homelab");
        assert_eq!(derive_project("", "personal"), "personal");
    }

    #[test]
    fn parse_or_migrate_converts_legacy_side_thread_record() {
        let dir = std::env::temp_dir().join(format!("seimei-thread-mig-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recent = now() - 60.0;
        let legacy = json!({
            "id": "abcd1234",
            "name": "API notes",
            "cwd": "/tmp/acme",
            "model": "sonnet",
            "effort": "medium",
            "mode": "acceptEdits",
            "session_id": "sess-old-1",
            "started": true,
            "state": "idle",
            "created": recent - 100.0,
            "updated": recent,
            "summary": "checked routes",
            "thread": {"seen": 12, "by": "", "named": true, "sent": 1}
        });
        let (meta, migrated) = parse_or_migrate(&legacy, &dir, &defaults()).unwrap();
        assert!(migrated);
        assert_eq!(meta.id, "abcd1234");
        assert_eq!(meta.name, "API notes");
        assert_eq!(meta.project, "acme");
        assert_eq!(meta.model, "sonnet");
        assert_eq!(meta.effort.as_deref(), Some("medium"));
        assert_eq!(meta.mode, "acceptEdits");
        assert_eq!(meta.seen, 12);
        assert!(meta.archived, "legacy side-threads auto-archive so project threads start clean");
        let sess = crate::util::read_json(&dir.join("threads/abcd1234/session.json")).unwrap();
        assert_eq!(sess["session"], "sess-old-1");

        // Second pass on serialized ThreadMeta is not marked migrated and keeps archived state.
        let mut active_meta = meta.clone();
        active_meta.archived = false;
        let v = serde_json::to_value(&active_meta).unwrap();
        let (again, migrated2) = parse_or_migrate(&v, &dir, &defaults()).unwrap();
        assert!(!migrated2);
        assert_eq!(again.project, "acme");
        assert!(!again.archived);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_icon_trims_caps_and_clears() {
        assert_eq!(clean_icon("  rocket  ").as_deref(), Some("rocket"));
        assert_eq!(clean_icon(""), None);
        assert_eq!(clean_icon("   "), None);
        let long = "x".repeat(40);
        assert_eq!(clean_icon(&long).unwrap().chars().count(), ICON_MAX);
        // The cap counts Unicode scalar values, not bytes.
        let emoji = "🔥".repeat(40);
        assert_eq!(clean_icon(&emoji).unwrap().chars().count(), ICON_MAX);
        assert_eq!(clean_icon("🔥").as_deref(), Some("🔥"));
    }

    #[test]
    fn thread_meta_icon_serde_defaults_and_roundtrip() {
        // Existing threads.json entries have no icon field and must keep loading.
        let v = json!({"id": "abcd1234", "name": "API notes", "created": 1.0, "updated": 1.0});
        let meta: ThreadMeta = serde_json::from_value(v).unwrap();
        assert_eq!(meta.icon, None);
        assert!(serde_json::to_value(&meta).unwrap().get("icon").is_none(), "None icon is not serialized");
        let mut with = meta;
        with.icon = Some("rocket".into());
        let v = serde_json::to_value(&with).unwrap();
        assert_eq!(v["icon"], json!("rocket"));
        let back: ThreadMeta = serde_json::from_value(v).unwrap();
        assert_eq!(back.icon.as_deref(), Some("rocket"));
    }

    #[test]
    fn parse_or_migrate_icon_defaults_missing_and_keeps_present() {
        let dir = std::env::temp_dir().join(format!("seimei-thread-icon-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (meta, migrated) =
            parse_or_migrate(&json!({"id": "abcd1234", "name": "API notes"}), &dir, &defaults()).unwrap();
        assert!(!migrated);
        assert_eq!(meta.icon, None);
        let v = json!({"id": "abcd1234", "name": "API notes", "icon": "bot"});
        let (meta, _) = parse_or_migrate(&v, &dir, &defaults()).unwrap();
        assert_eq!(meta.icon.as_deref(), Some("bot"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_unread_counter_matches_log_after_across_events_seen_and_restart() {
        let dir = std::env::temp_dir().join(format!("seimei-thread-unread-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();

        let make_mgr = |dir: &Path| {
            let main_events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
            let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), None)));
            let usage = Arc::new(Usage::new(dir, None));
            let approvals = Arc::new(Approvals::new(main_events.clone()));
            let audit = Arc::new(Audit::new(dir));
            let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), dir, &[]));
            let push = Push::new(
                main_events.clone(),
                None,
                crate::push::Fcm::new(dir.join("fcm.json")),
                crate::push::WebPush::new(dir.join("vapid.pem"), "x"),
                crate::push::Apns::new(dir.join("apns")),
            );
            let parts = crate::workers::Parts {
                events: main_events.clone(),
                board: board.clone(),
                usage: usage.clone(),
                approvals: approvals.clone(),
                audit: audit.clone(),
                terminal: String::new(),
                plugins,
            };
            let pool = Pool::new(dir, "default", "test", parts).unwrap();
            let watches =
                Arc::new(crate::watches::Watches::new(&dir.join("watches.json"), push.clone(), Box::new(|_| {})));
            let tools = Arc::new(Tools {
                secrets: Arc::new(crate::secrets::Secrets::new(dir, main_events.clone(), approvals.clone())),
                memory: Arc::new(crate::memory::MemoryIndex::new(dir.join("memory"), dir.join("notes.md"))),
                line: Arc::new(crate::voice::Line::default()),
                adopter: crate::adopt::Adopter::new(pool.clone(), approvals.clone(), dir),
                watches,
                pool: pool.clone(),
                worker_events: Arc::new(crate::metrics::WorkerEvents::new(main_events.clone())),
                events: main_events.clone(),
                files: pool.files.clone(),
                uploads: pool.uploads.clone(),
                artifacts: pool.artifacts.clone(),
                board: board.clone(),
                usage: usage.clone(),
                cost: Arc::new(crate::cost::Cost::new(&dir.join("projects"))),
                push: push.clone(),
                ask: false,
            });
            ThreadManager::open(Parts {
                state: dir.to_path_buf(),
                main_events,
                defaults: defaults(),
                usage,
                approvals,
                audit,
                tools,
                push,
                board,
                pool,
            })
            .unwrap()
        };

        let expected = |t: &ProjectThread| -> usize {
            let m = t.meta();
            if m.seen >= t.log.last_id() {
                0
            } else {
                t.log.after(m.seen).iter().filter(|e| is_unread_event(e)).count()
            }
        };

        let mgr = make_mgr(&dir);
        let t = mgr.create(CreateThread { name: "Unread".into(), ..Default::default() }).unwrap();
        assert_eq!(t.unread_count(), 0);
        assert_eq!(mgr.row(&t)["unread"], json!(0));

        let e1 = t.log.add(json!({"type": "user", "text": "hi"})).unwrap();
        let e2 = t.log.add(json!({"type": "assistant", "text": "one"})).unwrap();
        let _e3 = t.log.add(json!({"type": "assistant", "lane": "t", "text": "traj"})).unwrap();
        let _e4 = t.log.add(json!({"type": "tool", "text": "ls"})).unwrap();
        let e5 = t.log.add(json!({"type": "assistant", "lane": "c", "text": "two"})).unwrap();
        let e6 = t.log.add(json!({"type": "assistant", "text": "three"})).unwrap();
        assert_eq!(t.unread_count(), 3);
        assert_eq!(t.unread_count(), expected(&t));
        assert_eq!(mgr.row(&t)["unread"], json!(3));

        // Partial seen past e1 leaves all 3 unread; past e2 leaves 2; past e5 leaves 1.
        mgr.seen(&t.id, e1["id"].as_i64().unwrap());
        assert_eq!(t.unread_count(), expected(&t));
        assert_eq!(t.unread_count(), 3);

        mgr.seen(&t.id, e2["id"].as_i64().unwrap());
        assert_eq!(t.unread_count(), expected(&t));
        assert_eq!(t.unread_count(), 2);

        // Reload from disk preserves exact unread count from threads.json seen cursor + log.
        mgr.flush_save();
        let tid = t.id.clone();
        drop(t);
        drop(mgr);

        let mgr2 = make_mgr(&dir);
        let t2 = mgr2.get(&tid).unwrap();
        assert_eq!(t2.unread_count(), 2);
        assert_eq!(t2.unread_count(), expected(&t2));
        assert_eq!(mgr2.row(&t2)["unread"], json!(2));

        mgr2.seen(&tid, e5["id"].as_i64().unwrap());
        assert_eq!(t2.unread_count(), 1);
        assert_eq!(t2.unread_count(), expected(&t2));

        // Full seen and touch_activity zero out unread.
        mgr2.seen(&tid, e6["id"].as_i64().unwrap());
        assert_eq!(t2.unread_count(), 0);
        assert_eq!(t2.unread_count(), expected(&t2));

        t2.log.add(json!({"type": "assistant", "text": "four"})).unwrap();
        assert_eq!(t2.unread_count(), 1);
        mgr2.touch_activity(&tid);
        assert_eq!(t2.unread_count(), 0);
        assert_eq!(t2.unread_count(), expected(&t2));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
