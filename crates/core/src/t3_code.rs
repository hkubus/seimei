//! T3 Code integration: streamable HTTP MCP client and `SessionSource` for T3 Code threads.
//! Configured under `[plugins.t3code]` in config.toml (`url`, `token_file`, optional `ca_file` and `settled`).

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use chrono::DateTime;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use seimei_proto::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::paths::expand;
use crate::sessions::{self, Live, OpenCall, Own, Pending, SendOutcome, SessionSource};
use crate::tasks::ExternalTask;
use crate::transcripts::summary;
use crate::util::{as_text, chars, config_file, sha256_hex};

/// The kind its rows carry in the session list.
pub const KIND: &str = "t3code";
/// Synthetic PID key band for T3 Code threads (`dsh` is 1, `vibe` is 2, `agy` is 3).
const BAND: i64 = 4;
/// Default token file path under the user's config folder.
pub const TOKEN_FILE: &str = "~/.config/seimei/t3code-token";
/// Maximum characters kept for tool results on the session page.
const RESULT: usize = 4000;
/// Maximum characters kept for user and assistant messages on the session page.
const MSG_CHARS: usize = 16000;
/// Cache lifetime for `t3_project_list` so `scan` avoids fetching projects on every tick.
const PROJECTS_TTL: Duration = Duration::from_secs(60);

/// SessionSource implementation for T3 Code.
pub struct Source;
pub static SOURCE: Source = Source;

#[derive(Clone, Debug, Default)]
pub(crate) struct ProjectInfo {
    pub(crate) title: String,
    pub(crate) root: String,
}

type ProjectsEntry = (String, Instant, HashMap<String, ProjectInfo>);
type ClientEntry = Option<(Config, Arc<Client>)>;
type FileStamp = Option<(u64, Option<SystemTime>)>;

struct ConfigCache {
    cfg_path: PathBuf,
    cfg_stamp: FileStamp,
    token_path: Option<PathBuf>,
    token_stamp: FileStamp,
    value: Option<Config>,
}

/// Cached API fingerprint per thread id so intermediate follow ticks avoid remote calls.
static API_STAMPS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
/// Cached `projectId -> ProjectInfo` map keyed by server URL.
static PROJECTS_CACHE: LazyLock<Mutex<ProjectsEntry>> =
    LazyLock::new(|| Mutex::new((String::new(), Instant::now() - PROJECTS_TTL * 2, HashMap::new())));
/// Cached shared client keyed by `(url, token, ca_file)` so HTTP/2 and MCP sessions are reused.
static CLIENT_CACHE: LazyLock<Mutex<ClientEntry>> = LazyLock::new(Default::default);
/// Cached parsed `[plugins.t3code]` config, revalidated by file size and mtime.
static CONFIG_CACHE: LazyLock<Mutex<Option<ConfigCache>>> = LazyLock::new(Default::default);
/// Latest rows from `live()`, reused by `inbox_rows` so the inbox loop never polls the network.
static LAST_LIVE: LazyLock<Mutex<Vec<Live>>> = LazyLock::new(Default::default);
/// Latest authoritative board snapshot from `live()`, consumed by `Watcher::run` to sync the task board.
static LAST_BOARD_SYNC: LazyLock<Mutex<Option<Vec<ExternalTask>>>> = LazyLock::new(Default::default);

/// Take the latest active T3 Code thread snapshot produced by `live()`, if a poll succeeded since the last call.
pub fn take_board_snapshot() -> Option<Vec<ExternalTask>> {
    LAST_BOARD_SYNC.lock().unwrap().take()
}

/// Drop idle T3 Code caches so inactive periods release heap memory.
pub fn evict_idle() {
    let mut stamps = API_STAMPS.lock().unwrap();
    stamps.clear();
    stamps.shrink_to_fit();
    drop(stamps);
    let mut projs = PROJECTS_CACHE.lock().unwrap();
    if projs.1.elapsed() >= PROJECTS_TTL {
        projs.2.clear();
        projs.2.shrink_to_fit();
    }
    drop(projs);
    let mut live = LAST_LIVE.lock().unwrap();
    live.clear();
    live.shrink_to_fit();
    *LAST_BOARD_SYNC.lock().unwrap() = None;
}

/// Dedicated single-threaded tokio runtime on its own OS thread for sync `SessionSource` calls.
/// This avoids panicking when `sessions::live` is called from inside an async tokio worker thread.
static SYNC_RT: LazyLock<tokio::runtime::Handle> = LazyLock::new(|| {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("seimei-t3code".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("t3code runtime");
            let _ = tx.send(rt.handle().clone());
            rt.block_on(std::future::pending::<()>());
        })
        .expect("t3code thread");
    rx.recv().expect("t3code runtime handle")
});

fn run_sync<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    SYNC_RT.spawn(async move {
        let _ = tx.send(fut.await);
    });
    rx.blocking_recv().expect("t3code sync task")
}

/// Connection settings for a T3 Code MCP server.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub url: String,
    pub token: String,
    pub ca_file: Option<String>,
    pub settled: bool,
}

