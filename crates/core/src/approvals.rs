//! Approve/Deny cards: the cards of seimei's own tools and plugins, and the permission cards of the harnesses, wait here for the user's tap.
//! Unanswered, a card is denied after WAIT.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::events::EventLog;
use crate::util::{chars, hex, now, random_bytes};
use crate::workers::Pool;

/// How long a card waits for the user, by default.
pub const WAIT: Duration = Duration::from_secs(600);
/// A card shows the whole thing it asks about (an edit has the old and the new text).
pub const DETAIL: usize = 6000;
/// The most of a card's target and other text fields that is shown.
pub const TARGET: usize = 2000;

/// How a card ended: approved, denied, expired, cancelled (its session went away first).
pub struct Answer {
    pub outcome: &'static str,
    /// The option the user picked on a permission card ("chat" when a chat message settled it).
    pub option: Option<String>,
    pub note: Option<String>,
}

type Reply = (bool, Option<String>, Option<String>);

/// Resolves a card's owner (`worker` or thread id) into `(target_thread_id, target_log, is_direct_thread)`.
pub type CardTarget = Box<dyn Fn(Option<&str>) -> (Option<String>, Arc<EventLog>, bool) + Send + Sync>;

/// Notifies listeners when a card opens or settles for a target thread (None for Main).
pub type CardChange = Box<dyn Fn(Option<&str>) + Send + Sync>;

/// Active card metadata tracked while waiting for the user's answer.
struct PendingCard {
    thread: Option<String>,
    log: Arc<EventLog>,
    summary: String,
}

/// The open cards: each waits on the user's tap (or a chat message, for a thread's or dispatcher's own permission cards).
pub struct Approvals {
    events: Arc<EventLog>,
    waiting: Mutex<HashMap<String, oneshot::Sender<Reply>>>,
    /// Open permission cards that settle on a chat message: aid -> Some(thread_id) or None for Main.
    open: Mutex<HashMap<String, Option<String>>>,
    /// Active cards tracked by aid.
    pending: Mutex<HashMap<String, PendingCard>>,
    /// Resolves where a card belongs so project-thread cards stay out of Main's event log.
    pub target: OnceLock<CardTarget>,
    /// Invoked after a card opens or settles so thread listings refresh badges immediately.
    pub on_change: OnceLock<CardChange>,
    /// How long hold waits for the user: WAIT, or less in a test.
    pub wait: Mutex<Duration>,
    /// The pool, to tag a card with the swarm its worker belongs to; set by the wiring once both exist.
    pool: OnceLock<Weak<Pool>>,
}

impl Approvals {
    pub fn new(events: Arc<EventLog>) -> Approvals {
        Approvals {
            events,
            waiting: Mutex::default(),
            open: Mutex::default(),
            pending: Mutex::default(),
            target: OnceLock::new(),
            on_change: OnceLock::new(),
            wait: Mutex::new(WAIT),
            pool: OnceLock::new(),
        }
    }

    pub fn set_pool(&self, pool: &Arc<Pool>) {
        let _ = self.pool.set(Arc::downgrade(pool));
    }

    /// The swarm a worker belongs to, as (id, title); None for seimei or a worker in no swarm.
    fn swarm_of(&self, worker: Option<&str>) -> Option<(String, String)> {
        let pool = self.pool.get().and_then(Weak::upgrade)?;
        let w = pool.get(worker?)?;
        let rec = w.rec();
        let sid = rec.swarm.as_deref()?;
        let swarms = pool.swarms.get()?;
        let s = swarms.get(sid)?;
        Some((s.id, s.title))
    }

    /// Cards left open by a restart in Main's log: their tool calls died with the old sessions.
    pub fn startup(&self) {
        self.startup_log(&self.events);
    }

