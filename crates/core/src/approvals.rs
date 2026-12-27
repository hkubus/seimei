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

/// Mirror callback invoked when a worker/thread-owned approval card is added or settled.
pub type CardMirror = Box<dyn Fn(&str, &Value) + Send + Sync>;

/// The open cards: each waits on the user's tap (or a chat message, for seimei's own permission cards).
pub struct Approvals {
    events: Arc<EventLog>,
    waiting: Mutex<HashMap<String, oneshot::Sender<Reply>>>,
    /// Open permission cards: id to the shikigami's or thread's id, or None for seimei's own.
    open: Mutex<HashMap<String, Option<String>>>,
    /// Owner worker/thread id for every open card, so approval_done mirrors to the same target.
    owners: Mutex<HashMap<String, String>>,
    /// Optional mirror hook that copies worker/thread cards into that thread's own event log.
    pub mirror: std::sync::OnceLock<CardMirror>,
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
            owners: Mutex::default(),
            mirror: OnceLock::new(),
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

    /// Cards left open by a restart: their tool calls died with the old sessions.
    pub fn startup(&self) {
        let mut seen = Vec::new();
        self.events.for_each_matching(0, None, Some(b"\"approval"), |ev| {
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
                self.events.add(json!({"type": "approval_done", "aid": aid, "outcome": "restart"}));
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

    /// True while one of seimei's own permission or question cards waits for the user.
    pub fn dispatcher_open(&self) -> bool {
        self.open.lock().unwrap().values().any(|w| w.is_none())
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
        let (tx, mut rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(aid.clone(), tx);
        // Permission cards (with options) of seimei itself settle on a chat message.
        if what.get("options").is_some() {
            self.open.lock().unwrap().insert(aid.clone(), worker.map(String::from));
        }
        if let Some(w) = worker {
            self.owners.lock().unwrap().insert(aid.clone(), w.to_string());
        }
        let mut ev = json!({"type": "approval", "aid": aid, "who": who, "worker": worker});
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
        self.events.add(ev.clone());
        if let (Some(w), Some(mirror)) = (worker, self.mirror.get()) {
            mirror(w, &ev);
        }
        // Ends the card however the wait ends, also when the future is dropped.
        let mut guard = CardEnd { cards: self, aid: aid.clone(), what: &what, answer: None };
        // An answer before the reminder is the answer.
        let early = match remind {
            Some(r) => match tokio::time::timeout(r, &mut rx).await {
                Ok(got) => Some(got),
                Err(_) => {
                    self.events.flash(json!({"type": "approval_remind", "aid": aid}));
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
        let owner = self.cards.owners.lock().unwrap().remove(&self.aid);
        let (outcome, option, note) = self.answer.take().unwrap_or(("cancelled", None, None));
        let mut ev = json!({"type": "approval_done", "aid": self.aid, "outcome": outcome});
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
        self.cards.events.add(ev.clone());
        if let (Some(w), Some(mirror)) = (owner.as_deref(), self.cards.mirror.get()) {
            mirror(w, &ev);
        }
    }
}