impl Config {
    /// Build from a `[plugins.t3code]` TOML table.
    pub fn from_table(cfg: &toml::Table) -> Result<Self, String> {
        let url = cfg
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("t3code: set [plugins.t3code] url in config.toml")?;
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(format!("t3code: url must start with http:// or https://, got {url}"));
        }
        let token_path = cfg.get("token_file").and_then(|v| v.as_str()).unwrap_or(TOKEN_FILE);
        let token_expanded = expand(token_path);
        let token = fs::read_to_string(&token_expanded)
            .map_err(|e| format!("t3code: cannot read token_file {token_path}: {e}"))?
            .trim()
            .to_string();
        if token.is_empty() {
            return Err(format!("t3code: token_file {token_path} is empty"));
        }
        let ca_file = cfg.get("ca_file").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(expand);
        let settled = cfg.get("settled").and_then(|v| v.as_bool()).unwrap_or(false);
        Ok(Config { url: url.to_string(), token, ca_file, settled })
    }
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// Load `[plugins.t3code]` from config.toml when configured and readable, caching until either file changes.
pub fn configured() -> Option<Config> {
    let cfg_path = config_file();
    let cfg_stamp = file_stamp(&cfg_path);
    {
        let cache = CONFIG_CACHE.lock().unwrap();
        if let Some(c) = cache.as_ref()
            && c.cfg_path == cfg_path
            && c.cfg_stamp == cfg_stamp
            && c.token_path.as_deref().map(file_stamp) == c.token_path.as_ref().map(|_| c.token_stamp)
        {
            return c.value.clone();
        }
    }
    let mut token_path = None;
    let mut token_stamp = None;
    let value = (|| -> Option<Config> {
        let text = fs::read_to_string(&cfg_path).ok()?;
        let root: toml::Table = text.parse().ok()?;
        let table = root.get("plugins")?.as_table()?.get("t3code")?.as_table()?;
        let raw_token = table.get("token_file").and_then(|v| v.as_str()).unwrap_or(TOKEN_FILE);
        let tp = PathBuf::from(expand(raw_token));
        token_stamp = file_stamp(&tp);
        token_path = Some(tp);
        Config::from_table(table).ok()
    })();
    *CONFIG_CACHE.lock().unwrap() =
        Some(ConfigCache { cfg_path, cfg_stamp, token_path, token_stamp, value: value.clone() });
    value
}

/// Streamable HTTP MCP client for a T3 Code server.
pub struct Client {
    url: String,
    token: String,
    http: reqwest::Client,
    session_id: Mutex<Option<String>>,
    next_id: Mutex<u64>,
}

impl Client {
    pub fn new(cfg: &Config) -> Result<Self, String> {
        let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(30));
        if let Some(ca) = &cfg.ca_file {
            let pem = fs::read(ca).map_err(|e| format!("t3code: cannot read ca_file {ca}: {e}"))?;
            let cert =
                reqwest::Certificate::from_pem(&pem).map_err(|e| format!("t3code: invalid ca_file {ca}: {e}"))?;
            builder = builder.add_root_certificate(cert);
        }
        let http = builder.build().map_err(|e| format!("t3code: http client: {e}"))?;
        Ok(Client {
            url: cfg.url.clone(),
            token: cfg.token.clone(),
            http,
            session_id: Mutex::new(None),
            next_id: Mutex::new(1),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn alloc_id(&self) -> u64 {
        let mut id = self.next_id.lock().unwrap();
        let cur = *id;
        *id += 1;
        cur
    }

    fn headers(&self, session: Option<&str>) -> Result<HeaderMap, String> {
        let mut h = HeaderMap::new();
        let auth = HeaderValue::from_str(&format!("Bearer {}", self.token))
            .map_err(|_| "t3code: token contains invalid header characters".to_string())?;
        h.insert(AUTHORIZATION, auth);
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        h.insert(ACCEPT, HeaderValue::from_static("application/json, text/event-stream"));
        if let Some(sid) = session
            && let Ok(val) = HeaderValue::from_str(sid)
        {
            h.insert(HeaderName::from_static("mcp-session-id"), val);
        }
        Ok(h)
    }

    async fn post_rpc(&self, body: &Value, timeout: Duration) -> Result<(u16, Option<String>, Value), String> {
        let sid = self.session_id.lock().unwrap().clone();
        let headers = self.headers(sid.as_deref())?;
        let resp = self
            .http
            .post(&self.url)
            .headers(headers)
            .timeout(timeout)
            .json(body)
            .send()
            .await
            .map_err(|e| format!("t3code: request failed: {e}"))?;
        let status = resp.status().as_u16();
        let new_sid = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
        let ctype = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
        let text = resp.text().await.map_err(|e| format!("t3code: read body: {e}"))?;
        if status >= 400 {
            return Ok((status, new_sid, json!({"_http_error": chars(text.trim(), 400)})));
        }
        if text.trim().is_empty() {
            return Ok((status, new_sid, Value::Null));
        }
        let parsed = if ctype.contains("text/event-stream") {
            parse_sse_rpc(&text, body.get("id"))?
        } else {
            serde_json::from_str(&text).map_err(|e| format!("t3code: invalid JSON response: {e}"))?
        };
        Ok((status, new_sid, parsed))
    }

    async fn ensure_initialized(&self, timeout: Duration) -> Result<(), String> {
        if self.session_id.lock().unwrap().is_some() {
            return Ok(());
        }
        let init_id = self.alloc_id();
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "seimei", "version": "1.0.0"}
            }
        });
        let (status, new_sid, resp) = self.post_rpc(&init_req, timeout).await?;
        if status >= 400 {
            return Err(format!("t3code: initialize HTTP {status}: {}", as_text(&resp["_http_error"])));
        }
        if let Some(err) = resp.get("error") {
            return Err(format!("t3code: initialize error: {}", as_text(&err["message"])));
        }
        // Store the server's session id, or an empty marker for stateless HTTP MCP servers.
        *self.session_id.lock().unwrap() = Some(new_sid.unwrap_or_default());
        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let _ = self.post_rpc(&notif, Duration::from_secs(5)).await;
        Ok(())
    }

    /// Call one MCP tool on the T3 Code server and decode its structured or JSON-text result.
    pub async fn call_tool(&self, name: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        for attempt in 0..2 {
            self.ensure_initialized(timeout).await?;
            let id = self.alloc_id();
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": args}
            });
            let (status, new_sid, resp) = self.post_rpc(&req, timeout).await?;
            if let Some(sid) = new_sid
                && !sid.is_empty()
            {
                *self.session_id.lock().unwrap() = Some(sid);
            }
            // Retry once after re-initializing when a stateful server drops an expired session.
            if (status == 400 || status == 404) && attempt == 0 {
                *self.session_id.lock().unwrap() = None;
                continue;
            }
            if status >= 400 {
                return Err(format!("t3code: {name} HTTP {status}: {}", as_text(&resp["_http_error"])));
            }
            if let Some(err) = resp.get("error") {
                let msg = err["message"].as_str().unwrap_or("unknown MCP error");
                return Err(format!("t3code: {name}: {msg}"));
            }
            let result = resp.get("result").cloned().unwrap_or(Value::Null);
            return decode_tool_result(name, &result);
        }
        Err(format!("t3code: {name} failed after re-initializing session"))
    }
}

