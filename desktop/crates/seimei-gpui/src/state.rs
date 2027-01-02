//! Pure UI state mirroring web/util.js `S` and web/app.js navigation state.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use seimei_client::models::{
    AuditCall, ConfigResponse, DeviceInfo, DispatcherState, EventRecord, LiveStream, LocalFileResponse, SearchHit,
    SecretInfo, SlashCommand, SwarmInfo, ThemeDefaults, ThemeSeedRecord, ThreadInfo, UserSessionInfo, WatchItem,
    WorkerInfo,
};
use serde_json::Value;

/// Maximum retained events per active or parked conversation when pinned to the tail.
pub const MAX_RETAINED_EVENTS: usize = 800;
/// Hard ceiling while scrolled up in earlier history so scrollback stays usable without unbounded growth.
pub const MAX_SCROLLBACK_EVENTS: usize = 2_000;
/// Maximum number of inactive project thread conversations kept warm in memory.
pub const MAX_THREAD_CACHES: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Chat,
    Search,
    Tasks,
    Agents,
    Watches,
    Files,
    Usage,
    Settings,
}

impl Tab {
    pub fn from_slug(s: &str) -> Self {
        match s.trim_start_matches('#') {
            "search" => Tab::Search,
            "tasks" => Tab::Tasks,
            "agents" => Tab::Agents,
            "watches" => Tab::Watches,
            "files" => Tab::Files,
            "usage" => Tab::Usage,
            "settings" => Tab::Settings,
            _ => Tab::Chat,
        }
    }

