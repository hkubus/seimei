//! Async HTTP client for seimei's REST API.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::auth::AuthMode;
use crate::models::{
    AsrStatus, AuditResponse, AuthMe, ConfigResponse, DeviceInfo, HistoryResponse, LocalFileResponse, SearchResponse,
    SecretInfo, SendRequest, SlashCommand, SwarmInfo, ThemeSeedRecord, UploadResponse, VoiceStatus, WatchItem,
    WorkerInfo,
};

#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    Unauthorized,
    WrongHost,
    NotFound,
    Status(u16, String),
    Network(String),
    Decode(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Unauthorized => f.write_str("Session expired. Sign in again."),
            ApiError::WrongHost => f.write_str("The server's config names another origin."),
            ApiError::NotFound => f.write_str("Not found."),
            ApiError::Status(code, msg) if msg.is_empty() => write!(f, "HTTP {code}"),
            ApiError::Status(_, msg) => f.write_str(msg),
            ApiError::Network(e) => write!(f, "Couldn't reach the server: {e}"),
            ApiError::Decode(e) => write!(f, "Invalid server response: {e}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Computes the RFC 6454 `Origin` (`scheme://host[:port]`) for a server base URL, stripping any path prefix.
pub fn origin_for_base(base: &str) -> Option<String> {
    let u = url::Url::parse(base).ok()?;
    let origin = u.origin().ascii_serialization();
    (origin != "null").then_some(origin)
}

/// Percent-encodes one URL path segment using RFC 3986 unreserved characters.
pub fn encode_path_segment(seg: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Formats `api/tasks/{tid}/tick`, stripping any leading `#` so numbered IDs do not become URL fragments.
pub fn task_tick_path(tid: &str) -> String {
    let clean = tid.trim().trim_start_matches('#');
    let enc = encode_path_segment(clean);
    format!("api/tasks/{enc}/tick")
}

fn desktop_default_headers() -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::HeaderName::from_static("x-seimei-client"),
        reqwest::header::HeaderValue::from_static("desktop"),
    );
    headers
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
static SHARED_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn shared_http_client() -> &'static reqwest::Client {
    SHARED_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(crate::util::AGENT)
            .default_headers(desktop_default_headers())
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client builds")
    })
}

/// Builds the process-wide HTTP client ahead of the first authenticated request.
pub fn warm_http_client() {
    let _ = shared_http_client();
}

#[derive(Clone)]
pub struct SeimeiClient {
    base: String,
    origin: Option<String>,
    auth: AuthMode,
    http: reqwest::Client,
}

/// Percent-encodes a query-string value (form-urlencoding).
fn form_enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Generates repetitive typed-endpoint wrappers with identical signatures.
macro_rules! endpoint {
    (get $name:ident, $path:literal) => {
        pub async fn $name(&self) -> Result<Value, ApiError> {
            self.get_value($path).await
        }
    };
    (get_typed $name:ident, $ty:ty, $path:literal) => {
        pub async fn $name(&self) -> Result<$ty, ApiError> {
            self.get_json($path).await
        }
    };
    (get_list $name:ident, $ty:ty, $path:literal, $key:literal) => {
        pub async fn $name(&self) -> Result<Vec<$ty>, ApiError> {
            self.get_list($path, $key).await
        }
    };
    (post_empty $name:ident, $path:literal) => {
        pub async fn $name(&self) -> Result<Value, ApiError> {
            self.post_value($path, json!({})).await
        }
    };
    (get_id $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str) -> Result<Value, ApiError> {
            self.get_id($base, id, $action).await
        }
    };
    (post_id_empty $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str) -> Result<Value, ApiError> {
            self.post_id($base, id, $action, json!({})).await
        }
    };
    (post_id_body $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str, body: Value) -> Result<Value, ApiError> {
            self.post_id($base, id, $action, body).await
        }
    };
    (post_id_typed $name:ident, $ty:ty, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str) -> Result<$ty, ApiError> {
            let enc = encode_path_segment(id);
            self.post_json(&format!("{}/{enc}/{}", $base, $action), json!({})).await
        }
    };
}

impl SeimeiClient {
    pub fn new(base: String, auth: AuthMode) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let origin = origin_for_base(&base);
        let http = shared_http_client().clone();
        SeimeiClient { base, origin, auth, http }
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub fn auth(&self) -> &AuthMode {
        &self.auth
    }

    pub fn url(&self, path: &str) -> String {
        let p = path.trim_start_matches('/');
        format!("{}/{p}", self.base)
    }