/// Parse the JSON-RPC message matching `req_id` from a Streamable HTTP SSE body.
fn parse_sse_rpc(body: &str, req_id: Option<&Value>) -> Result<Value, String> {
    let mut last = None;
    let mut data_buf = String::new();
    for line in body.lines().chain(std::iter::once("")) {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            if !data_buf.is_empty() {
                data_buf.push('\n');
            }
            data_buf.push_str(rest.trim_start());
        } else if line.is_empty() && !data_buf.is_empty() {
            if let Ok(v) = serde_json::from_str::<Value>(&data_buf) {
                if req_id.is_some() && v.get("id") == req_id {
                    return Ok(v);
                }
                last = Some(v);
            }
            data_buf.clear();
        }
    }
    last.ok_or_else(|| "t3code: empty SSE response".to_string())
}

/// Decode an MCP `tools/call` result into its JSON payload or an error string.
fn decode_tool_result(name: &str, result: &Value) -> Result<Value, String> {
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| (c["type"] == "text").then(|| c["text"].as_str()).flatten())
        .collect::<Vec<_>>()
        .join("\n");
    if is_error {
        let msg = if text.is_empty() { format!("t3code: {name} returned an error") } else { text };
        return Err(msg);
    }
    if let Some(sc) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return Ok(sc.clone());
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text)))
}

fn shared_client(cfg: &Config) -> Result<Arc<Client>, String> {
    let mut slot = CLIENT_CACHE.lock().unwrap();
    if let Some((saved, client)) = slot.as_ref()
        && saved == cfg
    {
        return Ok(client.clone());
    }
    let client = Arc::new(Client::new(cfg)?);
    *slot = Some((cfg.clone(), client.clone()));
    Ok(client)
}

/// Synthetic session key for T3 Code thread `tid`.
pub fn key(tid: &str) -> i64 {
    sessions::synthetic_key(BAND, tid)
}

/// Whether `pid` is a T3 Code thread's synthetic session key.
pub fn is_key(pid: i64) -> bool {
    sessions::in_key_band(BAND, pid)
}

fn parse_rfc3339(v: &Value) -> f64 {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp() as f64 + f64::from(dt.timestamp_subsec_nanos()) / 1e9)
        .unwrap_or(0.0)
}

/// Map T3 Code's thread status to seimei's session status vocabulary.
fn map_status(status: &str, pending_count: u64) -> String {
    if pending_count > 0 || status == "waiting" {
        return "waiting: question".into();
    }
    match status {
        "running" | "starting" | "preparing" | "queued" => "busy".into(),
        "failed" => "failed".into(),
        _ => "idle".into(),
    }
}

/// Map T3 Code's thread status to seimei's task board states.
pub fn map_task_state(status: &str, pending_count: u64) -> &'static str {
    if pending_count > 0 || status == "waiting" {
        return "asks";
    }
    match status {
        "running" | "starting" | "preparing" | "queued" => "running",
        "interrupted" | "failed" | "error" | "cancelled" | "rolled_back" => "paused",
        _ => "review",
    }
}

/// Deterministic task board id for T3 Code thread `tid`, distinct from `#NN` and `tNN`.
pub fn task_id(tid: &str) -> String {
    format!("t3:{}", &sha256_hex(tid.as_bytes())[..8])
}