    pub fn slug(&self) -> &'static str {
        match self {
            Tab::Chat => "chat",
            Tab::Search => "search",
            Tab::Tasks => "tasks",
            Tab::Agents => "agents",
            Tab::Watches => "watches",
            Tab::Files => "files",
            Tab::Usage => "usage",
            Tab::Settings => "settings",
        }
    }

    pub fn title(&self, brand: &str) -> String {
        match self {
            Tab::Chat => brand.to_string(),
            Tab::Search => "Search".into(),
            Tab::Tasks => "Tasks".into(),
            Tab::Agents => "Agents".into(),
            Tab::Watches => "Watches".into(),
            Tab::Files => "Files".into(),
            Tab::Usage => "Usage".into(),
            Tab::Settings => "Settings".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatLane {
    Chat,
    Trajectory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailKind {
    Worker(String),
    Session(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowMenuKind {
    Worker(String),
    Session(u64),
    Thread(String),
}

#[derive(Clone, Debug, Default)]
pub struct ThreadChatCache {
    pub events: Vec<EventRecord>,
    pub last_id: u64,
    pub session: DispatcherState,
    pub live_main: String,
    pub live_streams: Vec<(String, LiveStream)>,
    pub pending_messages: Vec<PendingMessage>,
    pub has_more: bool,
    pub contiguous_floor: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSuggestion {
    pub name: String,
    pub cwd: Option<String>,
    pub has_thread: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ThreadFormState {
    pub editing_id: Option<String>,
    pub icon: Option<String>,
    pub harness: String,
    pub model: String,
    pub effort: String,
    pub mode: String,
    pub project_touched: bool,
    pub options_open: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DetailPageState {
    pub kind: DetailKind,
    pub events: Vec<EventRecord>,
    pub live: String,
    pub quote: Option<QuoteReply>,
    pub attachments: Vec<PendingAttachment>,
    pub metrics: Option<Value>,
    pub loading: bool,
    pub meta: Value,
    pub diff_open: bool,
    pub ask: Option<Value>,
    pub diff: Option<Value>,
    pub next_cursor: Option<String>,
    pub session_id: Option<String>,
    pub error: Option<String>,
    pub pinned: bool,
    pub missed: usize,
    pub loading_earlier: bool,
    pub has_more: bool,
    pub contiguous_floor: Option<u64>,
    pub stop_pending: bool,
    pub laptop_confirm_pending: bool,
    pub expanded_timestamps: HashSet<String>,
    pub flash_key: Option<String>,
    pub detail_context_menu: Option<DetailContextMenu>,
    pub tune_model: String,
    pub tune_effort: String,
    pub tune_mode: String,
    pub tune_saving: bool,
}

impl DetailPageState {
    pub fn new(kind: DetailKind, loading: bool, meta: Value) -> Self {
        DetailPageState {
            kind,
            events: Vec::new(),
            live: String::new(),
            quote: None,
            attachments: Vec::new(),
            metrics: None,
            loading,
            meta,
            diff_open: false,
            ask: None,
            diff: None,
            next_cursor: None,
            session_id: None,
            error: None,
            pinned: true,
            missed: 0,
            loading_earlier: false,
            has_more: true,
            contiguous_floor: None,
            stop_pending: false,
            laptop_confirm_pending: false,
            expanded_timestamps: HashSet::new(),
            flash_key: None,
            detail_context_menu: None,
            tune_model: String::new(),
            tune_effort: String::new(),
            tune_mode: String::new(),
            tune_saving: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveSheet {
    ThemePicker,
    ServerConfig,
    AuditLog,
    Devices,
    Secrets,
    WatchDetail(String),
    DetailInfo,
    CreateThread,
    ThreadSettings { thread_id: String },
    EditThread { thread_id: String },
    ThreadTune { kind: DetailKind },
    CloseSwarm { swarm_id: String },
    LocalFile { path: String, start: usize, end: usize },
    ArtifactModal { id: String, title: String, kind: String, size: u64 },
    ChartOverlay { src: String, zoom_pct: u32 },
    TableOverlay { headers: Arc<[String]>, rows: Arc<[Vec<String>]>, zoom_pct: u32 },
}

#[derive(Clone, Debug)]
pub struct LightboxState {
    pub src_path: String,
    pub thumb_path: Option<String>,
    pub download_path: String,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub dragging: bool,
    pub drag_start: (f32, f32),
    pub full_url: Option<String>,
}

impl LightboxState {
    pub fn new(src_path: String, thumb_path: Option<String>, download_path: String) -> Self {
        LightboxState {
            src_path,
            thumb_path,
            download_path,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_start: (0.0, 0.0),
            full_url: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConfirmDialog {
    pub headline: String,
    pub body: String,
    pub confirm_label: String,
    pub danger: bool,
    pub action: ConfirmAction,
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    Logout,
    RevokeDevice(String),
    DeleteSecret(String),
    RemoveWatch(String),
    ReleaseWorker(String),
    AdoptSession(u64),
    StopWorker(String),
    DeleteThread(String),
    PauseSwarm(String),
    ResumeSwarm(String),
    StopSwarm(String),
    CloseSwarm { id: String, remove_worktrees: bool },
}

#[derive(Clone, Debug)]
pub struct SnackMessage {
    pub text: String,
    pub action_label: Option<String>,
    pub undo_task: Option<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteReply {
    pub event_id: u64,
    pub preview: String,
    pub lane: String,
}

#[derive(Clone, Debug)]
pub struct PendingAttachment {
    pub name: String,
    pub upload_id: Option<String>,
    pub image_b64: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PendingMessage {
    pub cid: String,
    pub text: String,
    pub files: Vec<String>,
    pub mode: Option<String>,
    pub failed: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AudioPlaybackState {
    pub event_id: u64,
    pub playing: bool,
    pub elapsed_secs: f32,
    pub duration_secs: f32,
}

#[derive(Clone, Debug)]
pub struct VoiceCallState {
    pub active: bool,
    pub muted: bool,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct AsrRecordingState {
    pub target_detail: bool,
    pub transcribing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OffscreenPing {
    pub label: String,
    pub target_event_id: u64,
    pub target_lane: ChatLane,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageContextMenu {
    pub event_id: u64,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub can_reply: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowContextMenu {
    pub kind: RowMenuKind,
    pub title: String,
    pub archived: bool,
    pub pinned: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DetailContextMenu {
    pub text: String,
    pub x: f32,
    pub y: f32,
}

pub struct UiState {
    pub authenticated: bool,
    pub auth_enabled: bool,
    pub auth_error: Option<String>,
    pub auth_busy: bool,
    pub brand: String,
    pub online: bool,
    pub connecting: bool,
    pub away_since_ms: Option<u64>,
    pub stream_error: Option<String>,
    pub session: DispatcherState,

    pub tab: Tab,
    pub lane: ChatLane,
    pub active_thread: Option<String>,
    pub thread_switch_gen: u64,
    pub main_cache: ThreadChatCache,
    pub thread_caches: HashMap<String, ThreadChatCache>,
    pub thread_cache_order: VecDeque<String>,
    pub drawer_open: bool,
    pub scrolled: bool,
    pub unread: u32,

    pub events: Vec<EventRecord>,
    pub events_rev: u64,
    pub last_id: u64,
    pub live_main: String,
    pub live_streams: Vec<(String, LiveStream)>,
    pub chat_loading_earlier: bool,
    pub chat_has_more: bool,
    pub chat_contiguous_floor: Option<u64>,
    pub chat_pinned: bool,
    pub chat_missed: usize,
    pub offscreen_ping: Option<OffscreenPing>,
    pub chat_context_menu: Option<MessageContextMenu>,
    pub expanded_timestamps: HashSet<u64>,
    pub flash_event_id: Option<u64>,
    pub flash_until: Option<Instant>,
    pub stop_pending: bool,
    pub stop_retry_at: Option<Instant>,
    pub chat_draft_saved_at: Option<Instant>,
    pub lane_anim_gen: u64,
    pub slash_active: usize,
    pub slash_dismissed: bool,
    pub pending_messages: Vec<PendingMessage>,
    pub commands: Vec<SlashCommand>,
    pub harnesses: Option<Value>,
    pub approval_outcomes: HashMap<String, Value>,
    pub approval_inflight: HashSet<String>,
    pub approval_errors: HashMap<String, String>,
    pub secret_revealed: HashSet<String>,
    pub quote: Option<QuoteReply>,
    pub attachments: Vec<PendingAttachment>,
    pub expanded_cards: HashSet<u64>,
    pub expanded_traces: HashSet<u64>,
    pub expanded_activities: HashSet<u64>,
    pub timestamp_visible: HashSet<u64>,
    pub deny_note_card: Option<String>,
    pub audio_playing: Option<AudioPlaybackState>,
    pub voice_call: Option<VoiceCallState>,
    pub asr_recording: Option<AsrRecordingState>,

    pub workers: Vec<WorkerInfo>,
    pub workers_all: Vec<WorkerInfo>,
    pub sessions: Vec<UserSessionInfo>,
    pub threads: Vec<ThreadInfo>,
    pub threads_all: Vec<ThreadInfo>,
    pub swarms: Vec<SwarmInfo>,
    pub open_swarm_id: Option<String>,
    pub swarm_posting: bool,
    pub open_swarm_task_groups: HashSet<String>,
    pub threads_archived_count: usize,
    pub threads_last_cwd: Option<String>,
    pub threads_defaults: Option<Value>,
    pub threads_recent_cwds: Vec<String>,
    pub threads_projects: Vec<ProjectSuggestion>,
    pub drawer_threads_collapsed: bool,
    pub drawer_archived_threads_open: bool,
    pub thread_form: ThreadFormState,
    pub thread_metrics: Option<Value>,
    pub open_agent_thread_groups: HashMap<String, bool>,
    pub agents_show_archived: bool,
    pub agents_finished_open: bool,
    pub agents_archive_query: String,
    pub agent_row_menu: Option<RowContextMenu>,
    pub detail_drafts: HashMap<String, String>,
    pub tasks_view_all: bool,
    pub tasks_project_filter: Option<String>,
    pub tasks_show_all_projects: bool,
    pub tasks: Option<Value>,
    pub tasks_error: Option<String>,
    pub tasks_loading: bool,
    pub tasks_refreshing: bool,
    pub tasks_show_archived: bool,
    pub tasks_archive: Option<Value>,
    pub tasks_archive_error: Option<String>,
    pub tasks_archive_loading: bool,
    pub tasks_archive_refreshing: bool,
    pub tasks_archive_query: String,
    pub tasks_paused_open: bool,
    pub tasks_needs_expanded: bool,
    pub tasks_clear_since: Option<f64>,
    pub tasks_swipe_tid: Option<String>,
    pub tasks_swipe_dx: f32,
    pub tasks_done_open: HashSet<String>,
    pub open_projects: HashSet<String>,
    pub open_done_projects: HashSet<String>,
    pub show_all_needs: bool,

    pub watches: Vec<WatchItem>,
    pub watches_loading: bool,
    pub gallery: Vec<Value>,
    pub search_hits: Vec<SearchHit>,
    pub search_more: bool,
    pub search_loading: bool,
    pub search_gen: u64,
    pub search_error: Option<String>,

    pub usage: Option<Value>,
    pub usage_today: Option<Value>,
    pub cost: Option<Value>,
    pub usage_harness: String,
    pub usage_sessions_week: bool,
    pub usage_cache_week: bool,
    pub usage_open_sections: HashSet<String>,
    pub usage_refreshing: bool,
    pub usage_last_fetched: Option<Instant>,
    pub usage_error: Option<String>,
    pub usage_today_error: Option<String>,
    pub cost_error: Option<String>,
    pub usage_open_session: Option<String>,
    pub usage_show_all_sessions: bool,
    pub usage_open_today_models: bool,
    pub usage_open_week_models: bool,
    pub usage_open_all_models: bool,
    pub usage_open_invalidations: bool,
    pub usage_open_flagged: bool,
    pub usage_open_extra_pools: bool,

    pub server_theme: Option<ThemeDefaults>,
    pub phone_seed: Option<ThemeSeedRecord>,
    pub server_config: Option<Value>,
    pub config_resp: Option<ConfigResponse>,
    pub config_saving: bool,
    pub config_error: Option<String>,
    pub config_mode_raw: bool,
    pub config_open_sections: HashSet<String>,
    pub config_dirty: bool,
    pub config_form_draft: Value,
    pub config_status_msg: Option<(String, bool)>,
    pub audit_entries: Vec<Value>,
    pub audit_calls: Vec<AuditCall>,
    pub audit_expanded: HashSet<usize>,
    pub app_info: Option<Value>,
    pub sheet_req_gen: u64,
    pub devices: Vec<DeviceInfo>,
    pub pair_code: Option<(String, String)>,
    pub pair_expires_at: Option<f64>,
    pub pair_error: Option<String>,
    pub secrets: Vec<SecretInfo>,
    pub local_file_data: Option<Value>,
    pub local_file_resp: Option<LocalFileResponse>,
    pub artifact_source: Option<String>,
    pub artifact_temp_path: Option<PathBuf>,

    pub detail: Option<DetailPageState>,
    pub detail_open_gen: u64,
    pub summary_error: Option<String>,
    pub sheet: Option<ActiveSheet>,
    pub lightbox: Option<LightboxState>,
    pub confirm: Option<ConfirmDialog>,
    pub snack: Option<SnackMessage>,
    pub asr_enabled: bool,
    pub voice_enabled: bool,
    pub dictating: bool,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            authenticated: false,
            auth_enabled: true,
            auth_error: None,
            auth_busy: false,
            brand: "meimei".into(),
            online: false,
            connecting: true,
            away_since_ms: None,
            stream_error: None,
            session: DispatcherState::default(),
            tab: Tab::Chat,
            lane: ChatLane::Chat,
            active_thread: None,
            thread_switch_gen: 0,
            main_cache: ThreadChatCache::default(),
            thread_caches: HashMap::new(),
            thread_cache_order: VecDeque::new(),
            drawer_open: false,
            scrolled: false,
            unread: 0,
            events: Vec::new(),
            events_rev: 0,
            last_id: 0,
            live_main: String::new(),
            live_streams: Vec::new(),
            chat_loading_earlier: false,
            chat_has_more: true,
            chat_contiguous_floor: None,
            chat_pinned: true,
            chat_missed: 0,
            offscreen_ping: None,
            chat_context_menu: None,
            expanded_timestamps: HashSet::new(),
            flash_event_id: None,
            flash_until: None,
            stop_pending: false,
            stop_retry_at: None,
            chat_draft_saved_at: None,
            lane_anim_gen: 0,
            slash_active: 0,
            slash_dismissed: false,
            pending_messages: Vec::new(),
            commands: Vec::new(),
            harnesses: None,
            approval_outcomes: HashMap::new(),
            approval_inflight: HashSet::new(),
            approval_errors: HashMap::new(),
            secret_revealed: HashSet::new(),
            quote: None,
            attachments: Vec::new(),
            expanded_cards: HashSet::new(),
            expanded_traces: HashSet::new(),
            expanded_activities: HashSet::new(),
            timestamp_visible: HashSet::new(),
            deny_note_card: None,
            audio_playing: None,
            voice_call: None,
            asr_recording: None,
            workers: Vec::new(),
            workers_all: Vec::new(),
            sessions: Vec::new(),
            threads: Vec::new(),
            threads_all: Vec::new(),
            swarms: Vec::new(),
            open_swarm_id: None,
            swarm_posting: false,
            open_swarm_task_groups: HashSet::new(),
            threads_archived_count: 0,
            threads_last_cwd: None,
            threads_defaults: None,
            threads_recent_cwds: Vec::new(),
            threads_projects: Vec::new(),
            drawer_threads_collapsed: false,
            drawer_archived_threads_open: false,
            thread_form: ThreadFormState::default(),
            thread_metrics: None,
            open_agent_thread_groups: HashMap::new(),
            agents_show_archived: false,
            agents_finished_open: false,
            agents_archive_query: String::new(),
            agent_row_menu: None,
            detail_drafts: HashMap::new(),
            tasks_view_all: false,
            tasks_project_filter: None,
            tasks_show_all_projects: true,
            tasks: None,
            tasks_error: None,
            tasks_loading: false,
            tasks_refreshing: false,
            tasks_show_archived: false,
            tasks_archive: None,
            tasks_archive_error: None,
            tasks_archive_loading: false,
            tasks_archive_refreshing: false,
            tasks_archive_query: String::new(),
            tasks_paused_open: false,
            tasks_needs_expanded: false,
            tasks_clear_since: None,
            tasks_swipe_tid: None,
            tasks_swipe_dx: 0.0,
            tasks_done_open: HashSet::new(),
            open_projects: HashSet::new(),
            open_done_projects: HashSet::new(),
            show_all_needs: false,
            watches: Vec::new(),
            watches_loading: false,
            gallery: Vec::new(),
            search_hits: Vec::new(),
            search_more: false,
            search_loading: false,
            search_gen: 0,
            search_error: None,
            usage: None,
            usage_today: None,
            cost: None,
            usage_harness: String::new(),
            usage_sessions_week: false,
            usage_cache_week: false,
            usage_open_sections: HashSet::new(),
            usage_refreshing: false,
            usage_last_fetched: None,
            usage_error: None,
            usage_today_error: None,
            cost_error: None,
            usage_open_session: None,
            usage_show_all_sessions: false,
            usage_open_today_models: false,
            usage_open_week_models: false,
            usage_open_all_models: false,
            usage_open_invalidations: false,
            usage_open_flagged: false,
            usage_open_extra_pools: false,
            server_theme: None,
            phone_seed: None,
            server_config: None,
            config_resp: None,
            config_saving: false,
            config_error: None,
            config_mode_raw: false,
            config_open_sections: HashSet::new(),
            config_dirty: false,
            config_form_draft: Value::Null,
            config_status_msg: None,
            audit_entries: Vec::new(),
            audit_calls: Vec::new(),
            audit_expanded: HashSet::new(),
            app_info: None,
            sheet_req_gen: 0,
            devices: Vec::new(),
            pair_code: None,
            pair_expires_at: None,
            pair_error: None,
            secrets: Vec::new(),
            local_file_data: None,
            local_file_resp: None,
            artifact_source: None,
            artifact_temp_path: None,
            detail: None,
            detail_open_gen: 0,
            summary_error: None,
            sheet: None,
            lightbox: None,
            confirm: None,
            snack: None,
            asr_enabled: false,
            voice_enabled: false,
            dictating: false,
        }
    }
}

impl UiState {
    /// True while a detail page (worker, session) or swarm page covers the active tab.
    pub fn has_open_page(&self) -> bool {
        self.detail.is_some() || self.open_swarm_id.is_some()
    }

    pub fn find_thread(&self, id: &str) -> Option<&ThreadInfo> {
        self.threads.iter().find(|t| t.id == id).or_else(|| self.threads_all.iter().find(|t| t.id == id))
    }

    pub fn active_thread_info(&self) -> Option<&ThreadInfo> {
        self.active_thread.as_deref().and_then(|id| self.find_thread(id))
    }

    /// Parks a thread cache under the LRU cap, trimming its tail and evicting the oldest entry if full.
    pub fn cache_thread(&mut self, tid: String, mut cache: ThreadChatCache) -> Option<String> {
        if trim_events_tail(
            &mut cache.events,
            MAX_RETAINED_EVENTS,
            &self.approval_outcomes,
            &mut cache.contiguous_floor,
        ) {
            cache.has_more = true;
        }
        self.thread_caches.insert(tid.clone(), cache);
        self.promote_thread_cache_key(&tid);
        self.evict_excess_thread_caches()
    }

    /// Marks `tid` most-recently-used in `thread_caches` (inserting default if absent) and enforces the LRU cap.
    pub fn touch_thread_cache(&mut self, tid: &str) -> &mut ThreadChatCache {
        if !self.thread_caches.contains_key(tid) {
            self.thread_caches.insert(tid.to_string(), ThreadChatCache::default());
        }
        self.promote_thread_cache_key(tid);
        self.evict_excess_thread_caches();
        self.thread_caches.get_mut(tid).expect("just inserted thread cache")
    }

    /// Removes and returns a parked thread cache.
    pub fn take_thread_cache(&mut self, tid: &str) -> Option<ThreadChatCache> {
        self.thread_cache_order.retain(|k| k != tid);
        self.thread_caches.remove(tid)
    }

    /// Drops one parked thread cache if present.
    pub fn remove_thread_cache(&mut self, tid: &str) {
        self.thread_cache_order.retain(|k| k != tid);
        self.thread_caches.remove(tid);
    }

    /// Clears all parked thread caches.
    pub fn clear_thread_caches(&mut self) {
        self.thread_caches.clear();
        self.thread_cache_order.clear();
    }

    fn promote_thread_cache_key(&mut self, tid: &str) {
        self.thread_cache_order.retain(|k| k != tid);
        self.thread_cache_order.push_back(tid.to_string());
    }

    fn evict_excess_thread_caches(&mut self) -> Option<String> {
        let mut evicted = None;
        while self.thread_caches.len() > MAX_THREAD_CACHES {
            if let Some(oldest) = self.thread_cache_order.pop_front() {
                if self.thread_caches.remove(&oldest).is_some() {
                    evicted = Some(oldest);
                }
            } else {
                break;
            }
        }
        evicted
    }

    /// Extracts the 5-hour usage utilization and tone (`""`, `"warn"`, `"bad"`) for the drawer ring.
    pub fn drawer_usage_ring(&self) -> Option<(f32, String, &'static str)> {
        let u = self.usage.as_ref()?;
        let win = u.get("windows")?.get("five_hour")?;
        let util = win.get("utilization")?.as_f64()? as f32;
        let pct = seimei_client::format::fmt_pct(f64::from(util));
        let status = u.get("status").and_then(Value::as_str).unwrap_or("");
        let tone = if status == "rejected" || util >= 0.90 {
            "bad"
        } else if util >= 0.80 {
            "warn"
        } else {
            ""
        };
        Some((util.clamp(0.0, 1.0), pct, tone))
    }
}

/// Trims `events` to its newest `max_len` entries while preserving any unsettled approval cards from the prefix.
/// Updates `contiguous_floor` to the first numeric id of the kept tail when older events are dropped.
/// Returns true when at least one older event was dropped.
pub fn trim_events_tail(
    events: &mut Vec<EventRecord>,
    max_len: usize,
    approval_outcomes: &HashMap<String, Value>,
    contiguous_floor: &mut Option<u64>,
) -> bool {
    if events.len() <= max_len {
        return false;
    }
    let drop_count = events.len() - max_len;
    let mut open_approvals = Vec::new();
    for ev in &events[..drop_count] {
        if ev.kind == "approval" {
            let aid = ev.str_field("aid").unwrap_or("");
            let settled = (!aid.is_empty() && approval_outcomes.contains_key(aid))
                || ev.str_field("status").is_some()
                || ev.str_field("decision").is_some();
            if !settled {
                open_approvals.push(ev.clone());
            }
        }
    }
    events.drain(..drop_count);
    let tail_floor = events.iter().filter(|e| e.id > 0).map(|e| e.id).min();
    if let Some(floor) = tail_floor {
        let next_floor = contiguous_floor.map_or(floor, |prev| prev.max(floor));
        if open_approvals.is_empty() {
            // Keep an existing floor when a previously pinned approval remains before the contiguous tail.
            *contiguous_floor = contiguous_floor.filter(|&prev| prev > floor);
        } else {
            *contiguous_floor = Some(next_floor);
            open_approvals.append(events);
            *events = open_approvals;
        }
    } else if !open_approvals.is_empty() {
        open_approvals.append(events);
        *events = open_approvals;
    } else {
        *contiguous_floor = None;
    }
    true
}

/// Computes the `before` cursor for loading earlier events without letting a pinned older approval skip the gap.
pub fn earlier_before_cursor(events: &[EventRecord], contiguous_floor: Option<u64>) -> Option<u64> {
    let min_id = events.iter().filter(|e| e.id > 0).map(|e| e.id).min();
    match (contiguous_floor, min_id) {
        (Some(floor), Some(min)) if floor > min => Some(floor),
        (_, Some(min)) => Some(min),
        (Some(floor), None) if floor > 0 => Some(floor),
        _ => None,
    }
}

/// Merges an older history page into `existing`, deduplicating and sorting by numeric id.
/// Advances `contiguous_floor` downward as the gap behind pinned approvals closes.
pub fn merge_earlier_events(
    existing: &mut Vec<EventRecord>,
    fetched: Vec<EventRecord>,
    contiguous_floor: &mut Option<u64>,
) -> (usize, Option<u64>) {
    let fetched_min = fetched.iter().filter(|e| e.id > 0).map(|e| e.id).min();
    let existing_ids: HashSet<u64> = existing.iter().filter(|e| e.id > 0).map(|e| e.id).collect();
    let mut added: Vec<EventRecord> =
        fetched.into_iter().filter(|e| e.id == 0 || !existing_ids.contains(&e.id)).collect();
    let added_count = added.len();
    if let Some(fmin) = fetched_min {
        *contiguous_floor = Some(contiguous_floor.map_or(fmin, |cur| cur.min(fmin)));
    }
    if added_count > 0 {
        added.append(existing);
        *existing = added;
        existing.sort_by_key(|e| if e.id == 0 { (1u8, u64::MAX) } else { (0u8, e.id) });
    }
    if let (Some(floor), Some(min_id)) = (*contiguous_floor, existing.iter().filter(|e| e.id > 0).map(|e| e.id).min())
        && floor <= min_id
    {
        *contiguous_floor = None;
    }
    (added_count, fetched_min)
}

/// Returns true when a positive Unix-seconds expiry timestamp has elapsed at `now`.
pub fn is_expired(expires: f64, now: f64) -> bool {
    expires > 0.0 && expires <= now
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn mk_event(id: u64, kind: &str) -> EventRecord {
        EventRecord::from_value(json!({"id": id, "type": kind, "text": format!("ev-{id}")})).unwrap()
    }

    #[test]
    fn trim_events_tail_caps_length_and_preserves_unsettled_approvals() {
        let mut outcomes = HashMap::new();
        outcomes.insert("settled-aid".to_string(), json!({"decision": "allow"}));

        let mut events = vec![
            EventRecord::from_value(json!({"id": 1, "type": "approval", "aid": "open-aid"})).unwrap(),
            EventRecord::from_value(json!({"id": 2, "type": "approval", "aid": "settled-aid"})).unwrap(),
        ];
        for id in 3..=20 {
            events.push(mk_event(id, "assistant"));
        }

        let mut floor = None;
        assert!(trim_events_tail(&mut events, 5, &outcomes, &mut floor));
        let ids: Vec<u64> = events.iter().map(|e| e.id).collect();
        // Unsettled approval id=1 is retained alongside the 5 newest events (16..=20); settled id=2 is dropped.
        assert_eq!(ids, vec![1, 16, 17, 18, 19, 20]);
        assert_eq!(floor, Some(16));
        assert_eq!(earlier_before_cursor(&events, floor), Some(16));

        // Under the cap, nothing is dropped.
        assert!(!trim_events_tail(&mut events, 10, &outcomes, &mut floor));
    }

    #[test]
    fn earlier_pagination_after_trim_with_pinned_approval_merges_without_gaps() {
        let outcomes = HashMap::new();
        let mut events: Vec<EventRecord> = (1..=60)
            .map(|id| {
                if id == 5 {
                    EventRecord::from_value(json!({"id": 5, "type": "approval", "aid": "open-5"})).unwrap()
                } else {
                    mk_event(id, "assistant")
                }
            })
            .collect();

        let mut floor = None;
        assert!(trim_events_tail(&mut events, 10, &outcomes, &mut floor));
        // Tail is 51..=60 with pinned approval id=5 ahead of it; cursor must stay at 51, not 5.
        assert_eq!(floor, Some(51));
        assert_eq!(earlier_before_cursor(&events, floor), Some(51));

        // First earlier page (26..=50) merges in order and moves cursor down to 26.
        let page1: Vec<EventRecord> = (26..=50).map(|id| mk_event(id, "assistant")).collect();
        let (added1, min1) = merge_earlier_events(&mut events, page1, &mut floor);
        assert_eq!((added1, min1), (25, Some(26)));
        assert_eq!(floor, Some(26));
        assert_eq!(earlier_before_cursor(&events, floor), Some(26));

        // Second earlier page (1..=25) deduplicates pinned id=5 and closes the gap completely.
        let page2: Vec<EventRecord> = (1..=25)
            .map(|id| {
                if id == 5 {
                    EventRecord::from_value(json!({"id": 5, "type": "approval", "aid": "open-5"})).unwrap()
                } else {
                    mk_event(id, "assistant")
                }
            })
            .collect();
        let (added2, min2) = merge_earlier_events(&mut events, page2, &mut floor);
        assert_eq!((added2, min2), (24, Some(1)));
        assert_eq!(floor, None);
        assert_eq!(earlier_before_cursor(&events, floor), Some(1));
        let ids: Vec<u64> = events.iter().map(|e| e.id).collect();
        assert_eq!(ids, (1..=60).collect::<Vec<u64>>());

        // Settling one of two pinned approvals and trimming it away keeps the floor while the second pin remains.
        let mut two_pins: Vec<EventRecord> = vec![
            EventRecord::from_value(json!({"id": 5, "type": "approval", "aid": "open-5"})).unwrap(),
            EventRecord::from_value(json!({"id": 15, "type": "approval", "aid": "open-15"})).unwrap(),
        ];
        two_pins.extend((51..=60).map(|id| mk_event(id, "assistant")));
        let mut outcomes2 = HashMap::new();
        outcomes2.insert("open-5".to_string(), json!({"decision": "allow"}));
        let mut floor2 = Some(51);
        assert!(trim_events_tail(&mut two_pins, 11, &outcomes2, &mut floor2));
        assert_eq!(floor2, Some(51));
        assert_eq!(earlier_before_cursor(&two_pins, floor2), Some(51));
    }

    #[test]
    fn thread_caches_lru_evicts_oldest_and_trims_parked_events() {
        let mut st = UiState::default();
        for i in 0..=MAX_THREAD_CACHES {
            let mut cache = ThreadChatCache::default();
            if i == 0 {
                cache.events = (1..=(MAX_RETAINED_EVENTS as u64 + 25)).map(|id| mk_event(id, "assistant")).collect();
                cache.has_more = false;
            }
            st.cache_thread(format!("t{i}"), cache);
            if i == 1 {
                // Touch t0 so t1 becomes the oldest candidate once the cap is exceeded.
                let _ = st.touch_thread_cache("t0");
            }
        }
        assert_eq!(st.thread_caches.len(), MAX_THREAD_CACHES);
        assert!(st.thread_caches.contains_key("t0"), "touched t0 must survive LRU eviction");
        assert!(!st.thread_caches.contains_key("t1"), "least-recently-used t1 must be evicted");
        let t0 = st.take_thread_cache("t0").unwrap();
        assert_eq!(t0.events.len(), MAX_RETAINED_EVENTS);
        assert!(t0.has_more, "trimming parked thread events sets has_more");
        assert!(!st.thread_caches.contains_key("t0"));

        st.clear_thread_caches();
        assert!(st.thread_caches.is_empty());
        assert!(st.thread_cache_order.is_empty());
    }
}