    /// Cards left open by a restart in the given event log: settles each with outcome "restart".
    pub fn startup_log(&self, log: &EventLog) {
        let mut seen = Vec::new();
        log.for_each_matching(0, None, Some(b"\"approval"), |ev| {
            let Some(kind) = ev["type"].as_str() else { return };
            if matches!(kind, "approval" | "approval_done") {
                seen.push((kind == "approval_done", ev["aid"].as_str().unwrap_or("").to_string()));
            }
        });
        let mut done = HashSet::new();
        for (is_done, aid) in seen.into_iter().rev() {
            if is_done {
                done.insert(aid);
            } else if !done.contains(&aid) {
                let _ = log.add(json!({"type": "approval_done", "aid": aid, "outcome": "restart"}));
            }
        }
    }

    /// The user's answer; false when the card is no longer open.
    pub fn decide(&self, aid: &str, approve: bool, option: Option<String>, note: Option<String>) -> bool {
        match self.waiting.lock().unwrap().remove(aid) {
            Some(tx) => tx.send((approve, option, note)).is_ok(),
            None => false,
        }
    }

    /// True while Main's own permission or question card waits for the user.
    pub fn dispatcher_open(&self) -> bool {
        self.open_for(None)
    }

    /// True while the given thread (or Main when None) has an open permission or question card of its own.
    pub fn open_for(&self, thread: Option<&str>) -> bool {
        self.open.lock().unwrap().values().any(|w| w.as_deref() == thread)
    }

    /// Count and newest summary of all pending approval/question/secret cards targeting `thread` (None for Main).
    pub fn pending_for(&self, thread: Option<&str>) -> (usize, Option<String>) {
        let map = self.pending.lock().unwrap();
        let mut count = 0usize;
        let mut label: Option<String> = None;
        for p in map.values() {
            if p.thread.as_deref() == thread {
                count += 1;
                if label.is_none() && !p.summary.is_empty() {
                    label = Some(p.summary.clone());
                }
            }
        }
        (count, label)
    }

    fn resolve(&self, worker: Option<&str>) -> (Option<String>, Arc<EventLog>, bool) {
        if let Some(f) = self.target.get() {
            f(worker)
        } else {
            (None, self.events.clone(), false)
        }
    }

    /// The user wrote in the chat while seimei's own permission card was open: that settles it as denied (seimei cannot read the message until its tool call ends).
    /// Like typing during a prompt in the terminal.
    pub fn chat(&self) {
        self.chat_for(None);
    }

