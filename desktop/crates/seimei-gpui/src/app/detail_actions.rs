//! Workers, user sessions, side threads, and `#spage` detail page actions on SeimeiApp.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Window};
use seimei_client::api::ApiError;
use seimei_client::cache;
use seimei_client::format::{home_path, now_ms, now_secs};
use seimei_client::models::{DispatcherState, EventRecord, ThreadInfo, UserSessionInfo};
use serde_json::{Value, json};

use crate::app::chat_actions::media_prep::{MAX_FILE_BYTES, MAX_FILES};
use crate::runtime::await_task;
use crate::state::{
    ActiveSheet, ChatLane, DetailKind, DetailPageState, PendingAttachment, QuoteReply, RowMenuKind, Tab,
    ThreadChatCache, ThreadFormState,
};

use super::{SeimeiApp, collect_event_images, merge_json_object};

const SESSION_POLL_BUSY_MS: u64 = 2_500;
const SESSION_POLL_IDLE_MS: u64 = 15_000;
const SESSION_POLL_BACKOFF_MIN_MS: u64 = 4_000;
const SESSION_POLL_BACKOFF_MAX_MS: u64 = 30_000;
const SESSION_POLL_SOON_MS: u64 = 600;
const THREAD_SEEN_DEBOUNCE_MS: u64 = 800;
const STOP_RETRY_MS: u64 = 3_000;
const FLASH_CLEAR_MS: u64 = 1_400;

pub(super) fn cached_detail_events(events: &[EventRecord]) -> Arc<[EventRecord]> {
    let mut tail: Vec<EventRecord> =
        events.iter().rev().filter(|e| !is_pending_detail_event(e)).take(cache::KEEP_CHAT).cloned().collect();
    tail.reverse();
    tail.into()
}

fn is_open_detail_target(detail: Option<&DetailPageState>, target: &str) -> bool {
    detail.is_some_and(|d| matches!(&d.kind, DetailKind::Worker(id) if id == target))
}

#[derive(Clone, Debug)]
enum DetailSnackAction {
    UndoArchive { kind: RowMenuKind, title: String, restore_archived: bool },
}

thread_local! {
    static PENDING_SNACK_ACTION: RefCell<Option<DetailSnackAction>> = const { RefCell::new(None) };
    static CID_SEQ: RefCell<u64> = const { RefCell::new(1) };
}

fn next_cid() -> String {
    let n = CID_SEQ.with(|c| {
        let mut v = c.borrow_mut();
        let cur = *v;
        *v = cur.wrapping_add(1);
        cur
    });
    format!("gpui-{}-{n}", now_ms())
}

fn set_pending_snack_action(act: Option<DetailSnackAction>) {
    PENDING_SNACK_ACTION.with(|slot| *slot.borrow_mut() = act);
}

fn take_pending_snack_action() -> Option<DetailSnackAction> {
    PENDING_SNACK_ACTION.with(|slot| slot.borrow_mut().take())
}

enum SessionPollOutcome {
    Data(Value, bool),
    NotFound,
    Error(String),
}

fn json_cursor_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn is_cursor_shrunk(prev: Option<&str>, next: Option<&str>) -> bool {
    match (prev.and_then(|s| s.parse::<u64>().ok()), next.and_then(|s| s.parse::<u64>().ok())) {
        (Some(p), Some(n)) => n < p,
        _ => false,
    }
}

fn session_poll_interval_ms(resp: &Value) -> u64 {
    let status = resp["session"]["status"].as_str().or_else(|| resp["session"]["state"].as_str()).unwrap_or("");
    let is_busy = matches!(status, "busy" | "running") || !resp["doing"].is_null();
    if is_busy { SESSION_POLL_BUSY_MS } else { SESSION_POLL_IDLE_MS }
}

/// Stable storage key for per-page drafts (`detail_drafts`) and bounded page cache (`keep`).
pub(crate) fn detail_storage_key(kind: &DetailKind) -> String {
    match kind {
        DetailKind::Worker(id) => format!("worker:{id}"),
        DetailKind::Session(pid) => format!("session:{pid}"),
    }
}

/// Computes the dynamic composer placeholder matching `web/agents.js` (22-char name cap).
pub(crate) fn detail_composer_placeholder(detail: &DetailPageState, name: &str) -> String {
    match &detail.kind {
        DetailKind::Worker(_) => {
            if detail.meta["state"].as_str() == Some("asking") {
                "Your answer".into()
            } else {
                format!("Message {}", truncate_chars(name, 22))
            }
        }
        DetailKind::Session(_) => {
            if detail.ask.as_ref().is_some_and(|a| a["answerable"].as_bool().unwrap_or(false)) {
                "Your answer".into()
            } else {
                format!("Message {}", truncate_chars(name, 22))
            }
        }
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "agent".into();
    }
    let count = trimmed.chars().count();
    if count <= max {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        out.push('\u{2026}');
        out
    }
}

/// Computes whether a session composer is blocked (unreachable, non-answerable question, or non-question waiting).
pub(crate) fn detail_blocked(detail: &DetailPageState, sess: Option<&UserSessionInfo>) -> Option<String> {
    if !matches!(detail.kind, DetailKind::Session(_)) {
        return None;
    }
    let reach = detail.meta["reach"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| sess.and_then(|s| s.reach.as_deref()).filter(|s| !s.is_empty()));
    let via = detail.meta["via"].as_str().or_else(|| sess.and_then(|s| s.via.as_deref()));
    let has_ask = detail.ask.is_some();
    let ask_answerable = detail.ask.as_ref().is_some_and(|a| a["answerable"].as_bool().unwrap_or(false));

    if let Some(r) = reach
        && (!matches!(via, Some("seimei" | "job")) || has_ask)
    {
        return Some(r.to_string());
    }
    if has_ask && !ask_answerable {
        return Some("Answer this question on the server.".into());
    }
    let status = detail.meta["status"]
        .as_str()
        .or_else(|| detail.meta["state"].as_str())
        .or_else(|| sess.map(|s| s.state.as_str()))
        .unwrap_or("");
    let is_question =
        detail.meta["question"].as_bool().unwrap_or(false) || sess.is_some_and(|s| s.question || s.ask.is_some());
    if status.starts_with("waiting") && !is_question && !has_ask {
        let wt = detail.meta["waiting_text"]
            .as_str()
            .or_else(|| sess.and_then(|s| s.waiting_text.as_deref()))
            .filter(|s| !s.is_empty())
            .unwrap_or("Waiting on the server.");
        return Some(wt.to_string());
    }
    None
}

fn make_pending_user_event(
    cid: &str,
    text: &str,
    attachments: &[PendingAttachment],
    quote: Option<&QuoteReply>,
) -> EventRecord {
    let files: Vec<Value> =
        attachments.iter().filter_map(|a| a.upload_id.as_ref().map(|id| json!({ "id": id, "name": a.name }))).collect();
    let img_names: Vec<String> = attachments.iter().filter(|a| a.image_b64.is_some()).map(|a| a.name.clone()).collect();
    let raw_atts: Vec<Value> = attachments
        .iter()
        .map(|a| json!({ "name": a.name, "upload_id": a.upload_id, "image_b64": a.image_b64 }))
        .collect();
    let mut obj = json!({
        "id": format!("pending:{cid}"),
        "type": "user",
        "t": now_secs(),
        "text": text,
        "cid": cid,
        "__pending": true,
        "__attachments": raw_atts,
    });
    if !files.is_empty() {
        obj["files"] = Value::Array(files);
    }
    if !img_names.is_empty() {
        obj["__pending_images"] = json!(img_names);
    }
    if let Some(q) = quote {
        obj["quote"] = json!(q.preview);
        obj["__reply_id"] = json!(q.event_id);
        obj["__reply_lane"] = json!(q.lane);
    }
    EventRecord::from_value(obj).expect("pending event builds")
}

/// Returns true when an event in `DetailPageState.events` is a local optimistic pending bubble.
pub(crate) fn is_pending_detail_event(ev: &EventRecord) -> bool {
    ev.extra.get("__pending").and_then(Value::as_bool).unwrap_or(false)
}

fn merge_session_events(existing: &mut Vec<EventRecord>, incoming: Vec<EventRecord>, reset: bool) -> bool {
    if reset {
        *existing = incoming;
        return true;
    }
    if incoming.is_empty() {
        return false;
    }
    let mut index: HashMap<String, usize> = HashMap::with_capacity(existing.len());
    for (i, e) in existing.iter().enumerate() {
        let k = e.id_key().into_owned();
        if !k.is_empty() {
            index.insert(k, i);
        }
    }
    for ev in incoming {
        let key = ev.id_key().into_owned();
        if !key.is_empty()
            && let Some(&idx) = index.get(&key)
        {
            existing[idx] = ev;
            continue;
        }
        let idx = existing.len();
        if !key.is_empty() {
            index.insert(key, idx);
        }
        existing.push(ev);
    }
    true
}

/// Merges one or more worker/thread events into `existing`, keeping numeric IDs sorted,
/// updating in-place on matching ID or `replaces`, and dropping resolved pending bubbles.
fn merge_worker_thread_events(existing: &mut Vec<EventRecord>, incoming: Vec<EventRecord>) -> bool {
    if incoming.is_empty() {
        return false;
    }
    // O(1) append fast path for a single new numeric event with no pending bubbles at the tail.
    if incoming.len() == 1 {
        let ev = &incoming[0];
        let tail_pending = existing.last().is_some_and(is_pending_detail_event);
        let last_id = existing.last().filter(|e| !is_pending_detail_event(e)).map(|e| e.id).unwrap_or(0);
        let ordered_tail = existing.is_empty() || (last_id > 0 && !tail_pending);
        if !tail_pending && ordered_tail && ev.replaces.is_none() && ev.id > 0 && ev.id > last_id {
            existing.push(incoming.into_iter().next().expect("single incoming event"));
            return true;
        }
    }
    let mut by_id: HashMap<u64, usize> = HashMap::with_capacity(existing.len());
    let mut max_id = 0u64;
    let mut has_pending = false;
    for (i, e) in existing.iter().enumerate() {
        if is_pending_detail_event(e) {
            has_pending = true;
        } else if e.id > 0 {
            by_id.insert(e.id, i);
            if e.id > max_id {
                max_id = e.id;
            }
        }
    }
    let mut changed = false;
    let mut needs_sort = has_pending;
    for ev in incoming {
        // Remove matching optimistic pending bubble when server echoes user event.
        if ev.kind == "user" && has_pending {
            let cid = ev.cid.as_deref();
            let txt = ev.text.as_deref().unwrap_or("").trim();
            if let Some(pos) = existing.iter().position(|e| {
                if !is_pending_detail_event(e) {
                    return false;
                }
                if cid.is_some() && e.cid.as_deref() == cid {
                    return true;
                }
                !txt.is_empty() && e.text.as_deref().unwrap_or("").trim() == txt
            }) {
                existing.remove(pos);
                by_id.clear();
                for (i, e) in existing.iter().enumerate() {
                    if !is_pending_detail_event(e) && e.id > 0 {
                        by_id.insert(e.id, i);
                    }
                }
                has_pending = existing.iter().any(is_pending_detail_event);
            }
        }
        if let Some(rep) = ev.replaces
            && let Some(&idx) = by_id.get(&rep)
        {
            let new_id = ev.id;
            existing[idx] = ev;
            if new_id > 0 && new_id != rep {
                by_id.remove(&rep);
                by_id.insert(new_id, idx);
                needs_sort = true;
            }
            changed = true;
            continue;
        }
        if ev.id > 0
            && let Some(&idx) = by_id.get(&ev.id)
        {
            existing[idx] = ev;
            changed = true;
            continue;
        }
        if ev.id > 0 {
            if ev.id < max_id {
                needs_sort = true;
            } else {
                max_id = ev.id;
            }
            by_id.insert(ev.id, existing.len());
        } else {
            needs_sort = true;
        }
        existing.push(ev);
        changed = true;
    }
    if needs_sort {
        // Keep server-assigned numeric IDs ordered while keeping local pending bubbles at the end.
        existing.sort_by_key(|e| {
            if is_pending_detail_event(e) {
                (1u8, u64::MAX)
            } else if e.id > 0 {
                (0u8, e.id)
            } else {
                (0u8, u64::MAX - 1)
            }
        });
    }
    changed
}