fn non_empty_str(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn path_leaf(p: &str) -> Option<String> {
    Path::new(p).file_name().and_then(|n| n.to_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Extract git branch or worktree label from a T3 Code thread payload, when present.
pub(crate) fn extract_branch(t: &Value) -> Option<String> {
    if let Some(b) = [
        non_empty_str(&t["branch"]),
        non_empty_str(&t["gitBranch"]),
        non_empty_str(&t["workspace"]["branch"]),
        non_empty_str(&t["worktreeName"]),
        non_empty_str(&t["worktree"]["branch"]),
        non_empty_str(&t["worktree"]["name"]),
    ]
    .into_iter()
    .flatten()
    .next()
    {
        return Some(b.to_string());
    }
    if let Some(wt) = non_empty_str(&t["worktree"]) {
        return if wt.starts_with('/') || wt.starts_with('~') { path_leaf(wt) } else { Some(wt.to_string()) };
    }
    [
        non_empty_str(&t["worktreePath"]),
        non_empty_str(&t["workspace"]["worktreePath"]),
        non_empty_str(&t["worktree"]["path"]),
    ]
    .into_iter()
    .flatten()
    .find_map(path_leaf)
}

/// Owner label for a mirrored T3 Code task.
pub(crate) fn board_owner(model: Option<&str>) -> String {
    match model.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) => format!("{KIND} ({m})"),
        None => KIND.into(),
    }
}

fn project_name(t: &Value, info: Option<&ProjectInfo>) -> String {
    if let Some(title) = info.map(|p| p.title.trim()).filter(|s| !s.is_empty()) {
        return title.to_string();
    }
    for field in ["projectTitle", "projectName"] {
        if let Some(name) = non_empty_str(&t[field]) {
            return name.to_string();
        }
    }
    if let Some(root) = info.map(|p| p.root.as_str()).filter(|s| !s.is_empty())
        && let Some(leaf) = path_leaf(root)
    {
        return leaf;
    }
    KIND.into()
}

/// Build task board entries for active (unsettled, top-level) T3 Code threads.
pub(crate) fn external_tasks_from_threads(
    threads: &[Value],
    projects: &HashMap<String, ProjectInfo>,
    own: &Own,
) -> Vec<ExternalTask> {
    let mut out = vec![];
    for t in threads {
        let tid = as_text(&t["threadId"]);
        if tid.is_empty() || t["parentThreadId"].is_string() || own.contains_key(&tid) {
            continue;
        }
        if t["settled"].as_bool() == Some(true) {
            continue;
        }
        let title = t["title"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let name = title.map_or_else(|| format!("t3 {}", chars(&tid, 8)), String::from);
        let pid_str = as_text(&t["projectId"]);
        let project = project_name(t, projects.get(&pid_str));
        let status_raw = t["status"].as_str().unwrap_or("idle");
        let pending = t["pendingRequestCount"].as_u64().unwrap_or(0);
        out.push(ExternalTask {
            id: task_id(&tid),
            external_id: tid.clone(),
            title: name,
            project,
            owner: board_owner(t["model"].as_str()),
            state: map_task_state(status_raw, pending).to_string(),
            branch: extract_branch(t),
            session_pid: Some(key(&tid)),
        });
    }
    out
}

/// Fetch and cache `projectId -> ProjectInfo` for the configured server.
fn projects(client: &Arc<Client>) -> HashMap<String, ProjectInfo> {
    {
        let cache = PROJECTS_CACHE.lock().unwrap();
        if cache.0 == client.url() && cache.1.elapsed() < PROJECTS_TTL {
            return cache.2.clone();
        }
    }
    let c = client.clone();
    let fetched =
        run_sync(async move { c.call_tool("t3_project_list", json!({"limit": 100}), Duration::from_secs(5)).await });
    let mut map = HashMap::new();
    if let Ok(val) = fetched {
        for p in val["projects"].as_array().into_iter().flatten() {
            let id = as_text(&p["id"]);
            let title = as_text(&p["title"]);
            let root = as_text(&p["workspaceRoot"]);
            if !id.is_empty() && (!title.is_empty() || !root.is_empty()) {
                map.insert(id, ProjectInfo { title, root });
            }
        }
    }
    let mut cache = PROJECTS_CACHE.lock().unwrap();
    *cache = (client.url().to_string(), Instant::now(), map.clone());
    map
}

/// Active T3 Code threads as rows of seimei's session list, newest activity first.
pub fn live(own: &Own) -> Vec<Live> {
    let Some(cfg) = configured() else {
        LAST_LIVE.lock().unwrap().clear();
        *LAST_BOARD_SYNC.lock().unwrap() = None;
        return vec![];
    };
    let Ok(client) = shared_client(&cfg) else {
        *LAST_BOARD_SYNC.lock().unwrap() = None;
        return vec![];
    };
    let projs = projects(&client);
    let settled = cfg.settled;
    let c = client.clone();
    let res = run_sync(async move {
        let mut args = json!({"allProjects": true, "includeSubagents": false, "limit": 50});
        if !settled {
            args["settled"] = json!(false);
        }
        c.call_tool("t3_thread_list", args, Duration::from_secs(6)).await
    });
    let Ok(val) = res else {
        *LAST_BOARD_SYNC.lock().unwrap() = None;
        return vec![];
    };
    let threads = val["threads"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let board_tasks = external_tasks_from_threads(threads, &projs, own);
    *LAST_BOARD_SYNC.lock().unwrap() = Some(board_tasks);

    let mut all_rows = vec![];
    for t in threads {
        let tid = as_text(&t["threadId"]);
        if tid.is_empty() || t["parentThreadId"].is_string() {
            continue;
        }
        let title = t["title"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let name = title.map_or_else(|| format!("t3 {}", chars(&tid, 8)), String::from);
        let pid_str = as_text(&t["projectId"]);
        let cwd = projs.get(&pid_str).map(|p| p.root.clone()).unwrap_or_default();
        let created = parse_rfc3339(&t["createdAt"]);
        let updated = parse_rfc3339(&t["updatedAt"]);
        let status_raw = t["status"].as_str().unwrap_or("idle");
        let pending = t["pendingRequestCount"].as_u64().unwrap_or(0);
        let rec = json!({
            "sessionId": tid,
            "t3code": {
                "url": cfg.url,
                "projectId": pid_str,
                "model": t["model"],
                "provider": t["providerInstanceId"],
                "link": t["link"],
                "inbox": sessions::inbox_path(KIND, &tid),
            }
        });
        all_rows.push(Live {
            name,
            pid: key(&tid),
            session_id: tid,
            status: map_status(status_raw, pending),
            since: if updated > 0.0 { updated } else { created },
            active: if updated > 0.0 { updated } else { created },
            cwd,
            kind: KIND.into(),
            rec,
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        });
    }
    all_rows.sort_by(|a, b| b.active.total_cmp(&a.active));
    *LAST_LIVE.lock().unwrap() = all_rows.clone();
    all_rows.into_iter().filter(|r| !own.contains_key(&r.session_id)).collect()
}

fn client_from_config() -> Result<Arc<Client>, String> {
    let cfg = configured().ok_or("t3code is not configured in config.toml")?;
    shared_client(&cfg)
}

/// Extract tool call name, input, and output from a T3 Code `dynamic_tool` item's JSON text.
fn parse_tool_item(item: &Value) -> (String, Value, Option<String>) {
    let raw = item["text"].as_str().unwrap_or("");
    if let Ok(obj) = serde_json::from_str::<Value>(raw) {
        let name = obj["toolName"].as_str().or_else(|| item["title"].as_str()).unwrap_or("tool").to_string();
        let input = obj.get("input").cloned().unwrap_or(Value::Null);
        let output = obj.get("output").map(|o| if let Some(s) = o.as_str() { s.to_string() } else { o.to_string() });
        return (name, input, output);
    }
    let name = item["title"].as_str().unwrap_or("tool").to_string();
    (name, Value::Null, (!raw.is_empty()).then(|| raw.to_string()))
}

/// Open calls and pending questions from a `t3_thread_read` payload.
fn brief_from_read(read: &Value) -> Value {
    let mut open = vec![];
    for item in read["items"].as_array().into_iter().flatten() {
        let status = item["status"].as_str().unwrap_or("");
        if status != "running" && status != "in_progress" && status != "pending" {
            continue;
        }
        let kind = item["type"].as_str().unwrap_or("");
        if kind == "user_message" || kind == "assistant_message" {
            continue;
        }
        let id = as_text(&item["itemId"]);
        let ts = item["updatedAt"].as_str().unwrap_or("").to_string();
        let since = parse_rfc3339(&item["updatedAt"]);
        let (name, input, _) = parse_tool_item(item);
        let what =
            item["title"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| summary(&input));
        open.push(OpenCall { id, since, ts, name, input, what, is_ask: false });
    }
    let last = read["items"]
        .as_array()
        .and_then(|arr| arr.iter().rev().find(|i| i["type"] == "assistant_message"))
        .and_then(|i| i["text"].as_str())
        .unwrap_or("");
    sessions::outside_brief(last, &open)
}

/// Convert `t3_thread_read` items into seimei session-page events.
fn page_events(items: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for item in items {
        let pos = item["position"].as_u64().unwrap_or(0);
        let t = parse_rfc3339(&item["updatedAt"]);
        let text = item["text"].as_str().unwrap_or("");
        match item["type"].as_str().unwrap_or("") {
            "user_message" => {
                if !text.is_empty() {
                    out.push(
                        json!({"id": format!("t3:{pos}"), "type": "user", "text": chars(text, MSG_CHARS), "t": t}),
                    );
                }
            }
            "assistant_message" => {
                if !text.is_empty() {
                    out.push(
                        json!({"id": format!("t3:{pos}"), "type": "assistant", "text": chars(text, MSG_CHARS), "t": t}),
                    );
                }
            }
            "reasoning" | "thinking" => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(json!({"id": format!("t3:{pos}"), "type": "reasoning", "text": chars(trimmed, MSG_CHARS), "t": t}));
                }
            }
            "dynamic_tool" | "tool_call" | "command_execution" => {
                let id = as_text(&item["itemId"]);
                let (name, input, output) = parse_tool_item(item);
                let sum = item["title"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| summary(&input));
                let mut ev = json!({"id": id, "type": "tool", "name": name, "tool_id": id, "summary": sum, "t": t});
                if let Some(cmd) = crate::transcripts::full_command(&input, &sum) {
                    ev["command"] = json!(cmd);
                }
                out.push(ev);
                if let Some(out_text) = output {
                    let body = if out_text.chars().count() <= RESULT {
                        out_text
                    } else {
                        format!("{}\n[...]", chars(&out_text, RESULT))
                    };
                    out.push(json!({
                        "id": format!("r:{id}"),
                        "type": "tool_result",
                        "tool_id": id,
                        "error": item["status"] == "failed",
                        "text": body,
                        "t": t,
                    }));
                }
            }
            _ => {}
        }
    }
    out
}

/// Last prompts, assistant replies, and open tool calls in the shape of `sessions::peek`.
pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    let client = client_from_config()?;
    let tid = row.session_id.clone();
    let limit = (count * 4).clamp(10, 80);
    let read = run_sync(async move {
        client
            .call_tool(
                "t3_thread_read",
                json!({"threadId": tid, "view": "messages", "limit": limit, "maxCharsPerItem": 4000}),
                Duration::from_secs(10),
            )
            .await
    })?;
    let (mut users, mut texts) = (vec![], vec![]);
    for item in read["items"].as_array().into_iter().flatten() {
        let ts = item["updatedAt"].as_str().unwrap_or("").to_string();
        let txt = item["text"].as_str().unwrap_or("").to_string();
        if txt.is_empty() {
            continue;
        }
        match item["type"].as_str().unwrap_or("") {
            "user_message" => users.push((ts, txt)),
            "assistant_message" => texts.push((ts, txt)),
            _ => {}
        }
    }
    let pending: Vec<Pending> = vec![];
    Ok(sessions::peek_value(&users, &texts, pending, "ask_question", count))
}

/// Page timeline from item position `from`, plus open question and running tool call.
pub fn page(row: &Live, from: Option<u64>) -> Result<(Value, Value), String> {
    let client = client_from_config()?;
    let tid = row.session_id.clone();
    let mut args = json!({"threadId": tid, "view": "activity", "limit": 80, "maxCharsPerItem": MSG_CHARS});
    if let Some(pos) = from {
        args["afterPosition"] = json!(pos);
    }
    let read = run_sync(async move { client.call_tool("t3_thread_read", args, Duration::from_secs(10)).await })?;
    let items = read["items"].as_array().cloned().unwrap_or_default();
    let next = read["nextPosition"]
        .as_u64()
        .or_else(|| items.last().and_then(|i| i["position"].as_u64()))
        .unwrap_or_else(|| from.unwrap_or(0));
    let timeline = json!({"events": page_events(&items), "next": next, "reset": false});
    let open = brief_from_read(&read);
    Ok((timeline, open))
}

/// Local fingerprint from the row already fetched by `Watcher::run`, avoiding per-thread network calls.
fn row_stamp(row: &Live) -> u64 {
    let mut h = DefaultHasher::new();
    row.status.hash(&mut h);
    row.active.to_bits().hash(&mut h);
    h.finish().max(1)
}

/// Async API fingerprint for an actively viewed T3 Code thread, throttled to every 4th tick (~1 s).
async fn api_stamp_async(tid: String, tick: u64) -> Option<u64> {
    if !tick.is_multiple_of(4)
        && let Some(&cached) = API_STAMPS.lock().unwrap().get(&tid)
    {
        return Some(cached);
    }
    let stamp = match client_from_config() {
        Ok(client) => {
            let read = client
                .call_tool(
                    "t3_thread_read",
                    json!({"threadId": &tid, "view": "activity", "limit": 1, "maxCharsPerItem": 128}),
                    Duration::from_secs(2),
                )
                .await;
            match read {
                Ok(read) => {
                    let mut h = DefaultHasher::new();
                    read["thread"]["itemCount"].as_u64().hash(&mut h);
                    read["thread"]["status"].as_str().hash(&mut h);
                    read["thread"]["updatedAt"].as_str().hash(&mut h);
                    read["nextPosition"].as_u64().hash(&mut h);
                    h.finish().max(1)
                }
                Err(_) => 0,
            }
        }
        Err(_) => 0,
    };
    let mut cache = API_STAMPS.lock().unwrap();
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(tid, stamp);
    Some(stamp)
}

impl SessionSource for Source {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn app(&self) -> &'static str {
        "T3 Code"
    }

    fn key_band(&self) -> i64 {
        BAND
    }

    fn scan(&self, own: &Own) -> Vec<Live> {
        live(own)
    }

    fn inbox_rows(&self, own: &Own) -> Vec<Live> {
        if configured().is_none() {
            LAST_LIVE.lock().unwrap().clear();
            return vec![];
        }
        LAST_LIVE.lock().unwrap().iter().filter(|r| !own.contains_key(&r.session_id)).cloned().collect()
    }

    fn pid_text(&self, row: &Live) -> String {
        let model = row.rec["t3code"]["model"].as_str().unwrap_or("");
        if model.is_empty() { "T3 Code thread".into() } else { format!("T3 Code ({model})") }
    }

    fn page_transport(&self, _row: &Live) -> (Option<&'static str>, Value) {
        (Some(KIND), Value::Null)
    }

    fn peek(&self, row: &Live, count: usize) -> Result<Value, String> {
        peek(row, count)
    }

    fn page(&self, row: &Live, from: Option<u64>) -> Result<(Value, Value), String> {
        page(row, from)
    }

    fn send(&self, row: &Live, text: &str) -> BoxFuture<Result<SendOutcome, String>> {
        let tid = row.session_id.clone();
        let msg = text.to_string();
        Box::pin(async move {
            let client = client_from_config()?;
            let res = client
                .call_tool(
                    "t3_thread_send",
                    json!({"threadId": tid, "message": msg, "mode": "auto"}),
                    Duration::from_secs(15),
                )
                .await?;
            let mode = res["deliveryMode"].as_str().or_else(|| res["mode"].as_str()).unwrap_or("sent");
            Ok(SendOutcome { via: Some(KIND), note: Some(format!("delivered to T3 Code ({mode})")) })
        })
    }

    fn can_stop(&self, _row: &Live) -> bool {
        true
    }

    fn stop(&self, row: &Live) -> BoxFuture<Result<(), String>> {
        let tid = row.session_id.clone();
        Box::pin(async move {
            let client = client_from_config()?;
            client.call_tool("t3_thread_interrupt", json!({"threadId": tid}), Duration::from_secs(10)).await?;
            Ok(())
        })
    }

    fn fingerprint(&self, row: &Live, _tick: u64) -> Option<u64> {
        Some(row_stamp(row))
    }

    fn remote_fingerprint(&self, row: &Live, tick: u64) -> Option<BoxFuture<Option<u64>>> {
        let tid = row.session_id.clone();
        Some(Box::pin(api_stamp_async(tid, tick)))
    }
}