    fn resolve_url(&self, path_or_rel: &str) -> (String, bool) {
        if path_or_rel.starts_with("http://") || path_or_rel.starts_with("https://") {
            let target_origin = origin_for_base(path_or_rel);
            let same_origin = target_origin.is_some() && target_origin.as_deref() == self.origin.as_deref();
            (path_or_rel.to_string(), same_origin)
        } else {
            (self.url(path_or_rel), true)
        }
    }

    /// Logs in with a password and returns a cookie-authenticated client on success.
    pub async fn login_password(base: &str, password: &str) -> Result<Self, ApiError> {
        let base = base.trim_end_matches('/').to_string();
        let http = shared_http_client().clone();
        let origin = origin_for_base(&base);
        let mut req = http
            .post(format!("{base}/api/auth/password"))
            .timeout(REQUEST_TIMEOUT)
            .json(&json!({ "password": password }));
        if let Some(ref orig) = origin {
            req = req.header("Origin", orig);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let cookie = resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(String::from);
        let body = resp.bytes().await.unwrap_or_default();
        if status == 401 {
            let wait = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["wait"].as_u64());
            let msg = match wait {
                Some(w) if w > 0 => format!("Too many attempts. Try again in {w}s."),
                _ => "Wrong password.".into(),
            };
            return Err(ApiError::Status(401, msg));
        }
        if !(200..300).contains(&status) {
            return Err(status_error(status, &body));
        }
        let auth = match cookie {
            Some(c) => AuthMode::cookie(c),
            None => AuthMode::none(),
        };
        Ok(SeimeiClient { base, origin, auth, http })
    }

    fn apply_auth(req: reqwest::RequestBuilder, hdr: &Option<(&'static str, String)>) -> reqwest::RequestBuilder {
        match hdr {
            Some((k, v)) => req.header(*k, v),
            None => req,
        }
    }

    fn with_origin(&self, req: reqwest::RequestBuilder, method: &Method) -> reqwest::RequestBuilder {
        if *method != Method::GET
            && *method != Method::HEAD
            && let Some(orig) = self.origin()
        {
            req.header("Origin", orig)
        } else {
            req
        }
    }

    async fn get_id(&self, base: &str, id: &str, action: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.get_value(&format!("{base}/{enc}/{action}")).await
    }

    async fn post_id(&self, base: &str, id: &str, action: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("{base}/{enc}/{action}"), body).await
    }

