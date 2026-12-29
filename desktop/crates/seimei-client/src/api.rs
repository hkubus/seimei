//! Async HTTP client for seimei's REST API.

use std::fmt;
use std::path::Path;
use std::time::Duration;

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
    Unpaired,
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
            ApiError::Unpaired => f.write_str("This computer was unpaired."),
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

impl From<seimei_host::device::Error> for ApiError {
    fn from(e: seimei_host::device::Error) -> Self {
        match e {
            seimei_host::device::Error::Unpaired => ApiError::Unpaired,
            seimei_host::device::Error::Status(401, _) => ApiError::Unauthorized,
            seimei_host::device::Error::Status(421, _) => ApiError::WrongHost,
            seimei_host::device::Error::Status(404, _) => ApiError::NotFound,
            seimei_host::device::Error::Status(c, m) => ApiError::Status(c, m),
            seimei_host::device::Error::Network(m) => ApiError::Network(m),
        }
    }
}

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

fn build_http_clients() -> (reqwest::Client, reqwest::Client) {
    let http = reqwest::Client::builder()
        .user_agent(seimei_host::device::AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("reqwest client builds");
    let http_unbounded = reqwest::Client::builder()
        .user_agent(seimei_host::device::AGENT)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("unbounded reqwest client builds");
    (http, http_unbounded)
}

#[derive(Clone)]
pub struct SeimeiClient {
    base: String,
    origin: Option<String>,
    auth: AuthMode,
    http: reqwest::Client,
    http_unbounded: reqwest::Client,
}

impl SeimeiClient {
    pub fn new(base: String, auth: AuthMode) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let origin = origin_for_base(&base);
        let (http, http_unbounded) = build_http_clients();
        SeimeiClient { base, origin, auth, http, http_unbounded }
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

    fn needs_origin(&self) -> bool {
        // Server enforces Origin checks on mutating requests whenever Bearer auth is not used (both Cookie and None).
        !matches!(self.auth, AuthMode::Device(_))
    }

    /// Logs in with a password and returns a cookie-authenticated client on success.
    pub async fn login_password(base: &str, password: &str) -> Result<Self, ApiError> {
        let base = base.trim_end_matches('/').to_string();
        let (http, http_unbounded) = build_http_clients();
        let origin = origin_for_base(&base);
        let mut req = http.post(format!("{base}/api/auth/password")).json(&json!({ "password": password }));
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
        Ok(SeimeiClient { base, origin, auth, http, http_unbounded })
    }

    async fn request_bytes(&self, method: Method, path: &str, body: Option<Value>) -> Result<Vec<u8>, ApiError> {
        let url = self.url(path);
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let mut req = self.http.request(method.clone(), &url);
            if let Some((k, v)) = &hdr {
                req = req.header(*k, v);
            }
            if self.needs_origin()
                && method != Method::GET
                && method != Method::HEAD
                && let Some(orig) = self.origin()
            {
                req = req.header("Origin", orig);
            }
            if let Some(b) = &body {
                req = req.header("Content-Type", "application/json").json(b);
            }
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if status == 401 && attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            return Ok(bytes.to_vec());
        }
        Err(ApiError::Unauthorized)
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
        for attempt in 0..2 {
            let hdr = if send_auth { self.auth.auth_header().await? } else { None };
            let mut req = self.http_unbounded.get(&url);
            if let Some((k, v)) = &hdr {
                req = req.header(*k, v);
            }
            if let Some(r) = range {
                req = req.header("Range", r);
            }
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if status == 401 && attempt == 0 && send_auth && matches!(self.auth, AuthMode::Device(_)) {
                self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            return Ok(bytes.to_vec());
        }
        Err(ApiError::Unauthorized)
    }

    /// Streams an authenticated GET response directly to `dest_path` with no 60s total timeout.
    pub async fn download_to_file(&self, path_or_rel: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let (url, send_auth) = self.resolve_url(path_or_rel);
        for attempt in 0..2 {
            let hdr = if send_auth { self.auth.auth_header().await? } else { None };
            let mut req = self.http_unbounded.get(&url);
            if let Some((k, v)) = &hdr {
                req = req.header(*k, v);
            }
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 && send_auth && matches!(self.auth, AuthMode::Device(_)) {
                self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                continue;
            }
            if !(200..300).contains(&status) {
                let body = resp.bytes().await.unwrap_or_default();
                return Err(status_error(status, &body));
            }
            if let Some(parent) = dest_path.parent()
                && !parent.as_os_str().is_empty()
            {
                tokio::fs::create_dir_all(parent).await.map_err(|e| ApiError::Network(e.to_string()))?;
            }
            let tmp_path = dest_path
                .with_extension(format!("{}.part", dest_path.extension().and_then(|e| e.to_str()).unwrap_or("tmp")));
            let mut file = tokio::fs::File::create(&tmp_path).await.map_err(|e| ApiError::Network(e.to_string()))?;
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
            return Ok(total);
        }
        Err(ApiError::Unauthorized)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let bytes = self.request_bytes(Method::GET, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn get_value(&self, path: &str) -> Result<Value, ApiError> {
        self.get_json(path).await
    }

    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        self.request_bytes(Method::GET, path, None).await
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

    pub async fn upload_file(&self, name: &str, mut data: Vec<u8>) -> Result<UploadResponse, ApiError> {
        let encoded = url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>();
        let url = self.url(&format!("api/upload?name={encoded}"));
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let payload = if attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                data.clone()
            } else {
                std::mem::take(&mut data)
            };
            let mut req =
                self.http_unbounded.post(&url).header("Content-Type", "application/octet-stream").body(payload);
            if let Some((k, v)) = &hdr {
                req = req.header(*k, v);
            }
            if self.needs_origin()
                && let Some(orig) = self.origin()
            {
                req = req.header("Origin", orig);
            }
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if status == 401 && attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            return serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()));
        }
        Err(ApiError::Unauthorized)
    }

    // ---------- typed endpoints ----------

    pub async fn me(&self) -> Result<AuthMe, ApiError> {
        self.get_json("api/auth/me").await
    }

    pub async fn app_info(&self) -> Result<Value, ApiError> {
        self.get_value("api/app").await
    }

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

    pub async fn interrupt(&self) -> Result<Value, ApiError> {
        self.post_value("api/interrupt", json!({})).await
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
        let enc = encode_path_segment(aid);
        self.post_value(&format!("api/approvals/{enc}/secret"), json!({ "value": value })).await
    }

    pub async fn tasks(&self) -> Result<Value, ApiError> {
        self.get_value("api/tasks").await
    }

    pub async fn tasks_archive(&self, q: &str, limit: usize) -> Result<Value, ApiError> {
        let enc = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
        self.get_value(&format!("api/tasks/archive?q={enc}&limit={limit}")).await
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

    pub async fn worker_metrics(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.get_value(&format!("api/workers/{enc}/metrics")).await
    }

    pub async fn worker_send(&self, id: &str, text: Option<&str>, files: Option<&[String]>) -> Result<Value, ApiError> {
        let mut body = json!({});
        if let Some(t) = text {
            body["text"] = json!(t);
        }
        if let Some(f) = files {
            body["files"] = json!(f);
        }
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/send"), body).await
    }

    pub async fn worker_stop(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/stop"), json!({})).await
    }

    pub async fn worker_settle(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/settle"), json!({})).await
    }

    pub async fn worker_release(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/release"), json!({})).await
    }

    pub async fn worker_laptop(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/laptop"), json!({})).await
    }

    pub async fn worker_tune(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/tune"), body).await
    }

    pub async fn worker_archive(&self, id: &str, archived: bool) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/archive"), json!({ "archived": archived })).await
    }

    pub async fn session_detail(&self, pid: u64, from: Option<&str>) -> Result<Value, ApiError> {
        let path = match from {
            Some(f) if !f.is_empty() => {
                let enc = url::form_urlencoded::byte_serialize(f.as_bytes()).collect::<String>();
                format!("api/sessions/{pid}?from={enc}")
            }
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
        let mut body = json!({});
        if let Some(t) = text {
            body["text"] = json!(t);
        }
        if let Some(f) = files {
            body["files"] = json!(f);
        }
        self.post_value(&format!("api/sessions/{pid}/send"), body).await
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

    pub async fn threads(&self) -> Result<Value, ApiError> {
        self.get_value("api/threads").await
    }

    pub async fn thread_create(&self, body: Value) -> Result<Value, ApiError> {
        self.post_value("api/threads", body).await
    }

    pub async fn thread_update(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.patch_value(&format!("api/threads/{enc}"), body).await
    }

    pub async fn thread_history(&self, id: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, ApiError> {
        self.get_value(&history_path("api/threads", id, before, after)).await
    }

    pub async fn thread_send(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/send"), body).await
    }

    pub async fn thread_stop(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/stop"), json!({})).await
    }

    pub async fn thread_rollover(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/new"), json!({})).await
    }

    pub async fn thread_seen(&self, id: &str, last: u64) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/seen"), json!({ "last": last })).await
    }

    pub async fn thread_tune(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/tune"), body).await
    }

    pub async fn thread_mode(&self, id: &str, mode: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/mode"), json!({ "mode": mode })).await
    }

    pub async fn thread_compact(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/compact"), json!({})).await
    }

    pub async fn thread_metrics(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.get_value(&format!("api/threads/{enc}/metrics")).await
    }

    pub async fn thread_rename(&self, id: &str, name: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/rename"), json!({ "name": name })).await
    }

    pub async fn thread_delete(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.delete_value(&format!("api/threads/{enc}")).await
    }

    pub async fn thread_archive(&self, id: &str, archived: bool) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/threads/{enc}/archive"), json!({ "archived": archived })).await
    }

    pub async fn search(&self, q: &str, before: Option<f64>) -> Result<SearchResponse, ApiError> {
        let enc = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
        let path = match before {
            Some(b) => format!("api/search?q={enc}&before={b}"),
            None => format!("api/search?q={enc}"),
        };
        self.get_json(&path).await
    }

    pub async fn watches(&self) -> Result<Vec<WatchItem>, ApiError> {
        let mut v = self.get_value("api/watches").await?;
        serde_json::from_value(v["watches"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn watch_remove(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/watches/{enc}/remove"), json!({})).await
    }

    pub async fn gallery(&self) -> Result<Value, ApiError> {
        self.get_value("api/gallery").await
    }

    pub async fn usage(&self) -> Result<Value, ApiError> {
        self.get_value("api/usage").await
    }

    pub async fn usage_today(&self) -> Result<Value, ApiError> {
        self.get_value("api/usage/today").await
    }

    pub async fn cost(&self) -> Result<Value, ApiError> {
        self.get_value("api/cost").await
    }

    pub async fn metrics(&self) -> Result<Value, ApiError> {
        self.get_value("api/metrics").await
    }

    pub async fn audit(&self, limit: usize) -> Result<Value, ApiError> {
        self.get_value(&format!("api/audit?limit={limit}")).await
    }

    pub async fn audit_typed(&self, limit: usize) -> Result<AuditResponse, ApiError> {
        self.get_json(&format!("api/audit?limit={limit}")).await
    }

    pub async fn config_get_typed(&self) -> Result<ConfigResponse, ApiError> {
        self.get_json("api/config").await
    }

    pub async fn put_config(&self, body: Value) -> Result<Value, ApiError> {
        self.put_value("api/config", body).await
    }

    pub async fn theme_get(&self) -> Result<ThemeSeedRecord, ApiError> {
        self.get_json("api/theme").await
    }

    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, ApiError> {
        let mut v = self.get_value("api/devices").await?;
        serde_json::from_value(v["devices"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn device_pair(&self) -> Result<Value, ApiError> {
        self.post_value("api/devices/pair", json!({})).await
    }

    pub async fn device_revoke(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/devices/{enc}/revoke"), json!({})).await
    }

    pub async fn secrets(&self) -> Result<Vec<SecretInfo>, ApiError> {
        let mut v = self.get_value("api/secrets").await?;
        serde_json::from_value(v["secrets"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn secret_delete(&self, name: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(name);
        self.post_value(&format!("api/secrets/{enc}/delete"), json!({})).await
    }

    pub async fn local_file_preview_typed(&self, path: &str) -> Result<LocalFileResponse, ApiError> {
        let enc = url::form_urlencoded::byte_serialize(path.as_bytes()).collect::<String>();
        self.get_json(&format!("api/local?path={enc}")).await
    }

    pub async fn local_download(&self, path: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = url::form_urlencoded::byte_serialize(path.as_bytes()).collect::<String>();
        self.download_to_file(&format!("api/local?download=1&path={enc}"), dest_path).await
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
            Some(n) if !n.is_empty() => {
                let n_enc = url::form_urlencoded::byte_serialize(n.as_bytes()).collect::<String>();
                format!("api/artifacts/{enc}?download=1&name={n_enc}")
            }
            _ => format!("api/artifacts/{enc}?download=1"),
        };
        self.download_to_file(&path, dest_path).await
    }

    pub async fn asr_status(&self) -> Result<AsrStatus, ApiError> {
        self.get_json("api/asr").await
    }

    pub async fn asr_transcribe_with_hint(
        &self,
        mut wav_bytes: Vec<u8>,
        hint: Option<&Value>,
    ) -> Result<String, ApiError> {
        let url = self.url("api/asr");
        let hint_hdr = hint.and_then(|h| serde_json::to_string(h).ok());
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let payload = if attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                wav_bytes.clone()
            } else {
                std::mem::take(&mut wav_bytes)
            };
            let mut req = self.http_unbounded.post(&url).header("Content-Type", "audio/wav").body(payload);
            if let Some((k, v)) = &hdr {
                req = req.header(*k, v);
            }
            if self.needs_origin()
                && let Some(orig) = self.origin()
            {
                req = req.header("Origin", orig);
            }
            if let Some(ref h) = hint_hdr {
                req = req.header("X-Seimei-Asr", h);
            }
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let body = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if status == 401 && attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &body));
            }
            let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::Decode(e.to_string()))?;
            return Ok(v["text"].as_str().unwrap_or("").to_string());
        }
        Err(ApiError::Unauthorized)
    }

    pub async fn asr_edit(&self, dictated: &str, sent: &str) -> Result<Value, ApiError> {
        self.post_value("api/asr/edit", json!({ "dictated": dictated, "sent": sent })).await
    }

    pub async fn voice_status(&self) -> Result<VoiceStatus, ApiError> {
        self.get_json("api/voice").await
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
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/swarms/{enc}/post"), json!({ "text": text })).await
    }

    pub async fn swarm_pause(&self, id: &str) -> Result<SwarmInfo, ApiError> {
        let enc = encode_path_segment(id);
        let v = self.post_value(&format!("api/swarms/{enc}/pause"), json!({})).await?;
        serde_json::from_value(v).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn swarm_resume(&self, id: &str) -> Result<SwarmInfo, ApiError> {
        let enc = encode_path_segment(id);
        let v = self.post_value(&format!("api/swarms/{enc}/resume"), json!({})).await?;
        serde_json::from_value(v).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn swarm_stop(&self, id: &str) -> Result<SwarmInfo, ApiError> {
        let enc = encode_path_segment(id);
        let v = self.post_value(&format!("api/swarms/{enc}/stop"), json!({})).await?;
        serde_json::from_value(v).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn swarm_close(&self, id: &str, remove_worktrees: bool) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/swarms/{enc}/close"), json!({ "remove_worktrees": remove_worktrees })).await
    }

    pub async fn logout(&self) -> Result<Value, ApiError> {
        self.post_value("api/auth/logout", json!({})).await
    }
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
}