    /// Settles open permission/question cards for the given owner (None for dispatcher, Some(id) for a side thread).
    pub fn chat_for(&self, worker: Option<&str>) {
        let mine: Vec<String> = self
            .open
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, w)| w.as_deref() == worker)
            .map(|(a, _)| a.clone())
            .collect();
        for aid in mine {
            self.decide(&aid, false, Some("chat".into()), None);
        }
    }

    /// Show an Approve/Deny card and wait for the user: approved, denied or expired.
    pub async fn hold(&self, what: Value, who: &str, worker: Option<&str>) -> &'static str {
        let wait = *self.wait.lock().unwrap();
        self.card(what, who, worker, Some(wait), None).await.outcome
    }

    /// Show a card and wait for the user, with an optional timeout and reminder push (`remind`).
    /// Dropping the future cancels the card.
    pub async fn card(
        &self,
        what: Value,
        who: &str,
        worker: Option<&str>,
        wait: Option<Duration>,
        remind: Option<Duration>,
    ) -> Answer {
        self.card_as(new_id(), what, who, worker, wait, remind).await
    }

    /// `card` under an id the caller made with new_id: a secret card's value is posted for that id.
    pub async fn card_as(
        &self,
        aid: String,
        what: Value,
        who: &str,
        worker: Option<&str>,
        wait: Option<Duration>,
        remind: Option<Duration>,
    ) -> Answer {
        let (target_thread, target_log, is_direct_thread) = self.resolve(worker);
        let summary = what["target"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|t| format!("wants to {}", chars(t, 120)))
            .or_else(|| what["action"].as_str().map(String::from))
            .unwrap_or_default();
        let (tx, mut rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(aid.clone(), tx);
        // Permission cards (with options) of Main or a project thread settle on a chat message in that thread.
        if what.get("options").is_some() && (worker.is_none() || is_direct_thread) {
            self.open.lock().unwrap().insert(aid.clone(), target_thread.clone());
        }
        self.pending.lock().unwrap().insert(
            aid.clone(),
            PendingCard { thread: target_thread.clone(), log: target_log.clone(), summary },
        );
        let mut ev = json!({"type": "approval", "aid": aid, "who": who, "worker": worker});
        if let Some(tid) = &target_thread {
            ev["thread"] = json!(tid);
        }
        // A card a swarm member raised wears the swarm's tag, so the pages show the [swarm: title] pill.
        if let Some((sid, title)) = self.swarm_of(worker) {
            ev["swarm_id"] = json!(sid);
            ev["swarm_title"] = json!(title);
        }
        for (k, v) in what.as_object().into_iter().flatten() {
            ev[k] = match v.as_str() {
                Some(s) => json!(chars(s, if k == "detail" { DETAIL } else { TARGET })),
                None => v.clone(),
            };
        }
        ev["expires"] = json!(wait.map(|w| now() + w.as_secs_f64()));
        let _ = target_log.add(ev);
        if let Some(cb) = self.on_change.get() {
            cb(target_thread.as_deref());
        }
        // Ends the card however the wait ends, also when the future is dropped.
        let mut guard = CardEnd { cards: self, aid: aid.clone(), what: &what, answer: None };
        // An answer before the reminder is the answer.
        let early = match remind {
            Some(r) => match tokio::time::timeout(r, &mut rx).await {
                Ok(got) => Some(got),
                Err(_) => {
                    let mut rem = json!({"type": "approval_remind", "aid": aid});
                    if let Some(tid) = &target_thread {
                        rem["thread"] = json!(tid);
                    }
                    self.events.flash(rem);
                    None
                }
            },
            None => None,
        };
        let got = match (early, wait) {
            (Some(got), _) => Some(got),
            (None, Some(w)) => tokio::time::timeout(w, &mut rx).await.ok(),
            (None, None) => Some((&mut rx).await),
        };
        let answer = match got {
            Some(Ok((approve, option, note))) => {
                Answer { outcome: if approve { "approved" } else { "denied" }, option, note }
            }
            Some(Err(_)) => Answer { outcome: "cancelled", option: None, note: None },
            None => Answer { outcome: "expired", option: None, note: None },
        };
        guard.answer = Some((answer.outcome, answer.option.clone(), answer.note.clone()));
        drop(guard);
        answer
    }
}

/// A new card id.
pub fn new_id() -> String {
    hex(&random_bytes(4))
}

/// Closes a card: forgets it and records how it ended (cancelled unless an answer was set).
struct CardEnd<'a> {
    cards: &'a Approvals,
    aid: String,
    what: &'a Value,
    answer: Option<(&'static str, Option<String>, Option<String>)>,
}

impl Drop for CardEnd<'_> {
    fn drop(&mut self) {
        self.cards.waiting.lock().unwrap().remove(&self.aid);
        self.cards.open.lock().unwrap().remove(&self.aid);
        let pending = self.cards.pending.lock().unwrap().remove(&self.aid);
        let (target_thread, target_log) = match pending {
            Some(p) => (p.thread, p.log),
            None => (None, self.cards.events.clone()),
        };
        let (outcome, option, note) = self.answer.take().unwrap_or(("cancelled", None, None));
        let mut ev = json!({"type": "approval_done", "aid": self.aid, "outcome": outcome});
        if let Some(tid) = &target_thread {
            ev["thread"] = json!(tid);
        }
        let label = (self.what["options"].as_array().into_iter().flatten())
            .find(|o| option.as_deref().is_some_and(|id| o["id"] == id))
            .and_then(|o| o["label"].as_str());
        if let Some(l) = label.filter(|_| outcome == "approved" && option.as_deref() != Some("once")) {
            ev["chosen"] = json!(l);
        }
        if let Some(n) = note {
            ev["note"] = json!(chars(&n, 2000));
        }
        if option.as_deref() == Some("chat") {
            ev["by"] = json!("chat");
        }
        let _ = target_log.add(ev);
        if let Some(cb) = self.cards.on_change.get() {
            cb(target_thread.as_deref());
        }
    }
}