/// Check whether a token file exists at the default path (used by `seimei setup`).
pub fn token_present() -> bool {
    Path::new(&expand(TOKEN_FILE)).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn key_band_is_distinct_from_other_sources() {
        let k = key("thread-1");
        assert!(is_key(k));
        assert!(!crate::dsh_web::is_key(k));
        assert!(!crate::vibe::is_key(k));
        assert!(!crate::agy::is_key(k));
    }

    #[test]
    fn status_mapping_covers_running_waiting_failed_and_idle() {
        assert_eq!(map_status("running", 0), "busy");
        assert_eq!(map_status("starting", 0), "busy");
        assert_eq!(map_status("queued", 0), "busy");
        assert_eq!(map_status("waiting", 0), "waiting: question");
        assert_eq!(map_status("running", 1), "waiting: question");
        assert_eq!(map_status("failed", 0), "failed");
        assert_eq!(map_status("completed", 0), "idle");
        assert_eq!(map_status("idle", 0), "idle");
    }

    #[test]
    fn task_state_mapping_covers_all_thread_states() {
        assert_eq!(map_task_state("running", 0), "running");
        assert_eq!(map_task_state("starting", 0), "running");
        assert_eq!(map_task_state("preparing", 0), "running");
        assert_eq!(map_task_state("queued", 0), "running");
        assert_eq!(map_task_state("waiting", 0), "asks");
        assert_eq!(map_task_state("running", 1), "asks");
        assert_eq!(map_task_state("idle", 2), "asks");
        assert_eq!(map_task_state("idle", 0), "review");
        assert_eq!(map_task_state("completed", 0), "review");
        assert_eq!(map_task_state("interrupted", 0), "paused");
        assert_eq!(map_task_state("failed", 0), "paused");
        assert_eq!(map_task_state("error", 0), "paused");
        assert_eq!(map_task_state("cancelled", 0), "paused");
        assert_eq!(map_task_state("rolled_back", 0), "paused");
    }

    #[test]
    fn extract_branch_reads_branch_and_worktree_fields() {
        assert_eq!(
            extract_branch(&json!({"branch": "feat/t3code-tasks-sync"})).as_deref(),
            Some("feat/t3code-tasks-sync")
        );
        assert_eq!(extract_branch(&json!({"gitBranch": "fix/auth"})).as_deref(), Some("fix/auth"));
        assert_eq!(extract_branch(&json!({"workspace": {"branch": "main"}})).as_deref(), Some("main"));
        assert_eq!(extract_branch(&json!({"worktreeName": "wt-login"})).as_deref(), Some("wt-login"));
        assert_eq!(
            extract_branch(&json!({"worktreePath": "/opt/worktrees/app/feat-sync"})).as_deref(),
            Some("feat-sync")
        );
        assert_eq!(extract_branch(&json!({"worktree": "/tmp/wt/demo"})).as_deref(), Some("demo"));
        assert_eq!(extract_branch(&json!({"worktree": "demo-wt"})).as_deref(), Some("demo-wt"));
        assert_eq!(extract_branch(&json!({"branch": "   "})), None);
        assert_eq!(extract_branch(&json!({})), None);
    }

    #[test]
    fn external_tasks_filters_settled_subagents_and_own_and_maps_fields() {
        let mut projs = HashMap::new();
        projs.insert("p1".into(), ProjectInfo { title: "seimei".into(), root: "/repo/seimei".into() });
        projs.insert("p2".into(), ProjectInfo { title: String::new(), root: "/srv/worker-app".into() });
        let mut own = Own::new();
        own.insert("th-own".into(), "shikigami dev".into());

        let threads = vec![
            json!({
                "threadId": "th-active",
                "projectId": "p1",
                "title": "Sync tasks board",
                "status": "running",
                "model": "model-a",
                "branch": "feat/sync",
                "settled": false
            }),
            json!({
                "threadId": "th-ask",
                "projectId": "p2",
                "title": "Clarify config",
                "status": "idle",
                "pendingRequestCount": 1,
                "settled": false
            }),
            json!({
                "threadId": "th-settled",
                "projectId": "p1",
                "title": "Already finished",
                "status": "completed",
                "settled": true
            }),
            json!({
                "threadId": "th-sub",
                "parentThreadId": "th-active",
                "projectId": "p1",
                "title": "Subagent helper",
                "status": "running",
                "settled": false
            }),
            json!({
                "threadId": "th-own",
                "projectId": "p1",
                "title": "Owned by shikigami",
                "status": "running",
                "settled": false
            }),
            json!({
                "threadId": "th-scratch",
                "title": "",
                "status": "interrupted",
                "settled": false
            }),
        ];

        let tasks = external_tasks_from_threads(&threads, &projs, &own);
        assert_eq!(tasks.len(), 3);

        assert_eq!(tasks[0].id, task_id("th-active"));
        assert!(tasks[0].id.starts_with("t3:"));
        assert_eq!(tasks[0].external_id, "th-active");
        assert_eq!(tasks[0].project, "seimei");
        assert_eq!(tasks[0].title, "Sync tasks board");
        assert_eq!(tasks[0].owner, "t3code (model-a)");
        assert_eq!(tasks[0].state, "running");
        assert_eq!(tasks[0].branch.as_deref(), Some("feat/sync"));
        assert_eq!(tasks[0].session_pid, Some(key("th-active")));

        assert_eq!(tasks[1].project, "worker-app");
        assert_eq!(tasks[1].owner, "t3code");
        assert_eq!(tasks[1].state, "asks");
        assert_eq!(tasks[1].branch, None);

        assert_eq!(tasks[2].project, "t3code");
        assert_eq!(tasks[2].title, "t3 th-scrat");
        assert_eq!(tasks[2].state, "paused");
    }

    #[test]
    fn parse_sse_extracts_matching_jsonrpc_response() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"ok\\\":true}\"}]}}\n\n";
        let v = parse_sse_rpc(sse, Some(&json!(7))).unwrap();
        assert_eq!(v["id"], 7);
        let decoded = decode_tool_result("test", &v["result"]).unwrap();
        assert_eq!(decoded["ok"], true);
    }

    #[test]
    fn page_events_maps_messages_reasoning_and_tools() {
        let items = vec![
            json!({"position": 1, "type": "user_message", "text": "fix the build", "updatedAt": "2026-11-30T00:00:00Z"}),
            json!({"position": 2, "type": "reasoning", "text": "checking Cargo.toml", "updatedAt": "2026-11-30T00:00:01Z"}),
            json!({"position": 3, "itemId": "tool-1", "type": "dynamic_tool", "status": "completed", "title": "Read Cargo.toml", "text": "{\"toolName\":\"Read\",\"input\":{\"path\":\"Cargo.toml\"},\"output\":\"[package]\"}", "updatedAt": "2026-11-30T00:00:02Z"}),
            json!({"position": 4, "type": "assistant_message", "text": "Fixed.", "updatedAt": "2026-11-30T00:00:03Z"}),
        ];
        let evs = page_events(&items);
        assert_eq!(evs.len(), 5);
        assert_eq!(evs[0]["type"], "user");
        assert_eq!(evs[1]["type"], "reasoning");
        assert_eq!(evs[2]["type"], "tool");
        assert_eq!(evs[2]["name"], "Read");
        assert_eq!(evs[3]["type"], "tool_result");
        assert_eq!(evs[3]["text"], "[package]");
        assert_eq!(evs[4]["type"], "assistant");
    }

    #[tokio::test]
    async fn client_initializes_and_calls_tool_over_streamable_http() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(
                    req.contains("authorization: Bearer test-secret")
                        || req.contains("Authorization: Bearer test-secret")
                );
                let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let rpc: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = rpc["method"].as_str().unwrap_or("");
                let (status, resp_body) = match method {
                    "initialize" => (
                        "200 OK",
                        json!({"jsonrpc": "2.0", "id": rpc["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {}}}).to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/call" => {
                        let inner = json!({"projects": [{"id": "p1", "title": "demo", "workspaceRoot": "/tmp/demo"}]}).to_string();
                        (
                            "200 OK",
                            json!({"jsonrpc": "2.0", "id": rpc["id"], "result": {"content": [{"type": "text", "text": inner}]}}).to_string(),
                        )
                    }
                    _ => ("400 Bad Request", String::new()),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });

        let cfg =
            Config { url: format!("http://{addr}/mcp"), token: "test-secret".into(), ca_file: None, settled: false };
        let client = Client::new(&cfg).unwrap();
        let val = client.call_tool("t3_project_list", json!({"limit": 5}), Duration::from_secs(5)).await.unwrap();
        assert_eq!(val["projects"][0]["title"], "demo");
        server.join().unwrap();
    }

    #[test]
    fn fingerprint_tracks_row_changes_without_network() {
        let mut row = Live {
            name: "demo".into(),
            pid: key("t-1"),
            session_id: "t-1".into(),
            status: "idle".into(),
            since: 100.0,
            active: 100.0,
            cwd: "/tmp".into(),
            kind: KIND.into(),
            rec: json!({"t3code": {}}),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        };
        let fp1 = SOURCE.fingerprint(&row, 0).unwrap();
        assert_eq!(fp1, SOURCE.fingerprint(&row, 4).unwrap());
        row.active = 101.0;
        let fp2 = SOURCE.fingerprint(&row, 4).unwrap();
        assert_ne!(fp1, fp2);
        row.status = "busy".into();
        let fp3 = SOURCE.fingerprint(&row, 8).unwrap();
        assert_ne!(fp2, fp3);
    }
}