#[cfg(test)]
fn prepend_earlier_events(existing: &mut Vec<EventRecord>, older: Vec<EventRecord>) -> usize {
    if older.is_empty() {
        return 0;
    }
    let have: std::collections::HashSet<u64> = existing.iter().filter(|e| e.id > 0).map(|e| e.id).collect();
    let mut added: Vec<EventRecord> = older.into_iter().filter(|e| e.id == 0 || !have.contains(&e.id)).collect();
    let count = added.len();
    if count == 0 {
        return 0;
    }
    added.append(existing);
    *existing = added;
    existing.sort_by_key(|e| if is_pending_detail_event(e) { (1u8, u64::MAX) } else { (0u8, e.id) });
    count
}

fn derive_project_key(cwd: &str, name: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches('/');
    if !trimmed.is_empty() && trimmed != "~" {
        let is_home_root = trimmed.starts_with("/home/") && trimmed.matches('/').count() == 2;
        if !is_home_root && let Some(base) = trimmed.rsplit('/').next().filter(|s| !s.is_empty()) {
            return base.to_string();
        }
    }
    name.trim().to_string()
}

fn first_numeric_event_id(events: &[EventRecord]) -> u64 {
    events.iter().filter(|e| !is_pending_detail_event(e) && e.id > 0).map(|e| e.id).min().unwrap_or(0)
}

fn last_numeric_event_id(events: &[EventRecord]) -> u64 {
    events.iter().filter(|e| !is_pending_detail_event(e) && e.id > 0).map(|e| e.id).max().unwrap_or(0)
}