    async fn get_list<T: DeserializeOwned>(&self, path: &str, key: &str) -> Result<Vec<T>, ApiError> {
        let mut v = self.get_value(path).await?;
        serde_json::from_value(v[key].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    async fn request_bytes(&self, method: Method, path: &str, body: Option<Value>) -> Result<Bytes, ApiError> {
        let url = self.url(path);
        let hdr = self.auth.auth_header();
        let mut req = self
            .with_origin(Self::apply_auth(self.http.request(method.clone(), &url), &hdr), &method)
            .timeout(REQUEST_TIMEOUT);
        if let Some(b) = &body {
            req = req.header("Content-Type", "application/json").json(b);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(status_error(status, &bytes));
        }
        Ok(bytes)
    }

    /// Fetches authenticated response bytes with no 60s total timeout (for large downloads and exports).
    pub async fn get_bytes_unbounded(&self, path_or_rel: &str) -> Result<Vec<u8>, ApiError> {
        self.get_bytes_unbounded_with_range(path_or_rel, None).await
    }

    async fn get_bytes_unbounded_with_range(
        &self,
        path_or_rel: &str,
        range: Option<&str>,
    ) -> Result<Vec<u8>, ApiError> {
        let (url, send_auth) = self.resolve_url(path_or_rel);
        let hdr = if send_auth { self.auth.auth_header() } else { None };
        let mut req = self.http.get(&url);
        if let Some((k, v)) = &hdr {
            req = req.header(*k, v);
        }
        if let Some(r) = range {
            req = req.header("Range", r);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(status_error(status, &bytes));
        }
        Ok(bytes.to_vec())
    }

    /// Streams an authenticated GET response directly to `dest_path` with no 60s total timeout.
    pub async fn download_to_file(&self, path_or_rel: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let (url, send_auth) = self.resolve_url(path_or_rel);
        let hdr = if send_auth { self.auth.auth_header() } else { None };
        let mut req = self.http.get(&url);
        if let Some((k, v)) = &hdr {
            req = req.header(*k, v);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let body = resp.bytes().await.unwrap_or_default();
            return Err(status_error(status, &body));
        }
        if let Some(parent) = dest_path.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await.map_err(|e| ApiError::Network(e.to_string()))?;
        }
        let tmp_path = unique_part_path(dest_path);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;
        let mut total: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(ApiError::Network(e.to_string()));
                }
            };
            if let Err(e) = file.write_all(&chunk).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(ApiError::Network(e.to_string()));
            }
            total += chunk.len() as u64;
        }
        if let Err(e) = file.flush().await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ApiError::Network(e.to_string()));
        }
        drop(file);
        if let Err(e) = tokio::fs::rename(&tmp_path, dest_path).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ApiError::Network(e.to_string()));
        }
        Ok(total)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let bytes = self.request_bytes(Method::GET, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn get_value(&self, path: &str) -> Result<Value, ApiError> {
        self.get_json(path).await
    }

    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        Ok(self.request_bytes(Method::GET, path, None).await?.to_vec())
    }

    pub async fn post_json<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T, ApiError> {
        let bytes = self.request_bytes(Method::POST, path, Some(body)).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn post_value(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        self.post_json(path, body).await
    }

    pub async fn put_value(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        let bytes = self.request_bytes(Method::PUT, path, Some(body)).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn patch_value(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        let bytes = self.request_bytes(Method::PATCH, path, Some(body)).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn delete_value(&self, path: &str) -> Result<Value, ApiError> {
        let bytes = self.request_bytes(Method::DELETE, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    async fn post_raw_bytes(
        &self,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
        extra_header: Option<(&str, &str)>,
    ) -> Result<Bytes, ApiError> {
        let url = self.url(path);
        let hdr = self.auth.auth_header();
        let req = self.http.post(&url).header("Content-Type", content_type).body(body);
        let mut req = self.with_origin(Self::apply_auth(req, &hdr), &Method::POST);
        if let Some((k, v)) = extra_header {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(status_error(status, &bytes));
        }
        Ok(bytes)
    }

    pub async fn upload_file(&self, name: &str, data: Vec<u8>) -> Result<UploadResponse, ApiError> {
        let path = format!("api/upload?name={}", form_enc(name));
        let bytes = self.post_raw_bytes(&path, "application/octet-stream", data, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    // ---------- typed endpoints ----------

    endpoint!(get_typed me, AuthMe, "api/auth/me");
    endpoint!(get app_info, "api/app");
    endpoint!(post_empty interrupt, "api/interrupt");
    endpoint!(get tasks, "api/tasks");
    endpoint!(get threads, "api/threads");
    endpoint!(get gallery, "api/gallery");
    endpoint!(get usage, "api/usage");
    endpoint!(get usage_today, "api/usage/today");
    endpoint!(get cost, "api/cost");
    endpoint!(get metrics, "api/metrics");
    endpoint!(get_typed config_get_typed, ConfigResponse, "api/config");
    endpoint!(get_typed theme_get, ThemeSeedRecord, "api/theme");
    endpoint!(get_typed asr_status, AsrStatus, "api/asr");
    endpoint!(get_typed voice_status, VoiceStatus, "api/voice");
    endpoint!(post_empty device_pair, "api/devices/pair");
    endpoint!(post_empty logout, "api/auth/logout");
    endpoint!(get_list watches, WatchItem, "api/watches", "watches");
    endpoint!(get_list devices, DeviceInfo, "api/devices", "devices");
    endpoint!(get_list secrets, SecretInfo, "api/secrets", "secrets");
    endpoint!(get_id worker_metrics, "api/workers", "metrics");
    endpoint!(post_id_empty worker_stop, "api/workers", "stop");
    endpoint!(post_id_empty worker_settle, "api/workers", "settle");
    endpoint!(post_id_empty worker_release, "api/workers", "release");
    endpoint!(post_id_empty worker_laptop, "api/workers", "laptop");
    endpoint!(post_id_body worker_tune, "api/workers", "tune");
    endpoint!(post_id_body thread_send, "api/threads", "send");
    endpoint!(post_id_empty thread_stop, "api/threads", "stop");
    endpoint!(post_id_empty thread_rollover, "api/threads", "new");
    endpoint!(post_id_empty thread_compact, "api/threads", "compact");
    endpoint!(get_id thread_metrics, "api/threads", "metrics");
    endpoint!(post_id_empty watch_remove, "api/watches", "remove");
    endpoint!(post_id_empty device_revoke, "api/devices", "revoke");
    endpoint!(post_id_empty secret_delete, "api/secrets", "delete");
    endpoint!(post_id_typed swarm_pause, SwarmInfo, "api/swarms", "pause");
    endpoint!(post_id_typed swarm_resume, SwarmInfo, "api/swarms", "resume");
    endpoint!(post_id_typed swarm_stop, SwarmInfo, "api/swarms", "stop");

    pub async fn history(&self, before: Option<u64>, limit: usize) -> Result<HistoryResponse, ApiError> {
        let path = match before {
            Some(b) => format!("api/history?before={b}&limit={limit}"),
            None => format!("api/history?limit={limit}"),
        };
        self.get_json(&path).await
    }

    /// Probes `GET /api/history?limit=0` and reports whether cached events have drifted past `KEEP_CHAT`.
    pub async fn history_drift_check(&self, cached_last_id: u64) -> Result<(HistoryResponse, bool), ApiError> {
        let resp = self.history(None, 0).await?;
        let needs_reload = crate::cache::cache_needs_full_reload(cached_last_id, resp.last);
        Ok((resp, needs_reload))
    }

    pub async fn commands(&self) -> Result<Vec<SlashCommand>, ApiError> {
        let mut v = self.get_value("api/commands").await?;
        if v.is_array() {
            return serde_json::from_value(v).map_err(|e| ApiError::Decode(e.to_string()));
        }
        serde_json::from_value(v["commands"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn send(&self, req: &SendRequest) -> Result<Value, ApiError> {
        let body = serde_json::to_value(req).map_err(|e| ApiError::Decode(e.to_string()))?;
        self.post_value("api/send", body).await
    }

    pub async fn presence(&self, view: &str, focused: bool) -> Result<Value, ApiError> {
        self.post_value("api/presence", json!({ "view": view, "focused": focused })).await
    }

    pub async fn decide_approval(
        &self,
        aid: &str,
        decision: &str,
        option: Option<&str>,
        note: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({ "decision": decision });
        if let Some(o) = option {
            body["option"] = json!(o);
        }
        if let Some(n) = note {
            body["note"] = json!(n);
        }
        let enc = encode_path_segment(aid);
        self.post_value(&format!("api/approvals/{enc}"), body).await
    }

    pub async fn submit_secret(&self, aid: &str, value: &str) -> Result<Value, ApiError> {
        self.post_id("api/approvals", aid, "secret", json!({ "value": value })).await
    }

    pub async fn tasks_archive(&self, q: &str, limit: usize) -> Result<Value, ApiError> {
        self.get_value(&format!("api/tasks/archive?q={}&limit={limit}", form_enc(q))).await
    }

    pub async fn tick_task(&self, tid: &str, done: bool) -> Result<Value, ApiError> {
        self.post_value(&task_tick_path(tid), json!({ "done": done })).await
    }

    pub async fn workers(&self) -> Result<Vec<WorkerInfo>, ApiError> {
        let mut v = self.get_value("api/workers").await?;
        let Value::Array(arr) = v["workers"].take() else {
            return Err(ApiError::Decode("missing workers array".into()));
        };
        Ok(arr.into_iter().filter_map(|x| serde_json::from_value::<WorkerInfo>(x).ok()).collect())
    }

    pub async fn worker_history(&self, id: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, ApiError> {
        self.get_value(&history_path("api/workers", id, before, after)).await
    }

    pub async fn worker_send(&self, id: &str, text: Option<&str>, files: Option<&[String]>) -> Result<Value, ApiError> {
        self.post_id("api/workers", id, "send", send_payload(text, files)).await
    }

    pub async fn worker_archive(&self, id: &str, archived: bool) -> Result<Value, ApiError> {
        self.post_id("api/workers", id, "archive", json!({ "archived": archived })).await
    }

    pub async fn session_detail(&self, pid: u64, from: Option<&str>) -> Result<Value, ApiError> {
        let path = match from {
            Some(f) if !f.is_empty() => format!("api/sessions/{pid}?from={}", form_enc(f)),
            _ => format!("api/sessions/{pid}"),
        };
        self.get_value(&path).await
    }

    pub async fn session_send(
        &self,
        pid: u64,
        text: Option<&str>,
        files: Option<&[String]>,
    ) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/send"), send_payload(text, files)).await
    }

    pub async fn session_answer(&self, pid: u64, body: Value) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/answer"), body).await
    }

    /// Answers a user session's open `AskUserQuestion` by selecting a 1-based option index.
    pub async fn answer_session_option(&self, pid: u64, tool_id: &str, option_1based: i64) -> Result<Value, ApiError> {
        self.session_answer(pid, json!({ "tool_id": tool_id, "option": option_1based })).await
    }

    /// Answers a user session's open `AskUserQuestion` with custom text and optional uploaded file IDs.
    pub async fn answer_session_text(
        &self,
        pid: u64,
        tool_id: &str,
        text: &str,
        files: Option<&[String]>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({ "tool_id": tool_id, "text": text });
        if let Some(f) = files
            && !f.is_empty()
        {
            body["files"] = json!(f);
        }
        self.session_answer(pid, body).await
    }

    pub async fn session_adopt(&self, pid: u64) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/adopt"), json!({})).await
    }

    pub async fn session_stop(&self, pid: u64) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/stop"), json!({})).await
    }

    pub async fn session_archive(&self, pid: u64, archived: bool) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/archive"), json!({ "archived": archived })).await
    }

    pub async fn thread_create(&self, body: Value) -> Result<Value, ApiError> {
        self.post_value("api/threads", body).await
    }

    pub async fn thread_create_request(&self, req: &crate::models::ThreadCreateRequest) -> Result<Value, ApiError> {
        let body = serde_json::to_value(req).map_err(|e| ApiError::Decode(e.to_string()))?;
        self.thread_create(body).await
    }

    pub async fn thread_update(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.patch_value(&format!("api/threads/{enc}"), body).await
    }

    pub async fn thread_patch(&self, id: &str, req: &crate::models::ThreadPatchRequest) -> Result<Value, ApiError> {
        let body = serde_json::to_value(req).map_err(|e| ApiError::Decode(e.to_string()))?;
        self.thread_update(id, body).await
    }

    pub async fn thread_history(&self, id: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, ApiError> {
        self.get_value(&history_path("api/threads", id, before, after)).await
    }

    pub async fn thread_seen(&self, id: &str, last: u64) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "seen", json!({ "last": last })).await
    }

    pub async fn thread_delete(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.delete_value(&format!("api/threads/{enc}")).await
    }

    pub async fn search(&self, q: &str, before: Option<f64>) -> Result<SearchResponse, ApiError> {
        let enc = form_enc(q);
        let path = match before {
            Some(b) => format!("api/search?q={enc}&before={b}"),
            None => format!("api/search?q={enc}"),
        };
        self.get_json(&path).await
    }

    pub async fn audit(&self, limit: usize) -> Result<Value, ApiError> {
        self.get_value(&format!("api/audit?limit={limit}")).await
    }

    pub async fn audit_typed(&self, limit: usize) -> Result<AuditResponse, ApiError> {
        self.get_json(&format!("api/audit?limit={limit}")).await
    }

    pub async fn put_config(&self, body: Value) -> Result<Value, ApiError> {
        self.put_value("api/config", body).await
    }

    pub async fn local_file_preview_typed(&self, path: &str) -> Result<LocalFileResponse, ApiError> {
        self.get_json(&format!("api/local?path={}", form_enc(path))).await
    }

    pub async fn local_download(&self, path: &str, dest_path: &Path) -> Result<u64, ApiError> {
        self.download_to_file(&format!("api/local?download=1&path={}", form_enc(path)), dest_path).await
    }

    pub async fn download_export(&self, dest_path: &Path) -> Result<u64, ApiError> {
        self.download_to_file("api/export", dest_path).await
    }

    pub async fn upload_bytes(&self, id: &str, range: Option<&str>) -> Result<Vec<u8>, ApiError> {
        let enc = encode_path_segment(id);
        self.get_bytes_unbounded_with_range(&format!("api/uploads/{enc}"), range).await
    }

    pub async fn upload_download(&self, id: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = encode_path_segment(id);
        self.download_to_file(&format!("api/uploads/{enc}?download=1"), dest_path).await
    }

    pub async fn artifact_download(&self, id: &str, name: Option<&str>, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = encode_path_segment(id);
        let path = match name {
            Some(n) if !n.is_empty() => format!("api/artifacts/{enc}?download=1&name={}", form_enc(n)),
            _ => format!("api/artifacts/{enc}?download=1"),
        };
        self.download_to_file(&path, dest_path).await
    }

    pub async fn asr_transcribe_with_hint(&self, wav_bytes: Vec<u8>, hint: Option<&Value>) -> Result<String, ApiError> {
        let hint_hdr = hint.and_then(|h| serde_json::to_string(h).ok());
        let body = self
            .post_raw_bytes("api/asr", "audio/wav", wav_bytes, hint_hdr.as_deref().map(|h| ("X-Seimei-Asr", h)))
            .await?;
        let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok(v["text"].as_str().unwrap_or("").to_string())
    }

    pub async fn asr_edit(&self, dictated: &str, sent: &str) -> Result<Value, ApiError> {
        self.post_value("api/asr/edit", json!({ "dictated": dictated, "sent": sent })).await
    }

    pub async fn swarms(&self) -> Result<Vec<SwarmInfo>, ApiError> {
        let v: Value = self.get_json("api/swarms").await?;
        Ok(v["swarms"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|x| serde_json::from_value::<SwarmInfo>(x.clone()).ok()).collect())
            .unwrap_or_default())
    }

    pub async fn swarm_get(&self, id: &str) -> Result<SwarmInfo, ApiError> {
        let enc = encode_path_segment(id);
        self.get_json(&format!("api/swarms/{enc}")).await
    }

    pub async fn swarm_post(&self, id: &str, text: &str) -> Result<Value, ApiError> {
        self.post_id("api/swarms", id, "post", json!({ "text": text })).await
    }

    pub async fn swarm_close(&self, id: &str, remove_worktrees: bool) -> Result<Value, ApiError> {
        self.post_id("api/swarms", id, "close", json!({ "remove_worktrees": remove_worktrees })).await
    }
}

fn unique_part_path(dest_path: &Path) -> PathBuf {
    static PART_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = dest_path.file_name().and_then(|n| n.to_str()).unwrap_or("download");
    let part_name = format!(".{name}.{pid}.{seq}.part");
    match dest_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(part_name),
        _ => PathBuf::from(part_name),
    }
}

fn send_payload(text: Option<&str>, files: Option<&[String]>) -> Value {
    let mut body = json!({});
    if let Some(t) = text {
        body["text"] = json!(t);
    }
    if let Some(f) = files {
        body["files"] = json!(f);
    }
    body
}

fn history_path(base: &str, id: &str, before: Option<u64>, after: Option<u64>) -> String {
    let enc = encode_path_segment(id);
    match (before, after) {
        (Some(b), Some(a)) => format!("{base}/{enc}?before={b}&after={a}"),
        (Some(b), None) => format!("{base}/{enc}?before={b}"),
        (None, Some(a)) => format!("{base}/{enc}?after={a}"),
        (None, None) => format!("{base}/{enc}"),
    }
}

fn status_error(status: u16, body: &[u8]) -> ApiError {
    if status == 401 {
        return ApiError::Unauthorized;
    }
    if status == 421 {
        return ApiError::WrongHost;
    }
    if status == 404 {
        return ApiError::NotFound;
    }
    let msg = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(String::from))
        .unwrap_or_else(|| {
            let head = &body[..body.len().min(800)];
            String::from_utf8_lossy(head).chars().take(200).collect::<String>().trim().to_string()
        });
    ApiError::Status(status, msg)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    async fn spawn_one_shot_server(
        response_status: &str,
        response_body: &'static [u8],
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = response_status.to_string();
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.write_all(response_body).await;
            req
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn origin_strips_subpath_and_default_ports() {
        assert_eq!(origin_for_base("https://host.example/seimei").as_deref(), Some("https://host.example"));
        assert_eq!(
            origin_for_base("https://host.example:8443/seimei/sub").as_deref(),
            Some("https://host.example:8443")
        );
        assert_eq!(origin_for_base("https://host.example:443/seimei").as_deref(), Some("https://host.example"));
        assert_eq!(origin_for_base("http://127.0.0.1:8431/app").as_deref(), Some("http://127.0.0.1:8431"));
    }

    #[test]
    fn tick_task_path_strips_hash_and_percent_encodes() {
        assert_eq!(task_tick_path("#55"), "api/tasks/55/tick");
        assert_eq!(task_tick_path("  #42 "), "api/tasks/42/tick");
        assert_eq!(task_tick_path("task with spaces/a#b"), "api/tasks/task%20with%20spaces%2Fa%23b/tick");
        assert_eq!(encode_path_segment("my secret"), "my%20secret");
    }

    #[tokio::test]
    async fn post_sends_rfc6454_origin_under_auth_none_and_subpath() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client = SeimeiClient::new(format!("{base}/sub/path"), AuthMode::none());
        client.tick_task("#55", true).await.expect("tick succeeds");
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /sub/path/api/tasks/55/tick HTTP/1.1"), "req was: {raw_req}");
        let lower = raw_req.to_ascii_lowercase();
        assert!(lower.contains(&format!("origin: {base}\r\n")), "expected origin {base} in:\n{raw_req}");
        assert!(!lower.contains(&format!("origin: {base}/sub")), "origin must strip subpath:\n{raw_req}");
    }

    #[tokio::test]
    async fn answer_session_option_and_text_emit_exact_server_payloads() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client = SeimeiClient::new(base, AuthMode::none());
        client.answer_session_option(77, "toolu_abc", 2).await.unwrap();
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /api/sessions/77/answer HTTP/1.1"), "req was: {raw_req}");
        let body: Value = serde_json::from_str(raw_req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, json!({"tool_id": "toolu_abc", "option": 2}));

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client2 = SeimeiClient::new(base2, AuthMode::none());
        let files = vec!["u1".to_string()];
        client2.answer_session_text(77, "toolu_abc", "custom answer", Some(&files)).await.unwrap();
        let raw_req2 = req_handle2.await.unwrap();
        let body2: Value = serde_json::from_str(raw_req2.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body2, json!({"tool_id": "toolu_abc", "text": "custom answer", "files": ["u1"]}));
    }

    #[tokio::test]
    async fn download_to_file_and_unbounded_bytes_send_auth_cookie() {
        let payload = b"exported-bytes-12345";
        let (base, req_handle) = spawn_one_shot_server("200 OK", payload).await;
        let client = SeimeiClient::new(base, AuthMode::cookie("seimei=tok123".into()));
        let dir = std::env::temp_dir().join(format!("seimei-client-dl-test-{}", std::process::id()));
        let dest = dir.join("out.bin");
        let n = client.download_to_file("api/export", &dest).await.expect("download succeeds");
        assert_eq!(n, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.to_ascii_lowercase().contains("cookie: seimei=tok123\r\n"));
        let _ = std::fs::remove_dir_all(&dir);

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", b"raw-media").await;
        let client2 = SeimeiClient::new(base2, AuthMode::cookie("seimei=tok456".into()));
        let got = client2.get_bytes_unbounded("api/files/pic.png").await.expect("get_bytes_unbounded succeeds");
        assert_eq!(got, b"raw-media");
        let raw_req2 = req_handle2.await.unwrap();
        assert!(raw_req2.to_ascii_lowercase().contains("cookie: seimei=tok456\r\n"));
    }

    #[tokio::test]
    async fn download_to_file_uses_unique_part_paths_under_concurrency() {
        let dir = std::env::temp_dir().join(format!("seimei-client-part-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("same.bin");
        let p1 = unique_part_path(&dest);
        let p2 = unique_part_path(&dest);
        assert_ne!(p1, p2, "concurrent downloads must use distinct .part paths");
        assert!(p1.to_string_lossy().ends_with(".part"));
        assert!(p2.to_string_lossy().ends_with(".part"));

        let (base1, h1) = spawn_one_shot_server("200 OK", b"payload-one-111111").await;
        let (base2, h2) = spawn_one_shot_server("200 OK", b"payload-two-222222").await;
        let c1 = SeimeiClient::new(base1, AuthMode::none());
        let c2 = SeimeiClient::new(base2, AuthMode::none());

        let (r1, r2) = tokio::join!(c1.download_to_file("api/export", &dest), c2.download_to_file("api/export", &dest));
        assert_eq!(r1.expect("first download ok"), 18);
        assert_eq!(r2.expect("second download ok"), 18);
        let _ = (h1.await, h2.await);

        let final_bytes = std::fs::read(&dest).unwrap();
        assert!(
            final_bytes == b"payload-one-111111" || final_bytes == b"payload-two-222222",
            "atomic rename must leave one intact file, got {final_bytes:?}"
        );
        let leftover_parts: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftover_parts.is_empty(), "expected no leftover .part files");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn login_password_and_asr_send_subpath_stripped_origin_and_hint() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let _client = SeimeiClient::login_password(&format!("{base}/prefix"), "secret").await.expect("login ok");
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /prefix/api/auth/password HTTP/1.1"), "req was: {raw_req}");
        let lower = raw_req.to_ascii_lowercase();
        assert!(lower.contains(&format!("origin: {base}\r\n")), "expected stripped origin:\n{raw_req}");

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", br#"{"text":"hello world"}"#).await;
        let client2 = SeimeiClient::new(format!("{base2}/sub"), AuthMode::none());
        let hint = json!({"client": "desktop", "draft": "test"});
        let text = client2.asr_transcribe_with_hint(b"RIFF....".to_vec(), Some(&hint)).await.expect("asr ok");
        assert_eq!(text, "hello world");
        let raw_req2 = req_handle2.await.unwrap();
        let lower2 = raw_req2.to_ascii_lowercase();
        assert!(lower2.contains(&format!("origin: {base2}\r\n")), "expected stripped origin:\n{raw_req2}");
        assert!(lower2.contains("x-seimei-asr: "), "expected X-Seimei-Asr header:\n{raw_req2}");
    }

    #[tokio::test]
    async fn login_password_lockout_copy_matches_web() {
        let (base, _h) = spawn_one_shot_server("401 Unauthorized", br#"{"ok":false,"wait":30}"#).await;
        let err = SeimeiClient::login_password(&base, "bad").await.err().expect("must fail");
        assert_eq!(err, ApiError::Status(401, "Too many attempts. Try again in 30s.".into()));

        let (base2, _h2) = spawn_one_shot_server("401 Unauthorized", br#"{"ok":false,"wait":0}"#).await;
        let err2 = SeimeiClient::login_password(&base2, "bad").await.err().expect("must fail");
        assert_eq!(err2, ApiError::Status(401, "Wrong password.".into()));
    }

    #[tokio::test]
    async fn path_segments_use_rfc3986_percent_encoding_never_plus() {
        let seg = "my key/a#b?c%20";
        let expected = "my%20key%2Fa%23b%3Fc%2520";
        assert_eq!(encode_path_segment(seg), expected);
        assert!(!encode_path_segment(seg).contains('+'));

        let (base, h1) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base, AuthMode::none()).secret_delete(seg).await.unwrap();
        let req1 = h1.await.unwrap();
        assert!(req1.starts_with(&format!("POST /api/secrets/{expected}/delete HTTP/1.1")), "got: {req1}");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base2, AuthMode::none()).watch_remove(seg).await.unwrap();
        let req2 = h2.await.unwrap();
        assert!(req2.starts_with(&format!("POST /api/watches/{expected}/remove HTTP/1.1")), "got: {req2}");

        let (base3, h3) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base3, AuthMode::none()).device_revoke(seg).await.unwrap();
        let req3 = h3.await.unwrap();
        assert!(req3.starts_with(&format!("POST /api/devices/{expected}/revoke HTTP/1.1")), "got: {req3}");
    }

    #[tokio::test]
    async fn workers_and_history_drift_check_decode_resiliently() {
        let (base, _h) =
            spawn_one_shot_server("200 OK", br#"{"workers":[{"id":"w1","name":"ok"},{"bad":true}]}"#).await;
        let workers = SeimeiClient::new(base, AuthMode::none()).workers().await.unwrap();
        assert_eq!(workers.len(), 1);
        assert_eq!(workers[0].id, "w1");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"events":[],"last":500}"#).await;
        let (resp, reload) = SeimeiClient::new(base2, AuthMode::none()).history_drift_check(100).await.unwrap();
        assert_eq!(resp.last, 500);
        assert!(reload);
        let req2 = h2.await.unwrap();
        assert!(req2.starts_with("GET /api/history?limit=0 HTTP/1.1"), "got: {req2}");
    }

    #[tokio::test]
    async fn thread_create_and_patch_send_icon_and_clear_with_empty_string() {
        let (base, h1) =
            spawn_one_shot_server("200 OK", br#"{"thread":{"id":"t1","name":"Api","icon":"rocket"}}"#).await;
        let create = crate::models::ThreadCreateRequest {
            name: "Api".into(),
            cwd: "/srv/api".into(),
            project: "api".into(),
            icon: Some("rocket".into()),
            mode: "default".into(),
            ..Default::default()
        };
        SeimeiClient::new(base, AuthMode::none()).thread_create_request(&create).await.unwrap();
        let req1 = h1.await.unwrap();
        assert!(req1.starts_with("POST /api/threads HTTP/1.1"), "got: {req1}");
        let body1: Value = serde_json::from_str(req1.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body1["icon"], json!("rocket"));

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"thread":{"id":"t1","name":"Api"}}"#).await;
        let patch = crate::models::ThreadPatchRequest { icon: Some(String::new()), ..Default::default() };
        SeimeiClient::new(base2, AuthMode::none()).thread_patch("t1", &patch).await.unwrap();
        let req2 = h2.await.unwrap();
        assert!(req2.starts_with("PATCH /api/threads/t1 HTTP/1.1"), "got: {req2}");
        let body2: Value = serde_json::from_str(req2.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body2, json!({"icon": ""}));
    }

    #[tokio::test]
    async fn send_and_thread_send_identify_desktop_client_headers() {
        let (base, h1) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let req = SendRequest {
            text: Some("hello from pc".into()),
            cid: None,
            images: None,
            files: None,
            reply: None,
            mode: None,
        };
        SeimeiClient::new(base, AuthMode::none()).send(&req).await.unwrap();
        let raw1 = h1.await.unwrap().to_ascii_lowercase();
        assert!(raw1.contains("user-agent: seimei-desktop/"), "missing desktop user-agent:\n{raw1}");
        assert!(raw1.contains("x-seimei-client: desktop\r\n"), "missing X-Seimei-Client header:\n{raw1}");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base2, AuthMode::none()).thread_send("t1", json!({"text": "hi thread"})).await.unwrap();
        let raw2 = h2.await.unwrap().to_ascii_lowercase();
        assert!(raw2.contains("user-agent: seimei-desktop/"), "missing desktop user-agent:\n{raw2}");
        assert!(raw2.contains("x-seimei-client: desktop\r\n"), "missing X-Seimei-Client header:\n{raw2}");
    }
}