fn parse_events(v: &Value) -> Vec<EventRecord> {
    v["events"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
        .unwrap_or_default()
}

impl SeimeiApp {
    /// Splits SSE/history live open threads (`list`) from `/api/threads` full history (`threads`) without clobbering either.
    pub fn apply_threads_value(&mut self, v: &Value) -> bool {
        let mut changed = false;
        if let Some(items) = v.get("list").and_then(Value::as_array) {
            let next: Vec<ThreadInfo> =
                items.iter().filter_map(|x| serde_json::from_value::<ThreadInfo>(x.clone()).ok()).collect();
            if self.state.threads != next {
                self.state.threads = next;
                changed = true;
            }
            if let Some(n) = v.get("archived").and_then(Value::as_u64) {
                let next_count = n as usize;
                if self.state.threads_archived_count != next_count {
                    self.state.threads_archived_count = next_count;
                    changed = true;
                }
            }
        }
        if let Some(items) = v.get("threads").and_then(Value::as_array) {
            let next: Vec<ThreadInfo> =
                items.iter().filter_map(|x| serde_json::from_value::<ThreadInfo>(x.clone()).ok()).collect();
            if self.state.threads_all != next {
                self.state.threads_all = next;
                changed = true;
            }
            if let Some(cwd) = v.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let next_cwd = Some(cwd.to_string());
                if self.state.threads_last_cwd != next_cwd {
                    self.state.threads_last_cwd = next_cwd;
                    changed = true;
                }
            }
            let next_count = if let Some(n) = v.get("archived").and_then(Value::as_u64) {
                n as usize
            } else {
                self.state.threads_all.iter().filter(|t| t.archived).count()
            };
            if self.state.threads_archived_count != next_count {
                self.state.threads_archived_count = next_count;
                changed = true;
            }
        }
        if v.get("defaults").is_some_and(Value::is_object) {
            let next = v["defaults"].clone();
            if self.state.threads_defaults.as_ref() != Some(&next) {
                self.state.threads_defaults = Some(next);
                changed = true;
            }
        }
        if let Some(arr) = v.get("recent_cwds").and_then(Value::as_array) {
            let next: Vec<String> =
                arr.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(String::from).collect();
            if self.state.threads_recent_cwds != next {
                self.state.threads_recent_cwds = next;
                changed = true;
            }
        }
        if let Some(arr) = v.get("projects").and_then(Value::as_array) {
            let next: Vec<crate::state::ProjectSuggestion> = arr
                .iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?.trim().to_string();
                    if name.is_empty() {
                        return None;
                    }
                    let cwd = p["cwd"].as_str().filter(|s| !s.is_empty()).map(String::from);
                    let has_thread = p["has_thread"].as_bool().unwrap_or(false);
                    Some(crate::state::ProjectSuggestion { name, cwd, has_thread })
                })
                .collect();
            if self.state.threads_projects != next {
                self.state.threads_projects = next;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn sync_derived_thread_project(&mut self, cx: &mut Context<Self>) {
        if self.state.thread_form.project_touched {
            return;
        }
        let name = self.thread_name_input.read(cx).value().to_string();
        let cwd = self.thread_cwd_input.read(cx).value().to_string();
        let derived = derive_project_key(&cwd, &name);
        self.thread_project_input.update(cx, |i, cx| i.set_value(derived, cx));
    }

    /// Saves the currently active conversation (Main or project thread) back into its cache slot.
    fn park_active_conversation(&mut self, cx: &mut Context<Self>) {
        self.flush_chat_draft_now(cx);
        let mut snapshot = ThreadChatCache {
            events: std::mem::take(&mut self.state.events),
            last_id: self.state.last_id,
            session: std::mem::take(&mut self.state.session),
            live_main: std::mem::take(&mut self.state.live_main),
            live_streams: std::mem::take(&mut self.state.live_streams),
            pending_messages: std::mem::take(&mut self.state.pending_messages),
            has_more: self.state.chat_has_more,
            contiguous_floor: self.state.chat_contiguous_floor,
        };
        if let Some(prev_tid) = self.state.active_thread.clone() {
            self.flush_eviction_candidate_if_dirty(&prev_tid);
            self.state.cache_thread(prev_tid, snapshot);
        } else {
            if crate::state::trim_events_tail(
                &mut snapshot.events,
                crate::state::MAX_RETAINED_EVENTS,
                &self.state.approval_outcomes,
                &mut snapshot.contiguous_floor,
            ) {
                snapshot.has_more = true;
            }
            self.state.main_cache = snapshot;
        }
    }

    fn flush_eviction_candidate_if_dirty(&mut self, incoming_tid: &str) {
        if self.state.thread_caches.len() >= crate::state::MAX_THREAD_CACHES
            && !self.state.thread_caches.contains_key(incoming_tid)
            && let Some(oldest) = self.state.thread_cache_order.front().cloned()
        {
            self.flush_dirty_page_key_async(&format!("thread:{oldest}"));
        }
    }

    fn set_tasks_project_filter(&mut self, project: Option<String>) {
        let cleaned = project.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if self.state.tasks_project_filter == cleaned {
            return;
        }
        self.state.tasks_show_all_projects = cleaned.is_none();
        if let Some(p) = &cleaned {
            self.state.open_projects.insert(p.clone());
        }
        self.state.tasks_project_filter = cleaned;
    }

    /// Switches the primary Chat/Trajectory/Tasks shell between Main (`None`) and a project thread (`Some(tid)`).
    pub fn select_thread(
        &mut self,
        target: Option<String>,
        _focus_composer: bool,
        goto: Option<(ChatLane, u64)>,
        cx: &mut Context<Self>,
    ) {
        if self.state.detail.is_some() {
            self.close_detail(cx);
        }
        if self.state.open_swarm_id.is_some() {
            self.close_swarm_detail(cx);
        }
        self.state.drawer_open = false;
        self.state.agent_row_menu = None;
        self.state.chat_context_menu = None;
        self.state.tab = Tab::Chat;

        let switched_thread = self.state.active_thread != target;
        if switched_thread {
            self.park_active_conversation(cx);
            self.state.quote = None;
            self.state.attachments.clear();
            self.state.offscreen_ping = None;
            self.state.flash_event_id = None;
            self.state.flash_until = None;
            self.state.chat_missed = 0;
            self.state.chat_pinned = true;
            self.state.stop_pending = false;
            self.state.stop_retry_at = None;
            self.state.chat_loading_earlier = false;

            let next = match &target {
                None => std::mem::take(&mut self.state.main_cache),
                Some(tid) => {
                    if let Some(cached) = self.state.take_thread_cache(tid) {
                        cached
                    } else if let Some(cp) = cache::read_cached_page(&self.data_dir, &format!("thread:{tid}")) {
                        let last_id = last_numeric_event_id(&cp.events);
                        let has_more = first_numeric_event_id(&cp.events) > 1;
                        ThreadChatCache {
                            events: cp.events,
                            last_id,
                            session: DispatcherState::default(),
                            live_main: String::new(),
                            live_streams: Vec::new(),
                            pending_messages: Vec::new(),
                            has_more,
                            contiguous_floor: None,
                        }
                    } else {
                        ThreadChatCache { has_more: true, ..Default::default() }
                    }
                }
            };

            self.record_approval_outcomes(&next.events);
            let imgs = collect_event_images(&next.events);
            self.state.events = next.events;
            self.state.last_id = next.last_id;
            self.state.session = next.session;
            self.state.live_main = next.live_main;
            self.state.live_streams = next.live_streams;
            self.state.pending_messages = next.pending_messages;
            self.state.chat_has_more = next.has_more;
            self.state.chat_contiguous_floor = next.contiguous_floor;
            self.state.active_thread = target.clone();
            self.state.events_rev = self.state.events_rev.wrapping_add(1);
            self.restore_chat_draft(cx);
            if !imgs.is_empty() {
                self.prefetch_media(imgs, cx);
            }
        }

        if let Some((lane, _)) = goto {
            self.state.lane = lane;
            self.on_chat_lane_changed(lane, cx);
        } else if switched_thread && self.state.lane != ChatLane::Chat {
            self.state.lane = ChatLane::Chat;
            self.on_chat_lane_changed(ChatLane::Chat, cx);
        }

        let Some(tid) = target else {
            self.set_tasks_project_filter(None);
            self.state.unread = 0;
            self.sync_composer_placeholder(cx);
            self.update_presence(None);
            if let Some((lane, eid)) = goto {
                self.jump_to_search_chat_event(eid, lane == ChatLane::Trajectory, cx);
            } else {
                self.scroll_chat_to_bottom_soon(cx);
                self.scroll_traj_to_bottom_soon(cx);
            }
            cx.notify();
            return;
        };

        let proj = self.state.find_thread(&tid).and_then(|t| t.project.clone());
        self.set_tasks_project_filter(proj);
        for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
            if th.id == tid {
                th.unread = 0;
            }
        }
        self.sync_composer_placeholder(cx);
        self.update_presence(None);
        if goto.is_none() {
            self.scroll_chat_to_bottom_soon(cx);
            self.scroll_traj_to_bottom_soon(cx);
        }

        let Some(c) = self.client.clone() else {
            cx.notify();
            return;
        };
        self.state.thread_switch_gen = self.state.thread_switch_gen.wrapping_add(1);
        let switch_gen = self.state.thread_switch_gen;
        let after_cursor = (self.state.last_id > 0).then_some(self.state.last_id);
        let tid_req = tid.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.thread_history(&tid_req, None, after_cursor).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.thread_switch_gen != switch_gen || app.state.active_thread.as_deref() != Some(tid.as_str()) {
                return;
            }
            if let Ok(v) = res {
                app.apply_thread_history(&tid, v, true, after_cursor, goto, cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn refresh_active_thread(&mut self, cx: &mut Context<Self>) {
        let Some(tid) = self.state.active_thread.clone() else { return };
        let Some(c) = self.client.clone() else { return };
        let after = (self.state.last_id > 0).then_some(self.state.last_id);
        let tid_req = tid.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.thread_history(&tid_req, None, after).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.active_thread.as_deref() != Some(tid.as_str()) {
                return;
            }
            if let Ok(v) = res {
                app.apply_thread_history(&tid, v, false, after, None, cx);
            }
        });
    }

    fn apply_thread_history(
        &mut self,
        tid: &str,
        v: Value,
        is_switch: bool,
        after_cursor: Option<u64>,
        goto: Option<(ChatLane, u64)>,
        cx: &mut Context<Self>,
    ) {
        if v["thread"].is_object() {
            self.apply_updated_thread_row(tid, v["thread"].clone(), cx);
        }
        if v["state"].is_object()
            && let Ok(st) = serde_json::from_value::<DispatcherState>(v["state"].clone())
        {
            let was_busy = self.state.session.busy;
            self.state.session = st;
            self.on_chat_state_updated(was_busy, cx);
        }
        let incoming = parse_events(&v);
        let reset_flag = v["reset"].as_bool().unwrap_or(false);
        if !is_switch && incoming.is_empty() && !reset_flag {
            return;
        }
        self.record_approval_outcomes(&incoming);
        let imgs = collect_event_images(&incoming);
        if reset_flag {
            self.state.live_main.clear();
            self.state.live_streams.clear();
            self.state.chat_missed = 0;
            self.state.offscreen_ping = None;
            self.state.chat_contiguous_floor = None;
            self.state.events = incoming;
        } else if is_switch && after_cursor.is_none() {
            self.state.chat_contiguous_floor = None;
            self.state.events = incoming;
        } else {
            merge_worker_thread_events(&mut self.state.events, incoming);
        }
        let cap = if self.state.chat_pinned {
            crate::state::MAX_RETAINED_EVENTS
        } else {
            crate::state::MAX_SCROLLBACK_EVENTS
        };
        let trimmed = crate::state::trim_events_tail(
            &mut self.state.events,
            cap,
            &self.state.approval_outcomes,
            &mut self.state.chat_contiguous_floor,
        );
        let ev_last = last_numeric_event_id(&self.state.events);
        let server_last = v["last"].as_u64().unwrap_or(0).max(ev_last);
        self.state.last_id = if reset_flag { server_last } else { server_last.max(self.state.last_id) };
        if is_switch || reset_flag || trimmed {
            self.state.chat_has_more = trimmed || first_numeric_event_id(&self.state.events) > 1;
        }
        self.state.events_rev = self.state.events_rev.wrapping_add(1);
        self.mark_page_cache_dirty(format!("thread:{tid}"), cx);
        if self.state.last_id > 0 {
            self.schedule_thread_seen(tid.to_string(), self.state.last_id, cx);
        }
        if !imgs.is_empty() {
            self.prefetch_media(imgs, cx);
        }
        if is_switch {
            if let Some((lane, eid)) = goto {
                self.jump_to_search_chat_event(eid, lane == ChatLane::Trajectory, cx);
            } else {
                self.scroll_chat_to_bottom_soon(cx);
                self.scroll_traj_to_bottom_soon(cx);
            }
        }
        cx.notify();
    }

    /// Applies one live SSE `"w"` sub-event belonging to project thread `tid`.
    /// Returns true when the active view changed and needs a render pass.
    pub(crate) fn on_thread_stream_event(&mut self, tid: &str, v: &Value, cx: &mut Context<Self>) -> bool {
        let raw_ev = v.get("ev").or_else(|| v.get("event"));
        let Some(rec) = raw_ev.and_then(|e| EventRecord::from_value(e.clone())) else {
            return false;
        };
        self.record_approval_outcomes(std::slice::from_ref(&rec));
        if self.state.active_thread.as_deref() == Some(tid) {
            if rec.id > 0 && rec.id <= self.state.last_id && rec.replaces.is_none() {
                return false;
            }
            if rec.id > self.state.last_id {
                self.state.last_id = rec.id;
            }
            if rec.kind == "user"
                && let Some(cid) = rec.cid.as_deref()
            {
                self.state.pending_messages.retain(|p| p.cid != cid);
            }
            if rec.kind == "assistant" {
                self.clear_matching_live_stream(&rec);
            }
            let imgs = collect_event_images(std::slice::from_ref(&rec));
            if !imgs.is_empty() {
                self.prefetch_media(imgs, cx);
            }
            let rec_id = rec.id;
            let replace_idx = rec.replaces.and_then(|rep| self.state.events.iter().rposition(|e| e.id == rep));
            let replaced_in_place = replace_idx.is_some();
            self.on_chat_event_added(&rec, replaced_in_place, cx);
            if let Some(idx) = replace_idx {
                self.state.events[idx] = rec;
            } else {
                self.state.events.push(rec);
            }
            let cap = if self.state.chat_pinned {
                crate::state::MAX_RETAINED_EVENTS
            } else {
                crate::state::MAX_SCROLLBACK_EVENTS
            };
            if crate::state::trim_events_tail(
                &mut self.state.events,
                cap,
                &self.state.approval_outcomes,
                &mut self.state.chat_contiguous_floor,
            ) {
                self.state.chat_has_more = true;
            }
            self.state.events_rev = self.state.events_rev.wrapping_add(1);
            self.mark_page_cache_dirty(format!("thread:{tid}"), cx);
            if rec_id > 0 {
                self.schedule_thread_seen(tid.to_string(), rec_id, cx);
            }
            true
        } else {
            self.flush_eviction_candidate_if_dirty(tid);
            let _ = self.state.touch_thread_cache(tid);
            let Some(entry) = self.state.thread_caches.get_mut(tid) else {
                return false;
            };
            if rec.id > 0 && rec.id <= entry.last_id && rec.replaces.is_none() {
                return false;
            }
            if rec.id > entry.last_id {
                entry.last_id = rec.id;
            }
            if let Some(rep) = rec.replaces {
                if let Some(slot) = entry.events.iter_mut().rev().find(|e| e.id == rep) {
                    *slot = rec;
                } else {
                    entry.events.push(rec);
                }
            } else {
                entry.events.push(rec);
            }
            if crate::state::trim_events_tail(
                &mut entry.events,
                crate::state::MAX_RETAINED_EVENTS,
                &self.state.approval_outcomes,
                &mut entry.contiguous_floor,
            ) {
                entry.has_more = true;
            }
            self.mark_page_cache_dirty(format!("thread:{tid}"), cx);
            false
        }
    }

    /// Opens the setup modal for creating a new persistent per-project thread.
    pub fn open_create_thread_sheet(&mut self, cx: &mut Context<Self>) {
        self.refresh_threads(cx);
        let def = self.state.threads_defaults.as_ref();
        let harness =
            def.and_then(|d| d["harness"].as_str()).or(self.state.session.harness.as_deref()).unwrap_or("").to_string();
        let model = def.and_then(|d| d["model"].as_str()).unwrap_or("").to_string();
        let effort = def.and_then(|d| d["effort"].as_str()).unwrap_or("high").to_string();
        let mode = def.and_then(|d| d["mode"].as_str()).unwrap_or("default").to_string();

        self.state.thread_form = ThreadFormState {
            editing_id: None,
            icon: None,
            harness,
            model,
            effort,
            mode,
            project_touched: false,
            options_open: false,
            submitting: false,
            error: None,
        };
        self.thread_name_input.update(cx, |i, cx| i.clear(cx));
        self.thread_cwd_input.update(cx, |i, cx| i.clear(cx));
        self.thread_project_input.update(cx, |i, cx| i.clear(cx));
        self.thread_instructions_input.update(cx, |i, cx| i.clear(cx));
        self.state.drawer_open = false;
        self.open_sheet(ActiveSheet::CreateThread, cx);
    }

    pub fn open_thread_settings_sheet(&mut self, tid: String, cx: &mut Context<Self>) {
        self.state.agent_row_menu = None;
        self.open_sheet(ActiveSheet::ThreadSettings { thread_id: tid }, cx);
    }

    pub fn open_edit_thread_sheet(&mut self, tid: String, cx: &mut Context<Self>) {
        let Some(th) = self.state.find_thread(&tid).cloned() else { return };
        self.state.thread_form = ThreadFormState {
            editing_id: Some(tid.clone()),
            icon: th.icon,
            harness: th.harness.unwrap_or_default(),
            model: th.model.unwrap_or_default(),
            effort: th.effort.unwrap_or_default(),
            mode: th.mode.unwrap_or_else(|| "default".into()),
            project_touched: true,
            options_open: true,
            submitting: false,
            error: None,
        };
        self.thread_name_input.update(cx, |i, cx| i.set_value(th.name, cx));
        self.thread_cwd_input.update(cx, |i, cx| i.set_value(th.cwd.as_deref().map(home_path).unwrap_or_default(), cx));
        self.thread_project_input.update(cx, |i, cx| i.set_value(th.project.unwrap_or_default(), cx));
        self.thread_instructions_input.update(cx, |i, cx| i.set_value(th.instructions.unwrap_or_default(), cx));
        self.open_sheet(ActiveSheet::EditThread { thread_id: tid }, cx);
    }

    pub fn submit_thread_form(&mut self, cx: &mut Context<Self>) {
        if self.state.thread_form.submitting {
            return;
        }
        let cwd = self.thread_cwd_input.read(cx).value().trim().to_string();
        let project = self.thread_project_input.read(cx).value().trim().to_string();
        let raw_name = self.thread_name_input.read(cx).value().trim().to_string();
        let resolved_proj = if project.is_empty() { derive_project_key(&cwd, &raw_name) } else { project.clone() };
        let name = if raw_name.is_empty() { resolved_proj.clone() } else { raw_name };
        if name.is_empty() {
            self.state.thread_form.error = Some("Project or folder is required.".into());
            cx.notify();
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let instructions = self.thread_instructions_input.read(cx).value().trim().to_string();
        let form = self.state.thread_form.clone();
        let mode = if form.mode.is_empty() { "default".to_string() } else { form.mode.clone() };
        let effort = (!form.effort.is_empty()).then(|| form.effort.clone());
        let instructions_opt = (!instructions.is_empty()).then_some(instructions);
        let harness = (!form.harness.is_empty()).then(|| form.harness.clone());
        let model = (!form.model.is_empty()).then(|| form.model.clone());
        let clean_icon = form.icon.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);

        self.state.thread_form.submitting = true;
        self.state.thread_form.error = None;
        cx.notify();

        if let Some(tid) = form.editing_id {
            let req = seimei_client::models::ThreadPatchRequest {
                name: Some(name),
                cwd: Some(cwd),
                project: Some(resolved_proj),
                icon: Some(clean_icon.unwrap_or_default()),
                mode: Some(mode),
                harness,
                model,
                effort: Some(effort),
                instructions: Some(instructions_opt),
                ..Default::default()
            };
            let tid_req = tid.clone();
            let rx =
                self.runtime.dispatch(async move { c.thread_patch(&tid_req, &req).await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                app.state.thread_form.submitting = false;
                match res {
                    Ok(v) => {
                        let row = if v["thread"].is_object() { v["thread"].clone() } else { v };
                        app.apply_updated_thread_row(&tid, row, cx);
                        app.open_thread_settings_sheet(tid, cx);
                    }
                    Err(e) => {
                        app.state.thread_form.error = Some(e);
                        cx.notify();
                    }
                }
            });
        } else {
            let req = seimei_client::models::ThreadCreateRequest {
                name,
                cwd,
                project: resolved_proj,
                icon: clean_icon,
                mode,
                harness,
                model,
                effort,
                instructions: instructions_opt,
            };
            let rx =
                self.runtime.dispatch(async move { c.thread_create_request(&req).await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                app.state.thread_form.submitting = false;
                match res {
                    Ok(v) => {
                        app.state.sheet = None;
                        if let Ok(info) = serde_json::from_value::<ThreadInfo>(v["thread"].clone()) {
                            let new_id = info.id.clone();
                            app.state.threads.retain(|t| t.id != new_id);
                            app.state.threads.insert(0, info.clone());
                            app.state.threads_all.retain(|t| t.id != new_id);
                            app.state.threads_all.insert(0, info);
                            app.select_thread(Some(new_id), true, None, cx);
                        }
                        cx.notify();
                    }
                    Err(e) => {
                        app.state.thread_form.error = Some(e);
                        cx.notify();
                    }
                }
            });
        }
    }

    pub fn patch_thread_icon(&mut self, tid: String, icon: Option<String>, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let prev = self.state.find_thread(&tid).and_then(|t| t.icon.clone());
        let next_clean = icon.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
            if th.id == tid {
                th.icon = next_clean.clone();
            }
        }
        cx.notify();
        let req = seimei_client::models::ThreadPatchRequest {
            icon: Some(next_clean.unwrap_or_default()),
            ..Default::default()
        };
        let tid_req = tid.clone();
        let rx = self.runtime.dispatch(async move { c.thread_patch(&tid_req, &req).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(v) => {
                let row = if v["thread"].is_object() { v["thread"].clone() } else { v };
                app.apply_updated_thread_row(&tid, row, cx);
            }
            Err(e) => {
                for th in app.state.threads.iter_mut().chain(app.state.threads_all.iter_mut()) {
                    if th.id == tid {
                        th.icon = prev.clone();
                    }
                }
                app.show_snack(e, None, cx);
            }
        });
    }

    pub fn toggle_thread_pinned(&mut self, tid: String, pinned: bool, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.state.agent_row_menu = None;
        let tid_req = tid.clone();
        let rx = self.runtime.dispatch(async move {
            c.thread_update(&tid_req, json!({ "pinned": pinned })).await.map_err(|e| e.to_string())
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(v) => {
                let row = if v["thread"].is_object() { v["thread"].clone() } else { v };
                app.apply_updated_thread_row(&tid, row, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    pub fn rollover_thread(&mut self, tid: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.thread_rollover(&tid).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(v) => {
                app.state.sheet = None;
                let msg = v["text"].as_str().unwrap_or("Started a fresh session.").to_string();
                app.show_snack(msg, None, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    fn save_current_detail_draft(&mut self, cx: &Context<Self>) {
        let Some(kind) = self.state.detail.as_ref().map(|d| &d.kind) else { return };
        let key = detail_storage_key(kind);
        let text = self.detail_composer_input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.state.detail_drafts.remove(&key);
        } else {
            self.state.detail_drafts.insert(key, text);
        }
    }

    fn restore_detail_draft(&mut self, kind: &DetailKind, cx: &mut Context<Self>) {
        let key = detail_storage_key(kind);
        let saved = self.state.detail_drafts.get(&key).cloned().unwrap_or_default();
        self.detail_composer_input.update(cx, |i, cx| i.set_value(saved, cx));
    }

    fn sync_open_detail_placeholder(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.state.detail else { return };
        let name = detail.meta["name"].as_str().unwrap_or("");
        let ph = detail_composer_placeholder(detail, name);
        self.detail_composer_input.update(cx, |i, cx| i.set_placeholder(ph, cx));
    }

    fn mark_open_detail_cache_dirty(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.state.detail.as_ref().map(|d| detail_storage_key(&d.kind)) else { return };
        self.mark_page_cache_dirty(key, cx);
    }

    /// Evaluates whether `#spage` scroll handle is near the bottom and updates `detail.pinned`.
    pub(crate) fn is_detail_near_bottom(&self) -> bool {
        if crate::smooth_scroll::is_animating_to_bottom(crate::smooth_scroll::DETAIL) {
            return true;
        }
        let max_h: f32 = self.detail_scroll.max_offset().y.into();
        let off_y = crate::smooth_scroll::effective_offset_y(crate::smooth_scroll::DETAIL, &self.detail_scroll);
        let dist = (max_h + off_y).max(0.0);
        dist <= 120.0
    }

    /// Updates `detail.pinned` and clears missed counts immediately on wheel or trackpad scroll.
    pub(crate) fn sync_detail_scroll_pin(&mut self, cx: &mut Context<Self>) {
        let near_bottom = self.is_detail_near_bottom();
        if let Some(d) = &mut self.state.detail
            && (d.pinned != near_bottom || (near_bottom && d.missed > 0))
        {
            d.pinned = near_bottom;
            if near_bottom {
                d.missed = 0;
            }
            cx.notify();
        }
    }

    /// Computes whether a session composer is blocked (`P1-F10`).
    pub(crate) fn detail_blocked(detail: &DetailPageState, sess: Option<&UserSessionInfo>) -> Option<String> {
        detail_blocked(detail, sess)
    }

    /// Returns true when an event in `DetailPageState.events` is a local optimistic pending bubble.
    pub(crate) fn is_pending_detail_event(ev: &EventRecord) -> bool {
        is_pending_detail_event(ev)
    }

    pub fn jump_detail_to_latest(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail {
            d.pinned = true;
            d.missed = 0;
        }
        crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::DETAIL, &self.detail_scroll, cx);
        cx.notify();
    }

    /// Closes `#spage`, persists its draft, cancels session polling, and invalidates in-flight loads.
    pub(crate) fn close_detail(&mut self, cx: &mut Context<Self>) {
        crate::smooth_scroll::cancel(crate::smooth_scroll::DETAIL);
        crate::smooth_scroll::cancel(crate::smooth_scroll::DIFF);
        self.save_current_detail_draft(cx);
        if let Some(key) = self.state.detail.as_ref().map(|d| detail_storage_key(&d.kind)) {
            self.flush_dirty_page_key_async(&key);
        }
        self.session_poll_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.detail = None;
        self.update_presence(None);
        cx.notify();
    }

    /// Wakes the managed session poll loop when an SSE `SessionEvent` matches the open session.
    pub(crate) fn on_session_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        if !self.host.current_presence().focused {
            return;
        }
        let Some(DetailPageState { kind: DetailKind::Session(pid), .. }) = &self.state.detail else {
            return;
        };
        let pid = *pid;
        let event_pid = v["pid"].as_u64().or_else(|| v["pid"].as_str().and_then(|s| s.parse::<u64>().ok()));
        if event_pid.is_none_or(|p| p == pid) {
            self.start_session_poll_loop(pid, false, cx);
        }
    }

    /// Handles live SSE `WorkerEvent` for open worker detail with ID-gap backfill, sort, and scroll pinning.
    /// Returns true when the open detail page changed and needs a render pass.
    pub(crate) fn on_worker_event(&mut self, v: &Value, cx: &mut Context<Self>) -> bool {
        let target = v["worker"].as_str().or_else(|| v["id"].as_str()).unwrap_or("");
        let raw_ev = v.get("ev").or_else(|| v.get("event"));
        let Some(ev_rec) = raw_ev.and_then(|e| EventRecord::from_value(e.clone())) else {
            return false;
        };
        let mut dirty = self.record_approval_outcomes(std::slice::from_ref(&ev_rec));

        let pinned_now = self.is_detail_near_bottom();
        let mut prefetch = Vec::new();
        let mut backfill: Option<(DetailKind, u64)> = None;
        let mut should_scroll = false;
        let mut cache_changed = false;
        let matches = is_open_detail_target(self.state.detail.as_ref(), target);

        if let Some(detail) = &mut self.state.detail
            && matches
        {
            dirty = true;
            detail.pinned = pinned_now;
            let prev_last = last_numeric_event_id(&detail.events);
            let has_gap = ev_rec.id > 0 && prev_last > 0 && ev_rec.id > prev_last + 1;
            if matches!(ev_rec.kind.as_str(), "assistant" | "tool" | "update" | "system" | "approval") {
                detail.live.clear();
            }
            prefetch.extend(collect_event_images(std::slice::from_ref(&ev_rec)));
            let kind_clone = detail.kind.clone();
            if merge_worker_thread_events(&mut detail.events, vec![ev_rec]) {
                let cap =
                    if detail.pinned { crate::state::MAX_RETAINED_EVENTS } else { crate::state::MAX_SCROLLBACK_EVENTS };
                if crate::state::trim_events_tail(
                    &mut detail.events,
                    cap,
                    &self.state.approval_outcomes,
                    &mut detail.contiguous_floor,
                ) {
                    detail.has_more = true;
                }
                cache_changed = true;
                if detail.pinned {
                    detail.missed = 0;
                    should_scroll = true;
                } else {
                    detail.missed = detail.missed.saturating_add(1);
                }
                if has_gap {
                    backfill = Some((kind_clone, prev_last));
                }
            }
        }
        if should_scroll {
            crate::smooth_scroll::follow_bottom(crate::smooth_scroll::DETAIL, &self.detail_scroll);
        }
        if !prefetch.is_empty() {
            self.prefetch_media(prefetch, cx);
        }
        if let Some((kind, after)) = backfill {
            self.fetch_detail_after(kind, after, cx);
        }
        if cache_changed {
            self.mark_open_detail_cache_dirty(cx);
        }
        dirty
    }

    /// Handles live SSE `WorkerDelta` for open worker detail respecting scroll-pin state.
    pub(crate) fn on_worker_delta(&mut self, worker: &str, text: &str, _cx: &mut Context<Self>) -> bool {
        if text.is_empty() {
            return false;
        }
        let pinned_now = self.is_detail_near_bottom();
        let mut should_scroll = false;
        let mut dirty = false;
        if let Some(detail) = &mut self.state.detail
            && matches!(&detail.kind, DetailKind::Worker(id) if id == worker)
        {
            detail.pinned = pinned_now;
            detail.live.push_str(text);
            should_scroll = detail.pinned;
            dirty = true;
        }
        if should_scroll {
            crate::smooth_scroll::follow_bottom(crate::smooth_scroll::DETAIL, &self.detail_scroll);
        }
        dirty
    }

    /// Syncs project filter and remote deletion when SSE pushes an updated `threads` snapshot.
    pub(crate) fn on_threads_sse_updated(&mut self, cx: &mut Context<Self>) {
        if self.state.drawer_archived_threads_open {
            self.refresh_threads(cx);
        }
        let Some(active_tid) = self.state.active_thread.clone() else { return };
        if let Some(th) = self.state.threads.iter().find(|t| t.id == active_tid) {
            let proj = th.project.clone();
            self.set_tasks_project_filter(proj);
            self.sync_composer_placeholder(cx);
            return;
        }
        // Thread disappeared from open SSE list: check server to distinguish remote archive vs delete.
        let Some(c) = self.client.clone() else { return };
        let tid = active_tid.clone();
        let rx = self.runtime.dispatch(async move {
            match c.thread_history(&tid, None, None).await {
                Ok(v) => Ok(Some(v)),
                Err(ApiError::NotFound) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.active_thread.as_deref() != Some(active_tid.as_str()) {
                return;
            }
            match res {
                Ok(Some(v)) => {
                    if v["thread"].is_object() {
                        app.apply_updated_thread_row(&active_tid, v["thread"].clone(), cx);
                    }
                }
                Ok(None) => {
                    app.select_thread(None, false, None, cx);
                    app.show_snack("Thread was deleted.".into(), None, cx);
                }
                Err(_) => {}
            }
        });
    }

    /// Incrementally refreshes the open detail page on SSE reconnect (`?after=` for worker, poll for session).
    pub(crate) fn refresh_open_detail_incremental(&mut self, cx: &mut Context<Self>) {
        let Some((kind, last_id)) =
            self.state.detail.as_ref().map(|d| (d.kind.clone(), last_numeric_event_id(&d.events)))
        else {
            return;
        };
        match kind {
            DetailKind::Worker(_) => {
                if last_id > 0 {
                    self.fetch_detail_after(kind, last_id, cx);
                } else {
                    self.retry_detail_load(cx);
                }
            }
            DetailKind::Session(pid) => self.start_session_poll_loop(pid, false, cx),
        }
    }

    fn fetch_detail_after(&mut self, kind: DetailKind, after: u64, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let open_gen = self.state.detail_open_gen;
        let kind_req = kind.clone();
        let rx = self.runtime.dispatch(async move {
            match kind_req {
                DetailKind::Worker(id) => c.worker_history(&id, None, Some(after)).await.map_err(|e| e.to_string()),
                DetailKind::Session(_) => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            let Ok(v) = res else { return };
            let events = parse_events(&v);
            app.record_approval_outcomes(&events);
            let imgs = collect_event_images(&events);
            let pinned_now = app.is_detail_near_bottom();
            let mut should_scroll = false;
            if let Some(detail) = &mut app.state.detail
                && detail.kind == kind
            {
                if v["worker"].is_object() {
                    merge_json_object(&mut detail.meta, v["worker"].clone());
                }
                let added = events.len();
                if merge_worker_thread_events(&mut detail.events, events) {
                    detail.pinned = pinned_now;
                    let cap = if detail.pinned {
                        crate::state::MAX_RETAINED_EVENTS
                    } else {
                        crate::state::MAX_SCROLLBACK_EVENTS
                    };
                    if crate::state::trim_events_tail(
                        &mut detail.events,
                        cap,
                        &app.state.approval_outcomes,
                        &mut detail.contiguous_floor,
                    ) {
                        detail.has_more = true;
                    }
                    if detail.pinned {
                        detail.missed = 0;
                        should_scroll = true;
                    } else {
                        detail.missed = detail.missed.saturating_add(added);
                    }
                }
            }
            if should_scroll {
                crate::smooth_scroll::follow_bottom(crate::smooth_scroll::DETAIL, &app.detail_scroll);
            }
            if !imgs.is_empty() {
                app.prefetch_media(imgs, cx);
            }
            app.mark_open_detail_cache_dirty(cx);
            cx.notify();
        });
    }

    /// Loads older worker history (`?before=first_id`) preserving scroll position.
    pub fn load_earlier_detail(&mut self, cx: &mut Context<Self>) {
        let Some((kind, first_id)) = self.state.detail.as_mut().and_then(|d| {
            if d.loading_earlier || !d.has_more || !matches!(d.kind, DetailKind::Worker(_)) {
                return None;
            }
            let fid = crate::state::earlier_before_cursor(&d.events, d.contiguous_floor).unwrap_or(0);
            if fid <= 1 {
                d.has_more = false;
                return None;
            }
            d.loading_earlier = true;
            Some((d.kind.clone(), fid))
        }) else {
            return;
        };
        let Some(c) = self.client.clone() else { return };
        let open_gen = self.state.detail_open_gen;
        let prev_max_h: f32 = self.detail_scroll.max_offset().y.into();
        let prev_off_y: f32 = self.detail_scroll.offset().y.into();
        let kind_req = kind.clone();
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            match kind_req {
                DetailKind::Worker(id) => c.worker_history(&id, Some(first_id), None).await.map_err(|e| e.to_string()),
                DetailKind::Session(_) => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            match res {
                Ok(v) => {
                    let older = parse_events(&v);
                    app.record_approval_outcomes(&older);
                    let imgs = collect_event_images(&older);
                    if let Some(detail) = &mut app.state.detail
                        && detail.kind == kind
                    {
                        detail.loading_earlier = false;
                        let (added, fetched_min) =
                            crate::state::merge_earlier_events(&mut detail.events, older, &mut detail.contiguous_floor);
                        let next_cursor =
                            crate::state::earlier_before_cursor(&detail.events, detail.contiguous_floor).unwrap_or(0);
                        detail.has_more = added > 0 && fetched_min.unwrap_or(0) > 1 && next_cursor > 1;
                    }
                    if !imgs.is_empty() {
                        app.prefetch_media(imgs, cx);
                    }
                    // Restore relative scroll position after layout grows above the viewport.
                    let scroll = app.detail_scroll.clone();
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_millis(16)).await;
                        let _ = weak.update(cx, |_, cx| {
                            let new_max_h: f32 = scroll.max_offset().y.into();
                            let delta = (new_max_h - prev_max_h).max(0.0);
                            if delta > 0.0 {
                                crate::smooth_scroll::cancel(crate::smooth_scroll::DETAIL);
                                scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(prev_off_y - delta)));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                }
                Err(e) => {
                    if let Some(detail) = &mut app.state.detail
                        && detail.kind == kind
                    {
                        detail.loading_earlier = false;
                    }
                    app.show_snack(e, None, cx);
                }
            }
        });
    }

    /// Debounced 800ms per-thread `thread_seen` sync with immediate optimistic unread clear.
    pub(crate) fn schedule_thread_seen(&mut self, tid: String, last_ev: u64, cx: &mut Context<Self>) {
        if last_ev == 0 {
            return;
        }
        if !self.host.current_presence().focused
            || self.state.tab != Tab::Chat
            || self.state.has_open_page()
            || self.state.active_thread.as_deref() != Some(tid.as_str())
        {
            return;
        }
        for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
            if th.id == tid {
                th.unread = 0;
            }
        }
        let target_ev = self.thread_seen_tasks.get(&tid).map(|(prev, _)| (*prev).max(last_ev)).unwrap_or(last_ev);
        let auth_gen_at_start = self.auth_gen;
        let tid_task = tid.clone();
        let task = cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(THREAD_SEEN_DEBOUNCE_MS)).await;
            let _ =
                weak.update(cx, |app, _| {
                    if app.thread_seen_tasks.get(&tid_task).is_some_and(|(ev, _)| *ev == target_ev) {
                        app.thread_seen_tasks.remove(&tid_task);
                    }
                    if app.auth_gen != auth_gen_at_start {
                        return;
                    }
                    if let Some(c) = app.client.clone() {
                        let tid_send = tid_task.clone();
                        drop(app.runtime.dispatch(async move {
                            c.thread_seen(&tid_send, target_ev).await.map_err(|e| e.to_string())
                        }));
                    }
                });
        });
        self.thread_seen_tasks.insert(tid, (target_ev, task));
    }

    /// Handles snackbar action clicks registered by detail actions (Undo archive).
    #[allow(dead_code)]
    pub(crate) fn handle_detail_snack_action(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(action) = take_pending_snack_action() else {
            return false;
        };
        self.state.snack = None;
        match action {
            DetailSnackAction::UndoArchive { kind, title, restore_archived } => {
                self.archive_target(kind, title, restore_archived, false, cx);
            }
        }
        true
    }

    pub fn open_priority_first_agent(&mut self, cx: &mut Context<Self>) {
        let src = if !self.state.workers.is_empty() { &self.state.workers } else { &self.state.workers_all };
        let mut candidates: Vec<(u8, f64, String)> = src
            .iter()
            .filter(|w| !w.archived && w.state != "released")
            .map(|w| {
                let rank = match w.state.as_str() {
                    "asking" => 0,
                    "running" | "starting" => 1,
                    _ => 2,
                };
                let ts = if w.updated > 0.0 { w.updated } else { w.created };
                (rank, ts, w.id.clone())
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
        if let Some((_, _, id)) = candidates.first() {
            self.open_worker_detail(id.clone(), cx);
        }
    }

    pub fn refresh_threads(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.threads().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Ok(v) = res
                && app.apply_threads_value(&v)
            {
                cx.notify();
            }
        });
    }

    pub fn refresh_workers(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.workers().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Ok(w) = res {
                app.state.workers_all = w;
                cx.notify();
            }
        });
    }

    /// Opens a worker or session detail page and flashes a specific event key (e.g. from Search).
    #[allow(dead_code)]
    pub fn open_detail_at_event(&mut self, kind: DetailKind, event_key: String, cx: &mut Context<Self>) {
        match kind {
            DetailKind::Worker(id) => self.open_worker_detail(id, cx),
            DetailKind::Session(pid) => self.open_session_detail(pid, cx),
        }
        if !event_key.is_empty()
            && let Some(d) = &mut self.state.detail
        {
            d.flash_key = Some(event_key.clone());
            let open_gen = self.state.detail_open_gen;
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_millis(FLASH_CLEAR_MS)).await;
                let _ = weak.update(cx, |app, cx| {
                    if app.state.detail_open_gen == open_gen
                        && let Some(d) = &mut app.state.detail
                        && d.flash_key.as_deref() == Some(event_key.as_str())
                    {
                        d.flash_key = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub fn open_worker_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        if let Some(key) = self.state.detail.as_ref().map(|d| detail_storage_key(&d.kind)) {
            self.flush_dirty_page_key_async(&key);
        }
        self.session_poll_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        let open_gen = self.state.detail_open_gen;
        self.state.drawer_open = false;
        self.state.open_swarm_id = None;
        self.state.agent_row_menu = None;

        let mut seed_meta = self
            .state
            .workers
            .iter()
            .chain(self.state.workers_all.iter())
            .find(|w| w.id == id)
            .and_then(|w| serde_json::to_value(w).ok())
            .unwrap_or(Value::Null);

        let kind = DetailKind::Worker(id.clone());
        let cache_key = detail_storage_key(&kind);
        let cached = cache::read_cached_page(&self.data_dir, &cache_key);
        let mut detail = DetailPageState::new(kind.clone(), cached.is_none(), seed_meta.clone());
        let mut after_cursor: Option<u64> = None;
        if let Some(cp) = cached {
            if cp.meta.is_object() {
                merge_json_object(&mut seed_meta, cp.meta);
                detail.meta = seed_meta;
            }
            let last_cached = last_numeric_event_id(&cp.events);
            if last_cached > 0 {
                after_cursor = Some(last_cached);
            }
            detail.has_more = first_numeric_event_id(&cp.events) > 1;
            detail.events = cp.events;
        }
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);

        let Some(c) = self.client.clone() else {
            if let Some(detail) = &mut self.state.detail {
                detail.loading = false;
                detail.error = Some("Not connected to server.".into());
            }
            cx.notify();
            return;
        };
        let wid = id.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.worker_history(&wid, None, after_cursor).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            let matches_open = app
                .state
                .detail
                .as_ref()
                .is_some_and(|d| matches!(&d.kind, DetailKind::Worker(open_id) if open_id == &id));
            if !matches_open {
                return;
            }
            match res {
                Ok(v) => {
                    let events = parse_events(&v);
                    app.record_approval_outcomes(&events);
                    let imgs = collect_event_images(&events);
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        detail.error = None;
                        merge_json_object(&mut detail.meta, v["worker"].clone());
                        if after_cursor.is_some() {
                            merge_worker_thread_events(&mut detail.events, events);
                        } else {
                            detail.contiguous_floor = None;
                            detail.events = events;
                        }
                        let trimmed = crate::state::trim_events_tail(
                            &mut detail.events,
                            crate::state::MAX_RETAINED_EVENTS,
                            &app.state.approval_outcomes,
                            &mut detail.contiguous_floor,
                        );
                        detail.has_more = trimmed || first_numeric_event_id(&detail.events) > 1;
                    }
                    app.sync_open_detail_placeholder(cx);
                    app.mark_open_detail_cache_dirty(cx);
                    app.prefetch_media(imgs, cx);
                    crate::smooth_scroll::scroll_to_bottom(crate::smooth_scroll::DETAIL, &app.detail_scroll);
                    cx.notify();
                }
                Err(e) => {
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        if detail.events.is_empty() {
                            detail.error = Some(e);
                        }
                    }
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn open_session_detail(&mut self, pid: u64, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        if let Some(key) = self.state.detail.as_ref().map(|d| detail_storage_key(&d.kind)) {
            self.flush_dirty_page_key_async(&key);
        }
        self.session_poll_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.drawer_open = false;
        self.state.open_swarm_id = None;
        self.state.agent_row_menu = None;

        let live_sess = self.state.sessions.iter().find(|s| s.pid == pid);
        let seed_meta = live_sess.and_then(|s| serde_json::to_value(s).ok()).unwrap_or(Value::Null);
        let seed_diff = live_sess.and_then(|s| s.diff.clone()).filter(|d| d.is_object());
        let seed_sid = live_sess.and_then(|s| s.session_id.clone());
        let seed_active = live_sess.and_then(|s| s.active);

        if let (Some(sid), Some(act)) = (seed_sid.as_deref(), seed_active)
            && self.prefs.mark_session_seen(sid, act)
        {
            self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
        }

        let kind = DetailKind::Session(pid);
        let cache_key = detail_storage_key(&kind);
        let cached = cache::read_cached_page(&self.data_dir, &cache_key);
        let mut detail = DetailPageState::new(kind.clone(), cached.is_none(), seed_meta);
        detail.diff = seed_diff;
        detail.session_id = seed_sid;
        detail.has_more = false;
        if let Some(cp) = cached {
            detail.events = cp.events;
        }
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);
        self.start_session_poll_loop(pid, false, cx);
        cx.notify();
    }

    /// Runs one single-flight polling loop for the open session `#spage`, replacing any prior poll task.
    pub(crate) fn start_session_poll_loop(&mut self, pid: u64, delay_soon: bool, cx: &mut Context<Self>) {
        self.session_poll_task = None;
        if !self.host.current_presence().focused {
            return;
        }
        let open_gen = self.state.detail_open_gen;
        let Some(client) = self.client.clone() else {
            if let Some(detail) = &mut self.state.detail
                && detail.kind == DetailKind::Session(pid)
            {
                detail.loading = false;
                detail.error = Some("Not connected to server.".into());
            }
            cx.notify();
            return;
        };
        let runtime = self.runtime.clone();

        self.session_poll_task = Some(cx.spawn(async move |weak, cx| {
            let mut backoff_ms = SESSION_POLL_BACKOFF_MIN_MS;
            if delay_soon {
                cx.background_executor().timer(Duration::from_millis(SESSION_POLL_SOON_MS)).await;
            }
            loop {
                let cursor_info = weak.update(cx, |app, _| {
                    if app.state.detail_open_gen != open_gen || !app.host.current_presence().focused {
                        return None;
                    }
                    let d = app.state.detail.as_ref()?;
                    if d.kind != DetailKind::Session(pid) {
                        return None;
                    }
                    Some((d.next_cursor.clone(), d.session_id.clone()))
                });
                let Ok(Some((from_cursor, prev_sid))) = cursor_info else {
                    break;
                };

                let c = client.clone();
                let from_arg = from_cursor.clone();
                let rx = runtime.dispatch(async move {
                    let first = c.session_detail(pid, from_arg.as_deref()).await;
                    let outcome = match first {
                        Err(ApiError::NotFound) => SessionPollOutcome::NotFound,
                        Err(e) => SessionPollOutcome::Error(e.to_string()),
                        Ok(v) => {
                            let new_sid = v["session"]["session_id"].as_str();
                            let new_next = json_cursor_to_string(&v["next"]);
                            let sid_changed = prev_sid
                                .as_deref()
                                .is_some_and(|p| !p.is_empty() && new_sid.is_some_and(|n| !n.is_empty() && n != p));
                            let shrunk = is_cursor_shrunk(from_arg.as_deref(), new_next.as_deref());
                            let already_reset = v["reset"].as_bool().unwrap_or(false);
                            if (sid_changed || shrunk) && !already_reset {
                                match c.session_detail(pid, None).await {
                                    Ok(fresh) => SessionPollOutcome::Data(fresh, true),
                                    Err(ApiError::NotFound) => SessionPollOutcome::NotFound,
                                    Err(e) => SessionPollOutcome::Error(e.to_string()),
                                }
                            } else {
                                SessionPollOutcome::Data(v, false)
                            }
                        }
                    };
                    Ok(outcome)
                });

                let fetched = match await_task(rx).await {
                    Ok(outcome) => outcome,
                    Err(e) => SessionPollOutcome::Error(e),
                };

                let next_step = weak.update(cx, |app, cx| -> ControlFlow<(), u64> {
                    if app.state.detail_open_gen != open_gen {
                        return ControlFlow::Break(());
                    }
                    let pinned_now = app.is_detail_near_bottom();
                    let Some(detail) = &mut app.state.detail else {
                        return ControlFlow::Break(());
                    };
                    if detail.kind != DetailKind::Session(pid) {
                        return ControlFlow::Break(());
                    }
                    match fetched {
                        SessionPollOutcome::NotFound => {
                            detail.loading = false;
                            detail.error = None;
                            detail.ask = None;
                            if !detail.meta.is_object() {
                                detail.meta = json!({});
                            }
                            if let Some(obj) = detail.meta.as_object_mut() {
                                obj.insert("reach".into(), json!("The session has ended"));
                                obj.insert("via".into(), Value::Null);
                                obj.insert("doing".into(), Value::Null);
                                obj.insert("live".into(), Value::Null);
                                obj.insert("status".into(), json!("ended"));
                                obj.insert("state".into(), json!("ended"));
                            }
                            cx.notify();
                            ControlFlow::Break(())
                        }
                        SessionPollOutcome::Error(e) => {
                            detail.loading = false;
                            if detail.events.is_empty() {
                                detail.error = Some(e);
                            }
                            cx.notify();
                            let wait = backoff_ms;
                            backoff_ms = (backoff_ms * 2).min(SESSION_POLL_BACKOFF_MAX_MS);
                            ControlFlow::Continue(wait)
                        }
                        SessionPollOutcome::Data(v, force_reset) => {
                            backoff_ms = SESSION_POLL_BACKOFF_MIN_MS;
                            let was_loading = detail.loading;
                            let had_error = detail.error.take().is_some();
                            let had_stop_pending = std::mem::take(&mut detail.stop_pending);
                            let mut field_changed = false;
                            detail.loading = false;
                            detail.error = None;

                            if let Some(next) = json_cursor_to_string(&v["next"])
                                && detail.next_cursor.as_deref() != Some(next.as_str())
                            {
                                detail.next_cursor = Some(next);
                                field_changed = true;
                            }
                            let sid_opt =
                                v["session"]["session_id"].as_str().filter(|s| !s.is_empty()).map(String::from);
                            let act_opt = v["session"]["active"].as_f64();
                            if let Some(sid) = &sid_opt
                                && detail.session_id.as_deref() != Some(sid.as_str())
                            {
                                detail.session_id = Some(sid.clone());
                                field_changed = true;
                            }
                            if v["session"].is_object() {
                                field_changed |= merge_json_object(&mut detail.meta, v["session"].clone());
                            }
                            if !detail.meta.is_object() {
                                detail.meta = json!({});
                                field_changed = true;
                            }
                            if let Some(obj) = detail.meta.as_object_mut() {
                                for k in ["reach", "via", "doing", "live"] {
                                    let val = &v[k];
                                    if obj.get(k) != Some(val) {
                                        obj.insert(k.into(), val.clone());
                                        field_changed = true;
                                    }
                                }
                            }
                            if v.get("diff").is_some_and(Value::is_object) && detail.diff.as_ref() != v.get("diff") {
                                detail.diff = Some(v["diff"].clone());
                                field_changed = true;
                            }
                            let incoming_ask = if v["ask"].is_null() { None } else { Some(&v["ask"]) };
                            if detail.ask.as_ref() != incoming_ask {
                                detail.ask = incoming_ask.cloned();
                                field_changed = true;
                            }

                            let incoming = parse_events(&v);
                            let inc_count = incoming.len();
                            let imgs = collect_event_images(&incoming);
                            let is_reset =
                                force_reset || v["reset"].as_bool().unwrap_or(false) || from_cursor.is_none();
                            let updated = merge_session_events(&mut detail.events, incoming, is_reset);

                            detail.pinned = is_reset || pinned_now;
                            if is_reset {
                                detail.contiguous_floor = None;
                            }
                            if is_reset || updated {
                                let cap = if detail.pinned {
                                    crate::state::MAX_RETAINED_EVENTS
                                } else {
                                    crate::state::MAX_SCROLLBACK_EVENTS
                                };
                                crate::state::trim_events_tail(
                                    &mut detail.events,
                                    cap,
                                    &app.state.approval_outcomes,
                                    &mut detail.contiguous_floor,
                                );
                            }
                            let should_scroll = if is_reset {
                                detail.missed = 0;
                                true
                            } else if updated {
                                if detail.pinned {
                                    detail.missed = 0;
                                    true
                                } else {
                                    detail.missed = detail.missed.saturating_add(inc_count);
                                    false
                                }
                            } else {
                                false
                            };

                            let wait = session_poll_interval_ms(&v);
                            let dirty = was_loading
                                || had_error
                                || had_stop_pending
                                || updated
                                || is_reset
                                || should_scroll
                                || field_changed;
                            if let (Some(sid), Some(act)) = (sid_opt.as_deref(), act_opt)
                                && app.prefs.mark_session_seen(sid, act)
                            {
                                app.runtime.write_prefs(app.data_dir.clone(), app.prefs.clone());
                            }
                            app.sync_open_detail_placeholder(cx);
                            if is_reset || updated {
                                app.mark_open_detail_cache_dirty(cx);
                            }
                            if !imgs.is_empty() {
                                app.prefetch_media(imgs, cx);
                            }
                            if should_scroll {
                                crate::smooth_scroll::follow_bottom(crate::smooth_scroll::DETAIL, &app.detail_scroll);
                            }
                            if dirty {
                                cx.notify();
                            }
                            ControlFlow::Continue(wait)
                        }
                    }
                });

                match next_step {
                    Ok(ControlFlow::Continue(wait_ms)) => {
                        cx.background_executor().timer(Duration::from_millis(wait_ms)).await;
                    }
                    _ => break,
                }
            }
        }));
    }

    pub fn retry_detail_load(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.state.detail.as_ref().map(|d| d.kind.clone()) else { return };
        match kind {
            DetailKind::Worker(id) => self.open_worker_detail(id, cx),
            DetailKind::Session(pid) => self.open_session_detail(pid, cx),
        }
    }

    pub fn send_detail_message(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.detail_composer_input.read(cx).value().trim().to_string();
        let (kind, atts, quote_opt, ask_tool_id) = match &mut self.state.detail {
            Some(d) => {
                let ask_tool = d
                    .ask
                    .as_ref()
                    .filter(|a| a["answerable"].as_bool().unwrap_or(false))
                    .and_then(|a| a["tool_id"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let atts: Vec<_> = std::mem::take(&mut d.attachments);
                let q = d.quote.take();
                (d.kind.clone(), atts, q, ask_tool)
            }
            None => return,
        };
        if text.is_empty() && atts.is_empty() {
            return;
        }
        let Some(c) = self.client.clone() else { return };

        let mut files = Vec::new();
        for a in &atts {
            if let Some(fid) = &a.upload_id {
                files.push(fid.clone());
            }
        }
        let draft_key = detail_storage_key(&kind);
        self.state.detail_drafts.remove(&draft_key);
        self.detail_composer_input.update(cx, |i, cx| i.clear(cx));

        match kind {
            DetailKind::Worker(id) => {
                let cid = next_cid();
                if let Some(d) = &mut self.state.detail {
                    d.events.push(make_pending_user_event(&cid, &text, &atts, quote_opt.as_ref()));
                    d.pinned = true;
                    d.missed = 0;
                }
                crate::smooth_scroll::scroll_to_bottom(crate::smooth_scroll::DETAIL, &self.detail_scroll);
                let fopt = if files.is_empty() { None } else { Some(files) };
                let text_send = text.clone();
                let cid_cb = cid.clone();
                let rx = self.runtime.dispatch(async move {
                    c.worker_send(&id, (!text_send.is_empty()).then_some(text_send.as_str()), fopt.as_deref())
                        .await
                        .map_err(|e| e.to_string())
                });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Err(e) = res {
                        app.mark_pending_detail_failed(&cid_cb, e, cx);
                    }
                });
            }
            DetailKind::Session(pid) => {
                let fopt = if files.is_empty() { None } else { Some(files) };
                let restore_text = text.clone();
                let restore_atts = atts;
                if let Some(tool_id) = ask_tool_id {
                    let rx = self.runtime.dispatch(async move {
                        c.answer_session_text(pid, &tool_id, &text, fopt.as_deref()).await.map_err(|e| e.to_string())
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| match res {
                        Ok(_) => {
                            if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                                app.start_session_poll_loop(pid, true, cx);
                            }
                        }
                        Err(e) => {
                            app.restore_failed_session_send(pid, restore_text, restore_atts, e, cx);
                        }
                    });
                } else {
                    let rx = self.runtime.dispatch(async move {
                        c.session_send(pid, (!text.is_empty()).then_some(text.as_str()), fopt.as_deref())
                            .await
                            .map_err(|e| e.to_string())
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| match res {
                        Ok(v) => {
                            if v["via"].as_str() == Some("seimei") {
                                let msg = if v["held"].as_bool().unwrap_or(false) {
                                    v["note"].as_str().unwrap_or("Waiting for confirmation in session.").to_string()
                                } else {
                                    "Queued in inbox".to_string()
                                };
                                app.show_snack(msg, None, cx);
                            }
                            if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                                app.start_session_poll_loop(pid, true, cx);
                            }
                        }
                        Err(e) => {
                            app.restore_failed_session_send(pid, restore_text, restore_atts, e, cx);
                        }
                    });
                }
            }
        }
        cx.notify();
    }

    fn restore_failed_session_send(
        &mut self,
        pid: u64,
        text: String,
        atts: Vec<PendingAttachment>,
        err: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(d) = &mut self.state.detail
            && d.kind == DetailKind::Session(pid)
        {
            if self.detail_composer_input.read(cx).value().trim().is_empty() && !text.is_empty() {
                self.detail_composer_input.update(cx, |i, cx| i.set_value(text, cx));
            }
            if !atts.is_empty() {
                d.attachments.extend(atts);
            }
        }
        self.show_snack(err, None, cx);
    }

    fn mark_pending_detail_failed(&mut self, cid: &str, err: String, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail
            && let Some(ev) = d.events.iter_mut().find(|e| is_pending_detail_event(e) && e.cid.as_deref() == Some(cid))
        {
            ev.extra.insert("__failed".into(), json!(err));
            cx.notify();
            return;
        }
        self.show_snack(err, None, cx);
    }

    /// Retries a failed optimistic pending user bubble in `#spage`.
    pub fn retry_pending_detail_send(&mut self, cid: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_pending_detail_send(cid, cx) {
            self.send_detail_message(window, cx);
        }
    }

    /// Restores a failed optimistic pending user bubble back into the `#spage` composer for editing.
    pub fn edit_pending_detail_send(&mut self, cid: String, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.state.detail else { return false };
        let Some(pos) = d.events.iter().position(|e| is_pending_detail_event(e) && e.cid.as_deref() == Some(&cid))
        else {
            return false;
        };
        let ev = d.events.remove(pos);
        let text = ev.text.unwrap_or_default();
        if let Some(arr) = ev.extra.get("__attachments").and_then(Value::as_array) {
            for a in arr {
                d.attachments.push(PendingAttachment {
                    name: a["name"].as_str().unwrap_or("file").to_string(),
                    upload_id: a["upload_id"].as_str().map(String::from),
                    image_b64: a["image_b64"].as_str().map(String::from),
                });
            }
        }
        if let Some(rid) = ev.extra.get("__reply_id").and_then(Value::as_u64)
            && rid > 0
        {
            d.quote = Some(QuoteReply {
                event_id: rid,
                preview: ev.quote.unwrap_or_default(),
                lane: ev.extra.get("__reply_lane").and_then(Value::as_str).unwrap_or("").to_string(),
            });
        }
        self.detail_composer_input.update(cx, |i, cx| i.set_value(text, cx));
        cx.notify();
        true
    }

    /// Deletes a failed optimistic pending user bubble from `#spage`.
    pub fn delete_pending_detail_send(&mut self, cid: String, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail {
            d.events.retain(|e| !(is_pending_detail_event(e) && e.cid.as_deref() == Some(&cid)));
            cx.notify();
        }
    }

    pub fn stop_detail(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some((kind, already_stopping)) = self.state.detail.as_mut().map(|d| {
            let prev = d.stop_pending;
            if !prev {
                d.stop_pending = true;
            }
            (d.kind.clone(), prev)
        }) else {
            return;
        };
        if already_stopping {
            return;
        }
        let open_gen = self.state.detail_open_gen;
        cx.notify();

        // 3s fallback reset so the user can retry if a stop signal did not land.
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(STOP_RETRY_MS)).await;
            let _ = weak.update(cx, |app, cx| {
                if app.state.detail_open_gen == open_gen
                    && let Some(d) = &mut app.state.detail
                    && d.stop_pending
                {
                    d.stop_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();

        let session_pid = match &kind {
            DetailKind::Session(pid) => Some(*pid),
            _ => None,
        };
        let rx = self.runtime.dispatch(async move {
            match kind {
                DetailKind::Worker(id) => c.worker_stop(&id).await.map_err(|e| e.to_string()),
                DetailKind::Session(pid) => c.session_stop(pid).await.map_err(|e| e.to_string()),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                if let Some(pid) = session_pid
                    && app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid))
                {
                    app.start_session_poll_loop(pid, true, cx);
                }
            }
            Err(e) => {
                if let Some(d) = &mut app.state.detail {
                    d.stop_pending = false;
                }
                app.show_snack(format!("Stop failed: {e}"), None, cx);
            }
        });
    }

    pub fn stop_detail_session(&mut self, pid: u64, cx: &mut Context<Self>) {
        self.state.sheet = None;
        if self.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
            self.stop_detail(cx);
        }
    }

    /// Opens the transactional `Change <name>` tune sheet for the open worker or side thread (`P1-F01`).
    pub fn open_tune_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.state.detail else { return };
        d.tune_model = d.meta["model"].as_str().unwrap_or("").to_string();
        d.tune_effort = d.meta["effort_next"]
            .as_str()
            .or_else(|| d.meta["effort"].as_str())
            .or_else(|| d.meta["effort_now"].as_str())
            .unwrap_or("high")
            .to_string();
        d.tune_mode = d.meta["mode"].as_str().unwrap_or("default").to_string();
        d.tune_saving = false;
        let kind = d.kind.clone();
        self.state.summary_error = None;
        self.state.sheet = Some(ActiveSheet::ThreadTune { kind });
        cx.notify();
    }

    /// Applies staged model, effort, and permissions changes transactionally from `ActiveSheet::ThreadTune`.
    pub fn apply_tune_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some((kind, cur_model, cur_effort, cur_mode, next_model, next_effort, next_mode)) =
            self.state.detail.as_mut().map(|d| {
                d.tune_saving = true;
                (
                    d.kind.clone(),
                    d.meta["model"].as_str().unwrap_or("").to_string(),
                    d.meta["effort_next"]
                        .as_str()
                        .or_else(|| d.meta["effort"].as_str())
                        .or_else(|| d.meta["effort_now"].as_str())
                        .unwrap_or("")
                        .to_string(),
                    d.meta["mode"].as_str().unwrap_or("default").to_string(),
                    d.tune_model.clone(),
                    d.tune_effort.clone(),
                    d.tune_mode.clone(),
                )
            })
        else {
            return;
        };
        self.state.summary_error = None;
        cx.notify();

        if let DetailKind::Worker(id) = kind {
            let mut body = serde_json::Map::new();
            if !next_model.is_empty() && next_model != cur_model {
                body.insert("model".into(), json!(next_model));
            }
            if !next_effort.is_empty() && next_effort != cur_effort {
                body.insert("effort".into(), json!(next_effort));
            }
            if !next_mode.is_empty() && next_mode != cur_mode {
                body.insert("mode".into(), json!(next_mode));
            }
            if body.is_empty() {
                if let Some(d) = &mut self.state.detail {
                    d.tune_saving = false;
                }
                self.state.sheet = Some(ActiveSheet::DetailInfo);
                cx.notify();
                return;
            }
            let wid = id.clone();
            let rx = self
                .runtime
                .dispatch(async move { c.worker_tune(&wid, Value::Object(body)).await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.tune_saving = false;
                }
                match res {
                    Ok(row) => {
                        app.apply_updated_worker_row(&id, row, cx);
                        app.state.sheet = Some(ActiveSheet::DetailInfo);
                        cx.notify();
                    }
                    Err(e) => {
                        app.state.summary_error = Some(e);
                        cx.notify();
                    }
                }
            });
        }
    }

    pub fn toggle_worker_quiet(&mut self, id: String, quiet: bool, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let wid = id.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.worker_tune(&wid, json!({ "quiet": quiet })).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(row) => app.apply_updated_worker_row(&id, row, cx),
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    fn apply_updated_worker_row(&mut self, id: &str, row: Value, cx: &mut Context<Self>) {
        let quiet = row["quiet"].as_bool();
        let model = row["model"].as_str().map(String::from);
        let effort = row["effort"].as_str().map(String::from);
        let mode = row["mode"].as_str().map(String::from);
        for w in self.state.workers.iter_mut().chain(self.state.workers_all.iter_mut()) {
            if w.id == id {
                if let Some(q) = quiet {
                    w.quiet = q;
                }
                if let Some(m) = &model {
                    w.model = Some(m.clone());
                }
                if let Some(e) = &effort {
                    w.effort = Some(e.clone());
                }
                if let Some(md) = &mode {
                    w.mode = Some(md.clone());
                }
            }
        }
        if let Some(detail) = &mut self.state.detail
            && matches!(&detail.kind, DetailKind::Worker(wid) if wid == id)
        {
            merge_json_object(&mut detail.meta, row);
        }
        cx.notify();
    }

    pub fn compact_thread(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.thread_compact(&id).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(v) => {
                app.state.sheet = None;
                let msg = v["text"].as_str().unwrap_or("Compacting context now.").to_string();
                app.show_snack(msg, None, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    fn apply_updated_thread_row(&mut self, id: &str, row: Value, cx: &mut Context<Self>) {
        if let Ok(mut info) = serde_json::from_value::<ThreadInfo>(row) {
            if info.archived {
                self.state.threads.retain(|t| t.id != id);
            } else if let Some(slot) = self.state.threads.iter_mut().find(|t| t.id == id) {
                if info.context_pct.is_none() {
                    info.context_pct = slot.context_pct;
                }
                *slot = info.clone();
            } else {
                self.state.threads.insert(0, info.clone());
            }
            if let Some(slot) = self.state.threads_all.iter_mut().find(|t| t.id == id) {
                if info.context_pct.is_none() {
                    info.context_pct = slot.context_pct;
                }
                *slot = info.clone();
            } else {
                self.state.threads_all.insert(0, info.clone());
            }
            if self.state.active_thread.as_deref() == Some(id) {
                self.set_tasks_project_filter(info.project);
                self.sync_composer_placeholder(cx);
            }
        }
        cx.notify();
    }

    /// Attaches dropped or picked local file paths to `#spage` enforcing 10-file / 50MB caps.
    pub fn attach_detail_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some(mut file_count) = self.state.detail.as_ref().map(|d| d.attachments.len()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let sem = crate::app::chat_actions::attachment_read_semaphore();
        for p in paths {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            if file_count >= MAX_FILES {
                self.show_snack(format!("Up to {MAX_FILES} files per message."), None, cx);
                continue;
            }
            file_count += 1;
            let client = c.clone();
            let name_bg = name.clone();
            let sem = sem.clone();
            let rx = runtime.dispatch(async move {
                let meta = tokio::fs::metadata(&p).await.map_err(|e| format!("Couldn't read {name_bg}: {e}"))?;
                if meta.len() > MAX_FILE_BYTES as u64 {
                    return Err(format!("{name_bg} exceeds the 50 MB limit"));
                }
                let _permit = sem.acquire_owned().await.map_err(|_| "Attachment queue closed".to_string())?;
                let bytes = crate::app::chat_actions::read_bounded_attachment(&p, &name_bg, MAX_FILE_BYTES).await?;
                let up =
                    client.upload_file(&name_bg, bytes).await.map_err(|e| format!("Upload {name_bg} failed: {e}"))?;
                Ok(PendingAttachment { name: up.name, upload_id: Some(up.id), image_b64: None })
            });
            self.spawn_bg(rx, cx, |app, res, cx| match res {
                Ok(att) => {
                    if let Some(detail) = &mut app.state.detail {
                        detail.attachments.push(att);
                        cx.notify();
                    }
                }
                Err(e) => app.show_snack(e, None, cx),
            });
        }
    }

    /// Pastes an image from the OS clipboard into `#spage` attachments (`P3-F09`).
    pub fn paste_detail_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        let snapshot = crate::app::chat_actions::read_clipboard_for_paste(cx);
        match crate::app::chat_actions::clipboard_paste::decide_paste(snapshot.has_image, snapshot.text.as_deref()) {
            crate::app::chat_actions::clipboard_paste::PasteDecision::PasteImage => {
                let Some(img) = snapshot.image else { return false };
                self.attach_detail_clipboard_image(img, cx);
                true
            }
            crate::app::chat_actions::clipboard_paste::PasteDecision::PasteText => false,
            crate::app::chat_actions::clipboard_paste::PasteDecision::Nothing => true,
        }
    }

    /// Uploads a pasted clipboard image as a PNG file attachment for worker/session detail pages.
    fn attach_detail_clipboard_image(
        &mut self,
        img: crate::app::chat_actions::ClipboardImageData,
        cx: &mut Context<Self>,
    ) {
        let name = format!("clipboard-{}.png", now_ms());
        if let Some(c) = self.client.clone() {
            let rx = self.runtime.dispatch(async move {
                let bytes =
                    tokio::task::spawn_blocking(move || img.to_png_bytes()).await.map_err(|e| e.to_string())??;
                c.upload_file(&name, bytes).await.map_err(|e| e.to_string())
            });
            self.spawn_bg(rx, cx, |app, res, cx| match res {
                Ok(up) => {
                    if let Some(d) = &mut app.state.detail {
                        d.attachments.push(PendingAttachment {
                            name: up.name,
                            upload_id: Some(up.id),
                            image_b64: None,
                        });
                        cx.notify();
                    }
                }
                Err(e) => app.show_snack(e, None, cx),
            });
        }
    }

    pub fn pick_detail_attachments(&mut self, cx: &mut Context<Self>) {
        let paths_rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach photos or files".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = paths_rx.await else { return };
            let _ = weak.update(cx, |app, cx| app.attach_detail_paths(paths, cx));
        })
        .detach();
    }

    pub fn open_worker_in_terminal(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        if let Some(d) = &mut self.state.detail {
            d.laptop_confirm_pending = false;
        }
        let rx = self.runtime.dispatch(async move { c.worker_laptop(&id).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(_) => {
                app.state.sheet = None;
                app.show_snack("Opened in terminal".into(), None, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    /// Archives or unarchives the currently open `#spage` target with optimistic state update and Undo snackbar.
    pub fn archive_detail_target(&mut self, archived: bool, cx: &mut Context<Self>) {
        let Some((kind, title)) = self.state.detail.as_ref().map(|d| {
            let name = d.meta["name"].as_str().unwrap_or("item").to_string();
            let rk = match &d.kind {
                DetailKind::Worker(id) => RowMenuKind::Worker(id.clone()),
                DetailKind::Session(pid) => RowMenuKind::Session(*pid),
            };
            (rk, name)
        }) else {
            return;
        };
        self.archive_target(kind, title, archived, true, cx);
    }

    /// Archives or unarchives any worker, session, or project thread.
    pub fn archive_target(
        &mut self,
        kind: RowMenuKind,
        title: String,
        archived: bool,
        allow_undo: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.client.clone() else { return };
        self.state.sheet = None;
        self.state.agent_row_menu = None;

        self.set_local_archived(&kind, archived);
        if archived
            && let RowMenuKind::Thread(ref id) = kind
            && self.state.active_thread.as_deref() == Some(id.as_str())
        {
            self.select_thread(None, false, None, cx);
        }
        cx.notify();

        let kind_req = kind.clone();
        let kind_err = kind.clone();
        let rx = self.runtime.dispatch(async move {
            match kind_req {
                RowMenuKind::Worker(id) => c.worker_archive(&id, archived).await.map_err(|e| e.to_string()),
                RowMenuKind::Session(pid) => c.session_archive(pid, archived).await.map_err(|e| e.to_string()),
                RowMenuKind::Thread(id) => {
                    c.thread_update(&id, json!({ "archived": archived })).await.map_err(|e| e.to_string())
                }
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                let verb = if archived { "Archived" } else { "Unarchived" };
                let msg = if title.is_empty() { verb.to_string() } else { format!("{verb} {title}") };
                if allow_undo {
                    set_pending_snack_action(Some(DetailSnackAction::UndoArchive {
                        kind,
                        title,
                        restore_archived: !archived,
                    }));
                    app.show_snack(msg, Some("Undo".into()), cx);
                } else {
                    app.show_snack(msg, None, cx);
                }
                cx.notify();
            }
            Err(e) => {
                app.set_local_archived(&kind_err, !archived);
                app.show_snack(e, None, cx);
                cx.notify();
            }
        });
    }

    fn set_local_archived(&mut self, kind: &RowMenuKind, archived: bool) {
        match kind {
            RowMenuKind::Worker(id) => {
                for w in self.state.workers.iter_mut().chain(self.state.workers_all.iter_mut()) {
                    if &w.id == id {
                        w.archived = archived;
                    }
                }
                if let Some(detail) = &mut self.state.detail
                    && matches!(&detail.kind, DetailKind::Worker(wid) if wid == id)
                {
                    if !detail.meta.is_object() {
                        detail.meta = json!({});
                    }
                    if let Some(obj) = detail.meta.as_object_mut() {
                        obj.insert("archived".into(), json!(archived));
                    }
                }
            }
            RowMenuKind::Session(pid) => {
                for s in &mut self.state.sessions {
                    if s.pid == *pid {
                        s.archived = archived;
                    }
                }
                if let Some(detail) = &mut self.state.detail
                    && detail.kind == DetailKind::Session(*pid)
                {
                    if !detail.meta.is_object() {
                        detail.meta = json!({});
                    }
                    if let Some(obj) = detail.meta.as_object_mut() {
                        obj.insert("archived".into(), json!(archived));
                    }
                }
            }
            RowMenuKind::Thread(id) => {
                let mut was_archived = None;
                for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
                    if &th.id == id {
                        if was_archived.is_none() {
                            was_archived = Some(th.archived);
                        }
                        th.archived = archived;
                    }
                }
                if was_archived != Some(archived) {
                    if archived {
                        self.state.threads_archived_count = self.state.threads_archived_count.saturating_add(1);
                    } else {
                        self.state.threads_archived_count = self.state.threads_archived_count.saturating_sub(1);
                    }
                }
            }
        }
    }

    pub fn answer_session_option(&mut self, pid: u64, tool_id: String, option_1based: i64, cx: &mut Context<Self>) {
        if tool_id.is_empty() || option_1based < 1 {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move {
            c.answer_session_option(pid, &tool_id, option_1based).await.map_err(|e| e.to_string())
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                app.show_snack("Answer sent".into(), None, cx);
                if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                    app.start_session_poll_loop(pid, true, cx);
                }
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_project_key_uses_folder_basename_or_name() {
        assert_eq!(derive_project_key("~/seimei", "My Thread"), "seimei");
        assert_eq!(derive_project_key("/home/alice/work/app/", "App"), "app");
        assert_eq!(derive_project_key("~", "homelab"), "homelab");
        assert_eq!(derive_project_key("", "homelab"), "homelab");
    }

    #[test]
    fn merge_session_events_deduplicates_string_ids_and_handles_reset() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": "uuid-1", "type": "user", "text": "hello"})).unwrap(),
            EventRecord::from_value(json!({"id": "r:2", "type": "assistant", "text": "part 1"})).unwrap(),
        ];
        let inc = vec![
            EventRecord::from_value(json!({"id": "r:2", "type": "assistant", "text": "part 1 + 2"})).unwrap(),
            EventRecord::from_value(json!({"id": "t3:0", "type": "tool", "name": "Bash"})).unwrap(),
        ];
        assert!(merge_session_events(&mut events, inc, false));
        assert_eq!(events.len(), 3);
        assert_eq!(events[1].text.as_deref(), Some("part 1 + 2"));
        assert_eq!(events[2].id_key(), "t3:0");

        let fresh = vec![EventRecord::from_value(json!({"id": "uuid-9", "type": "user", "text": "new"})).unwrap()];
        assert!(merge_session_events(&mut events, fresh, true));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id_key(), "uuid-9");
    }

    #[test]
    fn merge_worker_thread_events_sorts_replaces_and_clears_pending() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": 5, "type": "assistant", "text": "v1"})).unwrap(),
            make_pending_user_event("cid-1", "hello", &[], None),
        ];
        let inc = vec![
            EventRecord::from_value(json!({"id": 2, "type": "user", "text": "earlier"})).unwrap(),
            EventRecord::from_value(json!({"id": 6, "type": "user", "text": "hello", "cid": "cid-1"})).unwrap(),
            EventRecord::from_value(json!({"id": 7, "replaces": 5, "type": "assistant", "text": "v2"})).unwrap(),
        ];
        assert!(merge_worker_thread_events(&mut events, inc));
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].id, 2);
        assert_eq!(events[1].id, 6);
        assert_eq!(events[2].id, 7);
        assert_eq!(events[2].text.as_deref(), Some("v2"));
    }

    #[test]
    fn merge_worker_thread_events_linear_stream_append_keeps_order() {
        let mut events = Vec::new();
        for id in 1..=1_500u64 {
            let ev =
                EventRecord::from_value(json!({"id": id, "type": "assistant", "text": format!("ev {id}")})).unwrap();
            assert!(merge_worker_thread_events(&mut events, vec![ev]));
        }
        assert_eq!(events.len(), 1_500);
        assert!(events.iter().enumerate().all(|(i, e)| e.id == i as u64 + 1));

        // A duplicate id updates in place while appending later ids still advances the tail.
        let dup = EventRecord::from_value(json!({"id": 500, "type": "assistant", "text": "replaced"})).unwrap();
        assert!(merge_worker_thread_events(&mut events, vec![dup]));
        assert_eq!(events.len(), 1_500);
        assert_eq!(events[499].text.as_deref(), Some("replaced"));
        let last = EventRecord::from_value(json!({"id": 1501, "type": "assistant", "text": "next"})).unwrap();
        assert!(merge_worker_thread_events(&mut events, vec![last]));
        assert_eq!(events.last().unwrap().id, 1501);
    }

    #[test]
    fn detail_cache_snapshot_filters_pending_and_limits_to_active_worker() {
        let events = vec![
            EventRecord::from_value(json!({"id": 1, "type": "user", "text": "one"})).unwrap(),
            make_pending_user_event("cid-1", "pending", &[], None),
            EventRecord::from_value(json!({"id": 2, "type": "assistant", "text": "two"})).unwrap(),
        ];
        let cached = cached_detail_events(&events);
        assert_eq!(cached.len(), 2);
        assert!(cached.iter().all(|e| !is_pending_detail_event(e)));

        let open = DetailPageState::new(DetailKind::Worker("w1".into()), false, Value::Null);
        assert!(is_open_detail_target(Some(&open), "w1"));
        assert!(!is_open_detail_target(Some(&open), "w2"));
        assert!(!is_open_detail_target(None, "w1"));
        let session = DetailPageState::new(DetailKind::Session(42), false, Value::Null);
        assert!(!is_open_detail_target(Some(&session), "w1"));
    }

    #[test]
    fn prepend_earlier_events_deduplicates_and_orders() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": 10, "type": "user", "text": "a"})).unwrap(),
            EventRecord::from_value(json!({"id": 11, "type": "assistant", "text": "b"})).unwrap(),
        ];
        let older = vec![
            EventRecord::from_value(json!({"id": 8, "type": "user", "text": "x"})).unwrap(),
            EventRecord::from_value(json!({"id": 10, "type": "user", "text": "dup"})).unwrap(),
        ];
        assert_eq!(prepend_earlier_events(&mut events, older), 1);
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![8, 10, 11]);
    }

    #[test]
    fn detail_blocked_and_placeholder_match_web() {
        let mut d = DetailPageState::new(
            DetailKind::Session(123),
            false,
            json!({"name": "long-session-name-exceeding-22-chars", "reach": "No terminal", "via": null}),
        );
        assert_eq!(detail_blocked(&d, None).as_deref(), Some("No terminal"));

        d.meta["via"] = json!("seimei");
        assert_eq!(detail_blocked(&d, None), None);

        d.ask = Some(json!({"tool_id": "t1", "answerable": false}));
        assert!(detail_blocked(&d, None).is_some());

        let ph = detail_composer_placeholder(&d, "very-long-agent-name-over-twenty-two");
        assert!(ph.starts_with("Message "));
        assert!(ph.chars().count() <= "Message ".len() + 22);
    }

    #[test]
    fn session_poll_interval_tracks_busy_and_doing() {
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "busy"}, "doing": null})), 2_500);
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "idle"}, "doing": {"tool": "Bash"}})), 2_500);
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "idle"}, "doing": null})), 15_000);
        assert!(is_cursor_shrunk(Some("1000"), Some("500")));
        assert!(!is_cursor_shrunk(Some("1000"), Some("1200")));
    }
}
