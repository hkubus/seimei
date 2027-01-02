//! HTTP side: the page, login, the event stream, history, and the write endpoints.
//! Routes, status codes and bodies are the wire protocol the web page and the phone app speak.

#![allow(clippy::result_large_err)] // axum responses as the error side, as handlers return them

pub mod adb;
pub mod asr;
pub mod commands;
pub mod skills;
mod voice;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use seimei_core::adopt::{Adopter, Wish};
use seimei_core::approvals::Approvals;
use seimei_core::artifacts::{Artifacts, SANDBOX_CSP};
use seimei_core::audit::Audit;
use seimei_core::auth::Auth;
use seimei_core::cost::Cost;
use seimei_core::dispatcher::{self, Dispatcher};
use seimei_core::events::{ClientGuard, Event, EventLog};
use seimei_core::files::{Files, MAX_MODEL_BYTES};
use seimei_core::metrics::WorkerEvents;
use seimei_core::push::{self as push_mod, Push};
use seimei_core::secrets::{Refused, Secrets};
use seimei_core::sessions::{self, Live, SessionSource, Watcher};
use seimei_core::tasks::{self, Board};
use seimei_core::terminal;
use seimei_core::threads::{self as threads_mod, ThreadDefaults, ThreadManager};
use seimei_core::tools::Tools;
use seimei_core::transcripts::brief;
use seimei_core::uploads::Uploads;
use seimei_core::usage::Usage;
use seimei_core::util::{as_text, flag, now, read_json, truthy, write_json};
use seimei_core::watches::Watches;
use seimei_core::workers::harness::{self, Delivery};
use seimei_core::workers::{self, Pool};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; style-src 'self'; script-src 'self'; font-src 'self'; media-src 'self' blob:; \
                   connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const HEARTBEAT: Duration = Duration::from_secs(15);

pub(crate) type ApiResult = Result<Response, Response>;

mod swarms;
mod threads;

/// Resolves once `App::shutdown_streams` fires, dropping the `!Send` watch guard immediately.
pub(crate) async fn wait_shutdown(shut: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = shut.wait_for(|&v| v).await;
}

fn conflict(e: impl std::fmt::Display) -> Response {
    json_status(StatusCode::CONFLICT, json!({"error": e.to_string()}))
}

fn bad_request() -> Response {
    text(StatusCode::BAD_REQUEST, "Bad request.")
}

/// Request body caps: plugin webhooks, before login, for a message with pictures, and for the rest.
const PLUGIN_HOOK_BODY: usize = 16 << 10;
const PUBLIC_BODY: usize = 64 << 10;
const SEND_BODY: usize = 40 << 20;
const BODY: usize = 1 << 20;

/// Everything else needs a session. The page at / decides between the app and the login screen itself.
const PUBLIC: [(&str, &str); 7] = [
    ("GET", "/"),
    // The page's service worker: it shows the pushes.
    ("GET", "/sw.js"),
    ("POST", "/api/auth/password"),
    ("POST", "/api/auth/passkey/options"),
    ("POST", "/api/auth/passkey/login"),
    // The first-run check, and the background connection, which carries its own secret.
    ("GET", "/api/hello"),
    ("GET", "/api/push/ws"),
];
/// The app's own login calls: it sends no Origin, and a code or a keystore signature is the proof.
const DEVICE_PUBLIC: [(&str, &str); 3] =
    [("POST", "/api/devices/claim"), ("POST", "/api/devices/challenge"), ("POST", "/api/devices/login")];

/// One static web asset, stored pre-compressed when smaller to keep heap and .rodata lean.
struct Asset {
    bytes: Bytes,
    gzip: bool,
}

/// Live-reloadable web assets and resolved `[theme]` config.
struct WebBundle {
    theme_config: seimei_core::theme::Config,
    assets: HashMap<String, Asset>,
    pages: HashMap<&'static str, Asset>,
    web_etag: HeaderValue,
}

fn build_web_bundle(web: Option<&Path>, brand: &str, theme_config: seimei_core::theme::Config) -> WebBundle {
    let (version, mut assets) = load_web(web, brand, &theme_config);
    let mut pages = HashMap::new();
    for name in ["index.html", "login.html"] {
        let page =
            assets.remove(name).map(|a| String::from_utf8_lossy(&raw_asset(&a)).into_owned()).unwrap_or_default();
        let page =
            theme_page(&brand_page(&page, brand), &theme_config).replace("\"static/", &format!("\"static/{version}/"));
        let raw = Bytes::from(page);
        pages.insert(name, pack_compressed(raw));
    }
    let web_etag = HeaderValue::from_str(&format!("\"{version}\"")).expect("valid etag");
    WebBundle { theme_config, assets, pages, web_etag }
}

/// The server's shared state: the parts from core plus the web page's files, built once at startup.
pub struct App {
    pub brand: String,
    web_dir: Option<PathBuf>,
    web: RwLock<WebBundle>,
    pub config_path: PathBuf,
    config_lock: Mutex<()>,
    pub events: Arc<EventLog>,
    pub auth: Option<Arc<Auth>>,
    pub origins: HashSet<String>,
    hosts: HashSet<String>,
    pub app_dir: PathBuf,
    pub theme: PathBuf,
    pub board: Arc<Mutex<Board>>,
    pub dispatcher: Arc<Dispatcher>,
    pub approvals: Arc<Approvals>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub push: Arc<Push>,
    pub pool: Arc<Pool>,
    /// Persistent per-project threads.
    pub threads: Arc<ThreadManager>,
    /// The user's own sessions, for the page and the dispatcher.
    pub watcher: Arc<Watcher>,
    /// Hand off and Take over: sessions moving between the user and the shikigami.
    pub adopter: Arc<Adopter>,
    /// The dispatcher's watch rules.
    pub watches: Arc<Watches>,
    /// The swarms of shikigami (docs: the swarm tool).
    pub swarms: Arc<seimei_core::swarm::Swarms>,
    pub usage: Arc<Usage>,
    pub cost: Arc<Cost>,
    pub worker_events: Arc<WorkerEvents>,
    audit: PathBuf,
    /// Dictation (docs/asr.md); None when `[asr]` is off.
    pub asr: Option<Arc<seimei_core::asr::Asr>>,
    /// Voice mode (docs/voice.md); None unless `[voice] on`.
    pub voice: Option<Arc<seimei_core::voice::Voice>>,
    /// The watch's adb relay (docs/watch-adb.md): adb's connections waiting for their watch.
    pub adb: adb::Relay,
    /// Signals open WebSocket streams to close on graceful server shutdown.
    shutdown: tokio::sync::watch::Sender<bool>,
    /// The secrets the user gave on a card (docs/security.md).
    pub secrets: Arc<Secrets>,
    /// Pre-framed SSE fanout: one frame per event, cloned to every connected client.
    sse: Arc<SseHub>,
}

/// One pre-framed SSE event with its id, shared by every connected stream.
struct SseFrame {
    id: Option<i64>,
    bytes: Bytes,
}

struct SseHubInner {
    clients: Vec<mpsc::Sender<SseFrame>>,
    pumping: bool,
}

/// Fans pre-framed SSE bytes out to all connected streams, framing each event once.
struct SseHub {
    events: Arc<EventLog>,
    files: Arc<Files>,
    inner: Mutex<SseHubInner>,
}

impl SseHub {
    fn subscribe(self: &Arc<Self>) -> (mpsc::Receiver<SseFrame>, ClientGuard) {
        let (tx, rx) = mpsc::channel(1024);
        let (guard, sub) = {
            let mut inner = self.inner.lock().unwrap();
            inner.clients.push(tx);
            let sub = if !inner.pumping {
                inner.pumping = true;
                Some(self.events.subscribe())
            } else {
                None
            };
            (self.events.client_guard(), sub)
        };
        if let Some(sub) = sub {
            let hub = self.clone();
            tokio::spawn(async move {
                hub.pump(sub).await;
            });
        }
        (rx, guard)
    }

    async fn pump(self: Arc<Self>, mut sub: mpsc::Receiver<Event>) {
        while let Some(ev) = sub.recv().await {
            let active = !self.inner.lock().unwrap().clients.is_empty();
            if !active {
                continue;
            }
            let id = ev.get("id").and_then(Value::as_i64);
            let bytes = frame_event(&self.files, &ev);
            let mut inner = self.inner.lock().unwrap();
            inner.clients.retain(|tx| tx.try_send(SseFrame { id, bytes: bytes.clone() }).is_ok());
        }
        let mut inner = self.inner.lock().unwrap();
        inner.clients.clear();
        inner.pumping = false;
    }
}

/// What the server is built from.
pub struct Setup {
    pub events: Arc<EventLog>,
    pub auth: Option<Arc<Auth>>,
    pub origins: HashSet<String>,
    /// The web UI's folder; None for the one built into the binary.
    pub web: Option<PathBuf>,
    pub state: PathBuf,
    pub push: Arc<Push>,
    pub dispatcher: dispatcher::Config,
    /// The shikigami permission mode from config ([approvals] shikigami).
    pub shikigami: String,
    /// The terminal a released or lent session opens in (config [sessions] terminal).
    pub terminal: String,
    pub plugins: Arc<seimei_core::plugins::Plugins>,
    pub asr: Option<Arc<seimei_core::asr::Asr>>,
    pub voice: seimei_core::voice::Config,
    pub memory: seimei_core::memory::Config,
    pub theme: seimei_core::theme::Config,
}

impl App {
    pub fn new(setup: Setup) -> std::io::Result<App> {
        let Setup {
            events,
            auth,
            origins,
            web,
            state,
            push,
            dispatcher: disp,
            shikigami,
            terminal,
            plugins,
            asr,
            voice,
            memory,
            theme: theme_config,
        } = setup;
        let state = state.as_path();
        let brand = push.brand().to_string();
        // Only these Host headers are served: a page using DNS rebinding cannot read the API from the browser.
        let mut hosts: HashSet<String> = ["localhost", "127.0.0.1", "::1"].map(String::from).into();
        hosts.extend(origins.iter().filter_map(|o| url::Url::parse(o).ok()?.host_str().map(String::from)));
        let web_bundle = build_web_bundle(web.as_deref(), &brand, theme_config);
        let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
        let usage = Arc::new(Usage::new(state, Some(events.clone())));
        let cost =
            Arc::new(Cost::with_cache(&seimei_core::workers::harness::projects_dir(), state.join("cost-cache.json")));
        let approvals = Arc::new(Approvals::new(events.clone()));
        let audit = Arc::new(Audit::new(state));
        let parts = workers::Parts {
            events: events.clone(),
            board: board.clone(),
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit: audit.clone(),
            terminal,
            plugins,
        };
        let pool = Pool::new(state, &shikigami, &disp.about, parts)?;
        let swarms = seimei_core::swarm::Swarms::open(&state.join("swarms.json"), events.clone());
        swarms.set_pool(&pool);
        let _ = pool.swarms.set(swarms.clone());
        // Approval cards of a swarm member carry the swarm's tag for the [swarm: title] pill.
        approvals.set_pool(&pool);
        let _ = pool.cost.set(cost.clone());
        let _ = pool.main_harness.set(disp.harness.clone());
        let (files, uploads, artifacts) = (pool.files.clone(), pool.uploads.clone(), pool.artifacts.clone());
        let p = pool.clone();
        let _ = audit.tell.set(Box::new(move |w, line, urgent, key| p.tell(w, line, urgent, key)));
        let worker_events = Arc::new(WorkerEvents::new(events.clone()));
        let adopter = Adopter::new(pool.clone(), approvals.clone(), state);
        let p = pool.clone();
        let tell = Box::new(move |line: &str| p.notify(line, false, None));
        let watches = Arc::new(Watches::new(&state.join("watches.json"), push.clone(), tell));
        let _ = watches.plugins.set(pool.plugins.clone());
        let p = pool.clone();
        let _ = watches.worker_state.set(Box::new(move |id| p.get(id).map(|w| w.state())));
        let p = pool.clone();
        let _ = watches.worker_report.set(Box::new(move |id| {
            let w = p.get(id)?;
            let r = w.rec();
            let text = if !r.result.trim().is_empty() {
                r.result
            } else if let Some(last) = seimei_core::tools::peek_log_last_assistant(w.log.path()) {
                last
            } else {
                r.summary
            };
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }));
        let line = Arc::new(seimei_core::voice::Line::default());
        let secrets = Arc::new(Secrets::new(state, events.clone(), approvals.clone()));
        let memory_index = Arc::new(seimei_core::memory::MemoryIndex::new(memory.dir, state.join("notes.md")));
        let tools = Arc::new(Tools {
            secrets: secrets.clone(),
            memory: memory_index,
            line: line.clone(),
            adopter: adopter.clone(),
            watches: watches.clone(),
            pool: pool.clone(),
            worker_events: worker_events.clone(),
            events: events.clone(),
            files: files.clone(),
            uploads: uploads.clone(),
            artifacts: artifacts.clone(),
            board: board.clone(),
            usage: usage.clone(),
            cost: cost.clone(),
            push: push.clone(),
            ask: disp.on_acp(),
        });
        // A harness that cannot serve the dispatcher's tools in-process reaches them through the plugin socket.
        let _ = pool.tools.set(Arc::downgrade(&tools));
        let weak = Arc::downgrade(&tools);
        let _ = pool.plugins.seimei.set(Box::new(move |msg| {
            let tools = weak.upgrade();
            Box::pin(async move { tools?.handle(msg).await })
        }));
        let weak_for = Arc::downgrade(&tools);
        let _ = pool.plugins.seimei_for.set(Box::new(move |msg, worker_id| {
            let tools = weak_for.upgrade();
            Box::pin(async move { tools?.handle_for(msg, worker_id).await })
        }));
        let reader = tools.clone();
        let about = disp.about.clone();
        let thread_defaults = ThreadDefaults::from_dispatcher(&disp);
        let dispatcher = Dispatcher::new(
            disp,
            events.clone(),
            state,
            usage.clone(),
            approvals.clone(),
            audit.clone(),
            tools.clone(),
        );
        let threads = ThreadManager::open(threads_mod::Parts {
            state: state.to_path_buf(),
            main_events: events.clone(),
            defaults: thread_defaults,
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit: audit.clone(),
            tools,
            push: push.clone(),
            board: board.clone(),
            pool: pool.clone(),
        })?;
        let voice = voice.on.then(|| {
            let p = pool.clone();
            seimei_core::voice::Voice::new(
                voice,
                events.clone(),
                dispatcher.clone(),
                audit.clone(),
                Box::new(move |name, a| reader.lookup(name, a)),
                Box::new(move || p.denied()),
                state,
                &about,
                asr.clone(),
                line,
            )
        });
        let _ = pool.dispatcher.set(dispatcher.clone());
        let d = dispatcher.clone();
        let _ = watches.wake.set(Box::new(move |line| d.wake(line)));
        let (d_wf, tm_wf) = (dispatcher.clone(), threads.clone());
        let _ = watches.wake_for.set(Box::new(move |owner, line| {
            if let Some(tid) = owner
                && let Some(t) = tm_wf.get(tid)
            {
                t.dispatcher.wake(line);
                return;
            }
            d_wf.wake(line);
        }));
        let p_tf = pool.clone();
        let _ = watches.tell_for.set(Box::new(move |owner, line| p_tf.notify_for(owner, line, false, None)));
        let tm_tn = threads.clone();
        let _ = watches.thread_name.set(Box::new(move |id| tm_tn.name_of(id)));
        let _ = pool.watches.set(watches.clone());
        let _ = pool.push.set(push.clone());
        let watcher = Arc::new(Watcher::new(events.clone(), pool.clone()));
        let w_sessions = watcher.clone();
        let _ = watches.session_state.set(Box::new(move |id| w_sessions.session_state(id)));
        let sse = Arc::new(SseHub {
            events: events.clone(),
            files: files.clone(),
            inner: Mutex::new(SseHubInner { clients: Vec::new(), pumping: false }),
        });
        Ok(App {
            brand,
            web_dir: web,
            web: RwLock::new(web_bundle),
            config_path: seimei_core::util::config_file(),
            config_lock: Mutex::new(()),
            events,
            auth,
            origins,
            hosts,
            app_dir: state.join("app"),
            theme: state.join("theme.json"),
            board,
            dispatcher,
            approvals,
            files,
            uploads,
            artifacts,
            push,
            pool,
            threads,
            watcher,
            adopter,
            watches,
            swarms,
            usage,
            cost,
            worker_events,
            audit: state.join("audit.jsonl"),
            asr,
            voice,
            adb: Default::default(),
            shutdown: tokio::sync::watch::channel(false).0,
            secrets,
            sse,
        })
    }

    /// Rebuilds the in-memory web bundle so `[theme]` changes apply live without a server restart.
    pub fn reload_theme(&self, theme_config: seimei_core::theme::Config) {
        let next = build_web_bundle(self.web_dir.as_deref(), &self.brand, theme_config);
        *self.web.write().unwrap() = next;
    }

    /// Closes open SSE and WebSocket streams so graceful shutdown completes without hanging.
    pub fn shutdown_streams(&self) {
        self.events.close();
        self.push.stream.close_all();
        self.adb.close_waiting();
        let _ = self.shutdown.send(true);
    }

    pub(crate) fn shutdown_rx(&self) -> tokio::sync::watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Urgent: a phone paired, a passkey added, login data forged on the server.
    pub fn alarm(events: &EventLog, push: &Arc<Push>, title: &str, text: &str) {
        let _ = events.add(json!({"type": "system", "level": "error", "text": format!("{title}. {text}")}));
        push.ping(title, text, "urgent", None, false);
    }

    /// Pictures carry their size, so lazy images keep their space before they load.
    pub(crate) fn sized<'a>(&self, ev: &'a Value) -> Cow<'a, Value> {
        sized_event(&self.files, ev)
    }

    fn state(&self) -> Value {
        let mut st = self.dispatcher.state();
        if let Some(obj) = st.as_object_mut() {
            obj.insert("build_commit".into(), json!(seimei_core::build::BUILD_COMMIT));
            obj.insert("client_protocol".into(), json!(seimei_core::build::CLIENT_PROTOCOL));
        }
        st
    }

    /// Metrics for every shikigami (or one), newest first. Blocking: it prices transcripts.
    fn metrics(&self, only: Option<&str>) -> Vec<Value> {
        self.pool.metrics(&self.cost, &self.worker_events, only)
    }

    /// Metrics for one project thread. Blocking: it prices transcripts.
    pub(crate) fn thread_metrics(&self, id: &str) -> Option<Value> {
        self.threads.metrics(&self.cost, id)
    }
}

fn sized_event<'a>(files: &Files, ev: &'a Value) -> Cow<'a, Value> {
    let mut ev = Cow::Borrowed(ev);
    if ev["type"] == "w" && ev.get("ev").is_some_and(Value::is_object) {
        let inner = sized_event(files, &ev["ev"]);
        if matches!(inner, Cow::Owned(_)) {
            ev.to_mut()["ev"] = inner.into_owned();
        }
        return ev;
    }
    if ev["type"] == "image"
        && ev.get("w").is_none()
        && let Some([w, h]) = files.dims(ev["file"].as_str().unwrap_or(""))
    {
        let e = ev.to_mut();
        e["w"] = json!(w);
        e["h"] = json!(h);
    }
    if ev.get("sizes").is_none()
        && let Some(images) = ev["images"].as_array().filter(|i| !i.is_empty())
    {
        let sizes: Vec<[u32; 2]> =
            images.iter().map(|n| files.dims(n.as_str().unwrap_or("")).unwrap_or([0, 0])).collect();
        ev.to_mut()["sizes"] = json!(sizes);
    }
    ev
}

/// One SSE frame for a stored or flashed event, sized once for all subscribers.
fn frame_event(files: &Files, ev: &Value) -> Bytes {
    let sized = sized_event(files, ev);
    sse(sized.as_ref())
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web.rs"));
}

fn raw_asset(asset: &Asset) -> Bytes {
    if asset.gzip { gunzip_bytes(&asset.bytes).unwrap_or_else(|| asset.bytes.clone()) } else { asset.bytes.clone() }
}

fn pack_compressed(raw: Bytes) -> Asset {
    match gzip_bytes(&raw, flate2::Compression::default()) {
        Some(gz) if gz.len() < raw.len() => Asset { bytes: gz, gzip: true },
        _ => Asset { bytes: raw, gzip: false },
    }
}

fn pack_asset(name: &str, data: Vec<u8>) -> Asset {
    let keep_raw = matches!(name, "index.html" | "login.html");
    let raw = Bytes::from(data);
    if !keep_raw && is_compressible(name) && raw.len() >= 256 {
        pack_compressed(raw)
    } else {
        Asset { bytes: raw, gzip: false }
    }
}

/// Applies brand and theme mutations to raw asset bytes in one pass before packing.
fn customize_raw(
    name: &str,
    raw: &[u8],
    brand: &str,
    surface: Option<&str>,
    extra_css: Option<&str>,
) -> Option<Vec<u8>> {
    match name {
        "manifest.webmanifest" => {
            let mut v: Value = serde_json::from_slice(raw).ok()?;
            let obj = v.as_object_mut()?;
            obj.insert("name".into(), json!(brand));
            obj.insert("short_name".into(), json!(brand));
            if let Some(surface) = surface {
                obj.insert("background_color".into(), json!(surface));
                obj.insert("theme_color".into(), json!(surface));
            }
            serde_json::to_vec_pretty(&v).ok()
        }
        "sw.js" => {
            let js = String::from_utf8_lossy(raw);
            let fallback = serde_json::to_string(brand).unwrap_or_else(|_| "\"seimei\"".into());
            Some(
                js.replace("d.title || 'meimei'", &format!("d.title || {fallback}"))
                    .replace("d.title || 'seimei'", &format!("d.title || {fallback}"))
                    .into_bytes(),
            )
        }
        "style.css" => {
            let extra = extra_css?;
            let mut out = String::from_utf8_lossy(raw).into_owned();
            out.push_str(extra);
            Some(out.into_bytes())
        }
        _ => None,
    }
}

/// Applies the configured brand name to the embedded HTML shell and login page.
fn brand_page(html: &str, brand: &str) -> String {
    let escaped = seimei_core::brand::html_escape(brand);
    let html = html
        .replace(
            "<meta name=\"application-name\" content=\"meimei\">",
            &format!("<meta name=\"application-name\" content=\"{escaped}\">"),
        )
        .replace("<title>meimei</title>", &format!("<title>{escaped}</title>"))
        .replace("<h1 id=\"title\">meimei</h1>", &format!("<h1 id=\"title\">{escaped}</h1>"))
        .replace("<h1>meimei</h1>", &format!("<h1>{escaped}</h1>"))
        .replace("<b id=\"hello-name\">meimei</b>", &format!("<b id=\"hello-name\">{escaped}</b>"))
        .replace("<b>meimei</b>", &format!("<b id=\"hello-name\">{escaped}</b>"))
        .replace("placeholder=\"Message meimei\"", &format!("placeholder=\"Message {escaped}\""))
        .replace("aria-label=\"Message meimei\"", &format!("aria-label=\"Message {escaped}\""));
    html.replace(
        "<meta name=\"application-name\" content=\"seimei\">",
        &format!("<meta name=\"application-name\" content=\"{escaped}\">"),
    )
    .replace("<title>seimei</title>", &format!("<title>{escaped}</title>"))
    .replace("<h1 id=\"title\">seimei</h1>", &format!("<h1 id=\"title\">{escaped}</h1>"))
    .replace("<h1>seimei</h1>", &format!("<h1>{escaped}</h1>"))
    .replace("<b id=\"hello-name\">seimei</b>", &format!("<b id=\"hello-name\">{escaped}</b>"))
    .replace("<b>seimei</b>", &format!("<b id=\"hello-name\">{escaped}</b>"))
    .replace("placeholder=\"Message seimei\"", &format!("placeholder=\"Message {escaped}\""))
    .replace("aria-label=\"Message seimei\"", &format!("aria-label=\"Message {escaped}\""))
}

/// Injects `<meta name="seimei-theme">` and updates `theme-color` in HTML shells when `[theme]` is configured.
fn theme_page(html: &str, theme: &seimei_core::theme::Config) -> String {
    if theme.is_empty() {
        return html.to_string();
    }
    let mut out = html.to_string();
    let surface = theme.default_surface();
    if let Some(surface) = &surface {
        out = out.replace(
            "<meta name=\"theme-color\" content=\"#1e1e2e\">",
            &format!("<meta name=\"theme-color\" content=\"{surface}\">"),
        );
    }
    if let Some(meta) = theme.web_meta_json() {
        let escaped = seimei_core::brand::html_escape(&meta);
        let tag = format!("<meta name=\"seimei-theme\" content=\"{escaped}\">");
        let color_tag = match &surface {
            Some(s) => format!("<meta name=\"theme-color\" content=\"{s}\">"),
            None => "<meta name=\"theme-color\" content=\"#1e1e2e\">".into(),
        };
        if out.contains(&color_tag) {
            out = out.replace(&color_tag, &format!("{color_tag}\n{tag}"));
        }
    }
    out
}

/// The page files: the ones built in, or a snapshot of a folder at startup, so edits on disk never mix with a running server.
/// Assets live under /static/<hash>/, so a restart gets fresh URLs past any cache.
fn load_web(web: Option<&Path>, brand: &str, theme: &seimei_core::theme::Config) -> (String, HashMap<String, Asset>) {
    let surface = (!theme.is_empty()).then(|| theme.default_surface()).flatten();
    let extra_css = (!theme.is_empty()).then(|| theme.default_css()).flatten();
    let mut files: Vec<(String, Asset)> = vec![];
    if let Some(web) = web {
        let mut stack = vec![web.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(data) = std::fs::read(&p) {
                    let name = p.strip_prefix(web).unwrap().to_string_lossy().into_owned();
                    let data =
                        customize_raw(&name, &data, brand, surface.as_deref(), extra_css.as_deref()).unwrap_or(data);
                    files.push((name.clone(), pack_asset(&name, data)));
                }
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
    } else {
        files = embedded::WEB
            .iter()
            .map(|&(n, d, gz)| {
                let asset = Asset { bytes: Bytes::from_static(d), gzip: gz };
                let needs_edit =
                    matches!(n, "manifest.webmanifest" | "sw.js") || (n == "style.css" && extra_css.is_some());
                let asset = if needs_edit {
                    let raw = raw_asset(&asset);
                    match customize_raw(n, &raw, brand, surface.as_deref(), extra_css.as_deref()) {
                        Some(updated) => pack_asset(n, updated),
                        None => asset,
                    }
                } else {
                    asset
                };
                (n.to_string(), asset)
            })
            .collect();
    }
    if let Some(custom_json) = (!theme.is_empty()).then(|| theme.custom_theme_json()).flatten() {
        let packed = pack_asset("themes/custom.json", custom_json);
        if let Some((_, existing)) = files.iter_mut().find(|(n, _)| n == "themes/custom.json") {
            *existing = packed;
        } else {
            files.push(("themes/custom.json".into(), packed));
            files.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
    (web_version(&files, brand, theme), files.into_iter().collect())
}

/// The files' hash, in name order: their /static/<hash>/ URLs.
fn web_version(files: &[(String, Asset)], brand: &str, theme: &seimei_core::theme::Config) -> String {
    let mut h = openssl::sha::Sha256::new();
    h.update(brand.as_bytes());
    if let Some(meta) = theme.web_meta_json() {
        h.update(meta.as_bytes());
    }
    for (name, asset) in files {
        h.update(name.as_bytes());
        h.update(&asset.bytes);
    }
    seimei_core::util::hex(&h.finish())[..12].to_string()
}

fn is_compressible(name: &str) -> bool {
    matches!(
        name.rsplit('.').next().unwrap_or(""),
        "html" | "css" | "js" | "webmanifest" | "json" | "svg" | "txt" | "LICENSE"
    )
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.split(',').any(|p| p.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("gzip")))
}

fn gzip_bytes(data: &[u8], level: flate2::Compression) -> Option<Bytes> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 3), level);
    enc.write_all(data).ok()?;
    enc.finish().ok().map(Bytes::from)
}

fn gunzip_bytes(data: &[u8]) -> Option<Bytes> {
    use std::io::Read;
    let mut dec = flate2::read::GzDecoder::new(data);
    let mut out = Vec::with_capacity(data.len().saturating_mul(3));
    dec.read_to_end(&mut out).ok()?;
    Some(Bytes::from(out))
}

fn asset_body(asset: &Asset, headers: &HeaderMap) -> (Bytes, bool) {
    if asset.gzip {
        if accepts_gzip(headers) {
            (asset.bytes.clone(), true)
        } else {
            (gunzip_bytes(&asset.bytes).unwrap_or_else(|| asset.bytes.clone()), false)
        }
    } else {
        (asset.bytes.clone(), false)
    }
}

fn with_gzip(mut r: Response, is_gz: bool) -> Response {
    if is_gz {
        r.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    r
}

/// Streams a regular file from disk in 32 KiB chunks instead of loading multi-megabyte downloads into RAM.
async fn stream_file(path: &Path) -> Option<(Body, u64)> {
    let file = tokio::fs::File::open(path).await.ok()?;
    let size = file.metadata().await.ok()?.len();
    let stream = tokio_util::io::ReaderStream::with_capacity(file, 32 * 1024);
    Some((Body::from_stream(stream), size))
}

/// Streams `[start, start + len)` from disk in 32 KiB chunks for HTTP Range requests.
async fn stream_file_range(path: &Path, start: u64, len: u64) -> Option<Body> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path).await.ok()?;
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start)).await.ok()?;
    }
    let stream = tokio_util::io::ReaderStream::with_capacity(file.take(len), 32 * 1024);
    Some(Body::from_stream(stream))
}

#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    /// No usable Range header: serve the full file.
    Full,
    /// Inclusive `[start, end]` byte span inside `0..size`.
    Partial(u64, u64),
    /// Syntactically valid `bytes=` range outside `0..size`.
    Unsatisfiable,
}

/// Parses a single HTTP `Range: bytes=...` header per RFC 9110 section 14.1.2.
fn parse_byte_range(raw: &str, size: u64) -> ByteRange {
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return ByteRange::Full;
    };
    let spec = spec.trim();
    if spec.is_empty() || spec.contains(',') {
        return ByteRange::Full;
    }
    let Some((start_s, end_s)) = spec.split_once('-') else {
        return ByteRange::Full;
    };
    let (start_s, end_s) = (start_s.trim(), end_s.trim());
    if start_s.is_empty() {
        let Ok(suffix) = end_s.parse::<u64>() else {
            return ByteRange::Full;
        };
        if size == 0 || suffix == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Partial(size.saturating_sub(suffix), size - 1);
    }
    let Ok(start) = start_s.parse::<u64>() else {
        return ByteRange::Full;
    };
    let end = if end_s.is_empty() {
        if size == 0 || start >= size {
            return ByteRange::Unsatisfiable;
        }
        size - 1
    } else {
        let Ok(e) = end_s.parse::<u64>() else {
            return ByteRange::Full;
        };
        if size == 0 || start >= size || e < start {
            return ByteRange::Unsatisfiable;
        }
        e.min(size - 1)
    };
    ByteRange::Partial(start, end)
}

fn audio_mime(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "flac" => Some("audio/flac"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "m4a" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "ogg" | "oga" => Some("audio/ogg"),
        "opus" => Some("audio/opus"),
        "weba" => Some("audio/webm"),
        _ => None,
    }
}

fn mime(name: &str) -> &'static str {
    if let Some(m) = audio_mime(name) {
        return m;
    }
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "webmanifest" => "application/manifest+json",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff2" => "font/woff2",
        "txt" | "LICENSE" => "text/plain",
        _ => "application/octet-stream",
    }
}

type Shared = State<Arc<App>>;

/// Every route, with the login and Origin checks in front of what needs them.
pub fn router(app: Arc<App>) -> Router {
    let mut r = Router::new()
        .route("/", get(index))
        .route("/static/{version}/{*path}", get(static_file))
        .route("/sw.js", get(service_worker))
        .route("/api/hello", get(hello))
        .route("/api/commands", get(commands::list))
        .route("/api/history", get(history))
        .route("/api/search", get(search))
        .route("/api/export", get(export))
        .route("/api/stream", get(stream))
        .route("/api/auth/me", get(me))
        .route("/api/app", get(app_info))
        .route("/api/app/seimei.apk", get(apk))
        .route("/api/config", get(config_get).put(config_put))
        .route("/api/theme", get(theme_get).post(theme_set))
        .route("/api/tasks", get(tasks_view))
        .route("/api/tasks/archive", get(tasks_archive))
        .route("/api/tasks/{tid}/tick", post(task_tick))
        .route("/api/presence", post(presence))
        .route("/api/files/{name}", get(file))
        .route("/api/artifacts/{id}", get(artifact))
        .route("/api/local", get(local_file))
        .route("/api/upload", post(upload))
        .route("/api/uploads/{id}", get(uploaded))
        .route("/api/send", post(send))
        .route("/api/interrupt", post(interrupt))
        .route("/api/approvals/{aid}", post(decide))
        .route("/api/approvals/{aid}/secret", post(secret_give))
        .route("/api/secrets", get(secrets_list))
        .route("/api/secrets/{name}/delete", post(secret_delete))
        .route("/api/usage", get(usage_view))
        .route("/api/usage/today", get(usage_today))
        .route("/api/cost", get(cost_view))
        .route("/api/metrics", get(metrics_view))
        .route("/api/audit", get(audit))
        .route("/api/workers", get(workers_all))
        .route("/api/workers/{id}", get(worker_history))
        .route("/api/workers/{id}/metrics", get(worker_metrics))
        .route("/api/workers/{id}/send", post(worker_send))
        .route("/api/workers/{id}/settle", post(worker_settle))
        .route("/api/workers/{id}/stop", post(worker_stop))
        .route("/api/workers/{id}/tune", post(worker_tune))
        .route("/api/workers/{id}/archive", post(worker_archive))
        .route("/api/workers/{id}/laptop", post(worker_laptop))
        .route("/api/workers/{id}/release", post(worker_release))
        .route("/api/threads", get(threads::list).post(threads::create))
        .route("/api/threads/{id}", get(threads::history).patch(threads::update).delete(threads::delete))
        .route("/api/threads/{id}/send", post(threads::send))
        .route("/api/threads/{id}/stop", post(threads::stop))
        .route("/api/threads/{id}/seen", post(threads::seen))
        .route("/api/threads/{id}/compact", post(threads::compact))
        .route("/api/threads/{id}/new", post(threads::rollover))
        .route("/api/threads/{id}/metrics", get(threads::metrics))
        .route("/api/swarms", get(swarms::list))
        .route("/api/swarms/{id}", get(swarms::get))
        .route("/api/swarms/{id}/post", post(swarms::post))
        .route("/api/swarms/{id}/pause", post(swarms::pause))
        .route("/api/swarms/{id}/resume", post(swarms::resume))
        .route("/api/swarms/{id}/stop", post(swarms::stop))
        .route("/api/swarms/{id}/close", post(swarms::close))
        .route("/api/watches", get(threads::watches))
        .route("/api/watches/{id}/remove", post(threads::watch_remove))
        .route("/api/gallery", get(threads::gallery))
        .route("/api/sessions/{pid}/adopt", post(session_adopt))
        .route("/api/sessions/{pid}", get(session))
        .route("/api/sessions/{pid}/send", post(session_send))
        .route("/api/sessions/{pid}/stop", post(session_stop))
        .route("/api/sessions/{pid}/archive", post(session_archive))
        .route("/api/sessions/{pid}/answer", post(session_answer))
        .route("/api/asr", get(asr::status).post(asr::transcribe))
        .route("/api/asr/ws", get(asr::ws))
        .route("/api/asr/edit", post(asr::edited))
        .route("/api/voice", get(voice::status))
        .route("/api/voice/ws", get(voice::ws))
        .route("/_mcp/{plugin}", post(mcp_http))
        .route("/_mcp/{plugin}/{scope}", post(mcp_http_scoped))
        .route("/hooks/{plugin}/{target}", post(plugin_hook));
    if app.auth.is_some() {
        r = r
            .route("/api/auth/password", post(login_password))
            .route("/api/auth/passkey/options", post(passkey_options))
            .route("/api/auth/passkey/login", post(passkey_login))
            .route("/api/auth/passkey/register/options", post(register_options))
            .route("/api/auth/passkey/register", post(register))
            .route("/api/auth/logout", post(logout))
            .route("/api/devices/pair", post(pair))
            .route("/api/devices/claim", post(claim))
            .route("/api/devices/challenge", post(device_challenge))
            .route("/api/devices/login", post(device_login))
            .route("/api/devices", get(devices))
            .route("/api/devices/{id}/revoke", post(revoke))
            .route("/api/devices/push", get(push_info).post(push_token))
            .route("/api/devices/push/test", post(push_test))
            .route("/api/adb/ready", post(adb::ready))
            .route("/api/adb/ws", get(adb::ws))
            .route("/api/push/ws", get(push_ws))
            .route("/api/push/web", get(web_push_info).post(web_push_set));
    }
    r.fallback(not_found).layer(middleware::from_fn_with_state(app.clone(), gate)).with_state(app)
}

fn text(status: StatusCode, body: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body.to_string()).into_response()
}

fn json_status(status: StatusCode, v: Value) -> Response {
    let body = serde_json::to_vec(&v).unwrap_or_default();
    (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response()
}

fn ok_json_bytes(body: Vec<u8>) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response()
}

fn ok(v: Value) -> Response {
    json_status(StatusCode::OK, v)
}

/// Runs a blocking closure off the async runtime and wraps its JSON result as a 200 response.
pub(crate) async fn blocking_json<F>(f: F) -> Response
where
    F: FnOnce() -> Value + Send + 'static,
{
    ok(tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| json!({})))
}

async fn not_found() -> Response {
    text(StatusCode::NOT_FOUND, "404: Not Found")
}

/// Streamable HTTP MCP endpoint for built-in plugins: localhost-only, authenticated by the session's bearer token.
async fn mcp_http(State(app): Shared, UrlPath(plugin): UrlPath<String>, headers: HeaderMap, body: Bytes) -> Response {
    mcp_http_inner(&app, &plugin, None, &headers, &body).await
}

/// Scoped Streamable HTTP MCP endpoint: separates per-worker/per-toolset client caches and enforces owner matching against the bearer token.
async fn mcp_http_scoped(
    State(app): Shared,
    UrlPath((plugin, scope)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    mcp_http_inner(&app, &plugin, Some(&scope), &headers, &body).await
}

async fn mcp_http_inner(app: &App, plugin: &str, scope: Option<&str>, headers: &HeaderMap, body: &Bytes) -> Response {
    let Some(token) = Auth::bearer(headers) else {
        return text(StatusCode::UNAUTHORIZED, "missing bearer token");
    };
    let Ok(msg) = serde_json::from_slice::<Value>(body) else {
        return bad_request();
    };
    match app.pool.plugins.handle_http_mcp_scoped(plugin, scope, &token, msg, &app.approvals).await {
        Ok(Some(reply)) => ok(reply),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(seimei_core::plugins::McpError::Unauthorized) => text(StatusCode::UNAUTHORIZED, "invalid session token"),
        Err(seimei_core::plugins::McpError::Forbidden) => text(StatusCode::FORBIDDEN, "plugin not granted"),
        Err(seimei_core::plugins::McpError::NotFound) => not_found().await,
    }
}

/// Inbound plugin webhook endpoint: bypasses user session auth while each plugin enforces its own authentication.
async fn plugin_hook(
    State(app): Shared,
    UrlPath((plugin, target)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let wake = |line: &str| app.dispatcher.wake(line);
    let ctx = seimei_core::plugins::HookContext { audit: &app.pool.audit, wake: &wake };
    match app.pool.plugins.hook(&plugin, &target, &headers, &body, &ctx).await {
        Some(reply) => {
            let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            json_status(status, reply.body)
        }
        None => not_found().await,
    }
}

fn host_of(headers: &HeaderMap) -> &str {
    let h = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    h.rsplit_once(':').map(|(a, _)| a).unwrap_or(h)
}

fn content_type_is(headers: &HeaderMap, want: &str) -> bool {
    let ct = headers.get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok()).unwrap_or("");
    ct.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case(want)
}

/// JSON bodies at least this large compress on a blocking thread.
const GZIP_OFFLOAD: usize = 64 * 1024;

async fn gate(State(app): Shared, req: Request, next: Next) -> Response {
    let host = host_of(req.headers());
    if !app.hosts.contains(host) {
        return text(StatusCode::MISDIRECTED_REQUEST, "unknown host");
    }
    let method = req.method().clone();
    let path_str = req.uri().path();
    let key = (method.as_str(), path_str);
    // Inbound plugin webhooks (/hooks/{plugin}/{target}) bypass user login and Origin checks; each plugin enforces its own auth and requires JSON up to 16 KiB.
    let plugin_hook = method == Method::POST && path_str.strip_prefix("/hooks/").is_some_and(|rest| rest.contains('/'));
    // In-process MCP over localhost HTTP: never reachable via an external Host, authenticated by its own per-session bearer token.
    let mcp = path_str.starts_with("/_mcp/");
    if mcp && !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return text(StatusCode::FORBIDDEN, "localhost only");
    }
    // Never trust the peer address: cloudflared connects from localhost too.
    let public = mcp
        || plugin_hook
        || PUBLIC.contains(&key)
        || DEVICE_PUBLIC.contains(&key)
        || (method == Method::GET && path_str.starts_with("/static/"));
    if let Some(auth) = &app.auth
        && !public
        && !auth.session(req.headers())
    {
        return text(StatusCode::UNAUTHORIZED, "Sign in required.");
    }
    let wants_gzip = accepts_gzip(req.headers());
    if method == Method::DELETE {
        let app_call = app.auth.is_some() && Auth::bearer_str(req.headers()).is_some();
        let origin = req.headers().get(header::ORIGIN).and_then(|h| h.to_str().ok()).unwrap_or("");
        if !app_call && !app.origins.contains(origin) {
            return text(StatusCode::FORBIDDEN, "forbidden");
        }
    }
    let mutating = matches!(method, Method::POST | Method::PUT | Method::PATCH);
    let path_owned = if mutating { Some(path_str.to_string()) } else { None };
    let mut req = req;
    if mutating {
        let path = path_owned.as_deref().unwrap_or("");
        let key = (method.as_str(), path);
        let declared: usize =
            req.headers().get(header::CONTENT_LENGTH).and_then(|h| h.to_str().ok()?.parse().ok()).unwrap_or(0);
        if plugin_hook && declared > PLUGIN_HOOK_BODY {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
        }
        if public && !mcp && !plugin_hook && declared > PUBLIC_BODY {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
        }
        // A bearer token is never sent on its own, so the app's calls need no Origin; cookies do.
        let app_call = mcp
            || plugin_hook
            || DEVICE_PUBLIC.contains(&key)
            || (app.auth.is_some() && Auth::bearer_str(req.headers()).is_some());
        // Uploads stream raw bytes; the Origin check is what keeps other sites out.
        let body_type = match path {
            "/api/upload" => "application/octet-stream",
            "/api/asr" => "audio/wav",
            _ => "application/json",
        };
        let origin = req.headers().get(header::ORIGIN).and_then(|h| h.to_str().ok()).unwrap_or("");
        if (!app_call && !app.origins.contains(origin)) || !content_type_is(req.headers(), body_type) {
            return text(StatusCode::FORBIDDEN, "forbidden");
        }
        // Body caps that also hold for chunked bodies. Uploads cap their own stream.
        if path != "/api/upload" {
            let cap = if plugin_hook {
                PLUGIN_HOOK_BODY
            } else if public && !mcp {
                PUBLIC_BODY
            } else if path == "/api/send" || (path.starts_with("/api/threads/") && path.ends_with("/send")) {
                SEND_BODY
            } else if path == "/api/asr" {
                asr::ASR_BODY
            } else {
                BODY
            };
            let (parts, body) = req.into_parts();
            let Ok(bytes) = axum::body::to_bytes(body, cap).await else {
                return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
            };
            req = Request::from_parts(parts, Body::from(bytes));
        }
    }
    let log_path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if resp.status().is_client_error() || resp.status().is_server_error() {
        eprintln!("INFO seimei.server: {method} {log_path} {}", resp.status().as_u16());
    }
    // Compress large in-memory JSON responses when the client accepts gzip; SSE and already-compressed assets pass through.
    if wants_gzip
        && resp.headers().get(header::CONTENT_ENCODING).is_none()
        && resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("application/json"))
        && axum::body::HttpBody::size_hint(resp.body()).exact().is_some_and(|n| n >= 1024)
    {
        let (mut parts, body) = resp.into_parts();
        if let Ok(raw) = axum::body::to_bytes(body, usize::MAX).await {
            // Large JSON bodies compress on a blocking thread so the two Tokio workers stay responsive.
            let (raw, gz) = if raw.len() >= GZIP_OFFLOAD {
                let fallback = raw.clone();
                tokio::task::spawn_blocking(move || {
                    let gz = gzip_bytes(&raw, flate2::Compression::fast()).filter(|g| g.len() < raw.len());
                    (raw, gz)
                })
                .await
                .unwrap_or_else(|_| (fallback, None))
            } else {
                let gz = gzip_bytes(&raw, flate2::Compression::fast()).filter(|g| g.len() < raw.len());
                (raw, gz)
            };
            if let Some(gz) = gz {
                parts.headers.remove(header::CONTENT_LENGTH);
                parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                parts.headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
                resp = Response::from_parts(parts, Body::from(gz));
            } else {
                resp = Response::from_parts(parts, Body::from(raw));
            }
        } else {
            return text(StatusCode::INTERNAL_SERVER_ERROR, "response error");
        }
    }
    let h = resp.headers_mut();
    // Preserve a route's stricter CSP (such as the artifact sandbox) instead of overwriting it with the app shell CSP.
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(CSP));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if app.auth.as_ref().is_some_and(|a| a.secure) {
        h.insert("strict-transport-security", HeaderValue::from_static("max-age=31536000"));
    }
    resp
}

/// The JSON object of a request body; anything else is a 400.
fn body(bytes: &Bytes) -> Result<Value, Response> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(bad_request()),
    }
}

fn agent(headers: &HeaderMap) -> String {
    headers.get(header::USER_AGENT).and_then(|h| h.to_str().ok()).unwrap_or("").to_string()
}

fn auth(app: &App) -> &Auth {
    app.auth.as_deref().expect("routed only with a login")
}

async fn index(State(app): Shared, headers: HeaderMap) -> Response {
    let page = match &app.auth {
        Some(a) if !a.session(&headers) => "login.html",
        _ => "index.html",
    };
    let (data, is_gz) = {
        let web = app.web.read().unwrap();
        asset_body(&web.pages[page], &headers)
    };
    with_gzip(
        (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::VARY, "Accept-Encoding"),
            ],
            data,
        )
            .into_response(),
        is_gz,
    )
}

async fn static_file(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath((_version, path)): UrlPath<(String, String)>,
) -> Response {
    // Old versions get the current files, so a page loaded before a restart still works.
    let loaded = {
        let web = app.web.read().unwrap();
        web.assets.get(&path).map(|asset| asset_body(asset, &headers))
    };
    let Some((data, is_gz)) = loaded else {
        return not_found().await;
    };
    with_gzip(
        (
            [
                (header::CONTENT_TYPE, mime(&path)),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                (header::VARY, "Accept-Encoding"),
            ],
            data,
        )
            .into_response(),
        is_gz,
    )
}

/// The service worker, from the site's root so it can show notifications for the whole page.
async fn service_worker(State(app): Shared, headers: HeaderMap) -> Response {
    let (etag, loaded) = {
        let web = app.web.read().unwrap();
        if headers.get(header::IF_NONE_MATCH).is_some_and(|v| v == web.web_etag) {
            return (
                StatusCode::NOT_MODIFIED,
                [(header::CACHE_CONTROL, HeaderValue::from_static("no-cache")), (header::ETAG, web.web_etag.clone())],
            )
                .into_response();
        }
        (web.web_etag.clone(), web.assets.get("sw.js").map(|asset| asset_body(asset, &headers)))
    };
    let Some((data, is_gz)) = loaded else {
        return not_found().await;
    };
    with_gzip(
        (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(mime("sw.js"))),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                (header::ETAG, etag),
                (header::VARY, HeaderValue::from_static("Accept-Encoding")),
            ],
            data,
        )
            .into_response(),
        is_gz,
    )
}

/// Public: tells the app's first-run check that this address is seimei, its user-facing name, harnesses, and optional theme config. Nothing about the machine.
async fn hello(State(app): Shared) -> Response {
    let mut body = json!({"seimei": 1, "name": app.brand, "harnesses": app.pool.harnesses()});
    if let Some(theme) = app.web.read().unwrap().theme_config.api_json() {
        body["theme"] = theme;
    }
    ok(body)
}

fn logged_in(app: &App, how: &str, headers: &HeaderMap) -> Response {
    let token = auth(app).new_session(how, &agent(headers), None);
    let mut r = ok(json!({"ok": true}));
    r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&auth(app).set_cookie(&token)).unwrap());
    r
}

async fn login_password(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let (good, wait) = auth(&app).check_password(&as_text(&b["password"])).await;
    if good {
        return Ok(logged_in(&app, "password", &headers));
    }
    Ok(json_status(StatusCode::UNAUTHORIZED, json!({"ok": false, "wait": wait})))
}

async fn passkey_options(State(app): Shared) -> Response {
    if auth(&app).passkey_count() == 0 {
        return json_status(StatusCode::CONFLICT, json!({"error": "no passkeys yet"}));
    }
    match auth(&app).login_options() {
        Ok(o) => ok(o),
        Err(e) => json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})),
    }
}

async fn passkey_login(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> Response {
    match body(&bytes).map(|b| auth(&app).login_verify(&b)) {
        Ok(Ok(())) => logged_in(&app, "passkey", &headers),
        _ => json_status(StatusCode::UNAUTHORIZED, json!({"ok": false})),
    }
}

/// Adding a passkey or a phone needs a browser login from the last few minutes.
fn fresh_login(app: &App, headers: &HeaderMap) -> Result<(), Response> {
    if auth(app).recent(headers) {
        return Ok(());
    }
    Err(json_status(StatusCode::FORBIDDEN, json!({"error": "Log out and in again first"})))
}

async fn register_options(State(app): Shared, headers: HeaderMap) -> ApiResult {
    fresh_login(&app, &headers)?;
    Ok(match auth(&app).register_options() {
        Ok(o) => ok(o),
        Err(e) => json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})),
    })
}

async fn register(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    fresh_login(&app, &headers)?;
    let b = body(&bytes)?;
    let name = as_text(&b["name"]);
    if let Err(e) = auth(&app).register_verify(&b["credential"], &name) {
        return Err(json_status(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": seimei_core::util::chars(&e.0, 200)}),
        ));
    }
    App::alarm(
        &app.events,
        &app.push,
        "Passkey added",
        &format!(
            "{}. If it was not you, run `seimei lockdown` on the server.",
            if name.is_empty() { "Unnamed" } else { &name }
        ),
    );
    Ok(ok(json!({"ok": true})))
}

async fn me(State(app): Shared) -> Response {
    let mut body = json!({
        "auth": app.auth.is_some(),
        "passkeys": app.auth.as_ref().map(|a| a.passkey_count()).unwrap_or(0),
        "name": app.brand,
        "build_commit": seimei_core::build::BUILD_COMMIT,
        "client_protocol": seimei_core::build::CLIENT_PROTOCOL,
    });
    if let Some(theme) = app.web.read().unwrap().theme_config.api_json() {
        body["theme"] = theme;
    }
    ok(body)
}

async fn pair(State(app): Shared, headers: HeaderMap) -> ApiResult {
    // Only a fresh browser login hands out codes: a phone cannot pair further phones.
    if Auth::bearer(&headers).is_some() {
        return Err(json_status(StatusCode::FORBIDDEN, json!({"error": "pair from the web page"})));
    }
    fresh_login(&app, &headers)?;
    let (code, exp) = auth(&app).pair_code();
    Ok(ok(json!({"code": code, "expires": exp})))
}

async fn claim(State(app): Shared, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    Ok(match auth(&app).claim(&as_text(&b["code"]), &as_text(&b["name"]), &as_text(&b["public_key"])) {
        Ok(device) => {
            let name = auth(&app).device(&device).map(|d| d.name).unwrap_or_default();
            App::alarm(
                &app.events,
                &app.push,
                "A phone was paired",
                &format!("{name}. If it was not you, run `seimei lockdown` on the server."),
            );
            ok(json!({"device": device}))
        }
        Err(e) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            json_status(StatusCode::UNAUTHORIZED, json!({"error": seimei_core::util::chars(&e.0, 200)}))
        }
    })
}

async fn device_challenge(State(app): Shared, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    Ok(match auth(&app).device_challenge(&as_text(&b["device"])) {
        Ok(nonce) => ok(json!({"nonce": nonce})),
        Err(_) => json_status(StatusCode::UNAUTHORIZED, json!({"error": "unknown device"})),
    })
}

async fn device_login(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    Ok(
        match auth(&app).device_login(
            &as_text(&b["device"]),
            &as_text(&b["nonce"]),
            &as_text(&b["signature"]),
            &agent(&headers),
        ) {
            Ok(token) => ok(json!({"token": token})),
            Err(_) => json_status(StatusCode::UNAUTHORIZED, json!({"error": "login failed"})),
        },
    )
}

async fn devices(State(app): Shared, headers: HeaderMap) -> Response {
    let mine = auth(&app).device_of(&headers);
    let list: Vec<Value> = auth(&app)
        .devices()
        .into_iter()
        .map(|mut d| {
            d["this"] = json!(mine.as_deref().is_some_and(|m| d["id"] == m));
            d
        })
        .collect();
    ok(json!({"devices": list}))
}

async fn revoke(State(app): Shared, headers: HeaderMap, UrlPath(id): UrlPath<String>) -> Response {
    // A paired app may unpair only itself, also with its token as the page's cookie in its own webview.
    if auth(&app).device_of(&headers).is_some_and(|d| d != id) {
        return json_status(StatusCode::FORBIDDEN, json!({"error": "unpair other devices from a browser's login"}));
    }
    if !auth(&app).revoke(&id) {
        return not_found().await;
    }
    app.push.stream.drop_device(&id);
    ok(json!({"ok": true}))
}

async fn logout(State(app): Shared, headers: HeaderMap) -> Response {
    auth(&app).end_session(&headers);
    let mut r = ok(json!({"ok": true}));
    r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&auth(&app).del_cookie()).unwrap());
    r
}

/// Reads non-secret server configuration and read-only metadata. Never returns secret values or secret file contents.
async fn config_get(State(app): Shared) -> Response {
    let _guard = app.config_lock.lock().unwrap();
    match seimei_core::config::load_view(&app.config_path) {
        Ok(view) => ok(view),
        Err(e) => json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e})),
    }
}

/// Validates and atomically writes non-secret server configuration to `config.toml` (mode 0600, `.bak` backup).
async fn config_put(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    // Only browser sessions edit server config; phone bearer tokens cannot change host commands or approval modes.
    if app.auth.as_ref().is_some_and(|a| a.device_of(&headers).is_some()) {
        return Err(text(StatusCode::FORBIDDEN, "server config can only be edited from a browser session"));
    }
    let b = body(&bytes)?;
    let res = {
        let _guard = app.config_lock.lock().unwrap();
        seimei_core::config::apply_update(&app.config_path, &b)
    };
    match res {
        Ok(saved) => {
            if saved.changed.iter().any(|k| k == "theme" || k.starts_with("theme.")) {
                app.reload_theme(saved.theme);
            }
            let mut resp = saved.view;
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("restart_required".into(), json!(saved.restart_required));
                obj.insert("changed".into(), json!(saved.changed));
            }
            Ok(ok(resp))
        }
        Err(errors) => {
            let msg = errors.join("; ");
            Err(json_status(StatusCode::BAD_REQUEST, json!({"ok": false, "error": msg, "errors": errors})))
        }
    }
}

/// The Material You seed the phone app last sent from its wallpaper; {} before any did.
async fn theme_get(State(app): Shared) -> Response {
    ok(read_json(&app.theme).filter(Value::is_object).unwrap_or(json!({})))
}

async fn theme_set(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let seed = as_text(&b["seed"]).to_lowercase();
    if seed.len() != 7 || !seed.starts_with('#') || !seed[1..].bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(json_status(StatusCode::BAD_REQUEST, json!({"error": "seed is #rrggbb"})));
    }
    let from = match app.auth.as_ref().and_then(|a| a.device_of(&headers)) {
        Some(d) => auth(&app).device(&d).map(|d| json!(d.name)).unwrap_or(Value::Null),
        None => json!("browser"),
    };
    let rec = json!({"seed": seed, "from": from, "at": now()});
    if read_json(&app.theme).and_then(|t| t["seed"].as_str().map(String::from)).as_deref() != Some(seed.as_str()) {
        if let Err(e) = write_json(&app.theme, &rec) {
            let error = format!("Couldn't save the theme: {e}");
            return Err(json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": error})));
        }
        let mut ev = rec.clone();
        ev["type"] = json!("theme");
        app.events.flash(ev);
    }
    Ok(ok(rec))
}

async fn tasks_view(State(app): Shared) -> Response {
    ok(app.board.lock().unwrap().snapshot())
}

/// Done tasks older than a day, newest first; q searches id, title, project and owner.
async fn tasks_archive(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let board = app.board.lock().unwrap();
    let limit = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(500);
    ok(json!({"tasks": board.archived(q.get("q").map_or("", String::as_str), limit)}))
}

/// The user ticks one of their own items off (or back on).
async fn task_tick(State(app): Shared, UrlPath(tid): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let done = b["done"].as_bool().unwrap_or(false);
    Ok(match app.board.lock().unwrap().tick(&tid, done) {
        Ok(t) => {
            let did = if done { "ticked off" } else { "reopened" };
            let line = format!("the user {did} their task {} {} ({}) on the board", t.id, t.title, t.project);
            let owner = app.threads.find_by_project(&t.project).map(|th| th.id.clone());
            app.pool.notify_for(owner.as_deref(), &line, false, Some(&format!("tick:{}", t.id)));
            ok(json!({"ok": true, "task": t}))
        }
        Err(tasks::Error::NotFound(_)) => text(StatusCode::NOT_FOUND, "no such task"),
        Err(e) => json_status(StatusCode::FORBIDDEN, json!({"error": e.to_string()})),
    })
}

async fn app_info(State(app): Shared) -> Response {
    let apk = app.app_dir.join("seimei.apk");
    let Some(Value::Object(mut meta)) = read_json(&app.app_dir.join("app.json")) else {
        return ok(json!({"available": false}));
    };
    let Ok(size) = std::fs::metadata(&apk).map(|m| m.len()) else {
        return ok(json!({"available": false}));
    };
    let mut out = serde_json::Map::from_iter([("available".to_string(), json!(true))]);
    out.append(&mut meta);
    out.insert("size".into(), json!(size));
    ok(Value::Object(out))
}

async fn apk(State(app): Shared) -> Response {
    match stream_file(&app.app_dir.join("seimei.apk")).await {
        Some((body, size)) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.android.package-archive")),
                (header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"seimei.apk\"")),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                (header::CONTENT_LENGTH, HeaderValue::from(size)),
            ],
            body,
        )
            .into_response(),
        None => not_found().await,
    }
}

async fn history(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let before = match q.get("before").map(|b| b.parse::<i64>()) {
        None => None,
        Some(Ok(b)) => Some(b),
        Some(Err(_)) => return bad_request(),
    };
    let Ok(limit) = q.get("limit").map(|l| l.parse::<i64>()).unwrap_or(Ok(200)) else {
        return bad_request();
    };
    let limit = limit.clamp(0, 1000) as usize;
    let ev = app.events.clone();
    let (events, last) =
        tokio::task::spawn_blocking(move || ev.before_with_last(before, limit)).await.unwrap_or_default();
    let events: Vec<Cow<Value>> = events.iter().map(|e| app.sized(e)).collect();
    let mut buf = Vec::with_capacity(events.len() * 256 + 1024);
    buf.extend_from_slice(b"{\"events\":[");
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            buf.push(b',');
        }
        let _ = serde_json::to_writer(&mut buf, e.as_ref());
    }
    buf.extend_from_slice(b"],\"last\":");
    let _ = serde_json::to_writer(&mut buf, &last);
    buf.extend_from_slice(b",\"state\":");
    let _ = serde_json::to_writer(&mut buf, &app.state());
    buf.extend_from_slice(b",\"workers\":");
    let _ = serde_json::to_writer(&mut buf, &app.pool.listing()["list"]);
    buf.extend_from_slice(b",\"threads\":");
    let _ = serde_json::to_writer(&mut buf, &app.threads.listing());
    // The swarms ride the history bootstrap too, so a phone that restarts shows them without waiting
    // for the stream's first snapshot or a mutation.
    buf.extend_from_slice(b",\"swarms\":");
    let _ = serde_json::to_writer(&mut buf, &app.swarms.snapshot(&app.pool)["list"]);
    buf.extend_from_slice(b",\"name\":");
    let _ = serde_json::to_writer(&mut buf, &app.brand);
    buf.extend_from_slice(b",\"commands\":");
    let _ = serde_json::to_writer(&mut buf, &commands::list_json_at(Some(&app.dispatcher.config().cwd)));
    buf.extend_from_slice(b",\"build_commit\":");
    let _ = serde_json::to_writer(&mut buf, seimei_core::build::BUILD_COMMIT);
    buf.extend_from_slice(b",\"client_protocol\":");
    let _ = serde_json::to_writer(&mut buf, &seimei_core::build::CLIENT_PROTOCOL);
    buf.extend_from_slice(b",\"harnesses\":");
    let _ = serde_json::to_writer(&mut buf, &app.pool.harnesses());
    if let Some(theme) = app.web.read().unwrap().theme_config.api_json() {
        buf.extend_from_slice(b",\"theme\":");
        let _ = serde_json::to_writer(&mut buf, &theme);
    }
    buf.push(b'}');
    ok_json_bytes(buf)
}

/// Hits per search page.
const HITS: usize = 50;

/// History search (docs/architecture.md): the chat, the side threads and the shikigami, newest first, paged by `before` (a time).
async fn search(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let before = match q.get("before").filter(|b| !b.is_empty()).map(|b| b.parse::<f64>()) {
        None => None,
        Some(Ok(b)) if b.is_finite() => Some(b),
        Some(_) => return Err(bad_request()),
    };
    let query = q.get("q").cloned().unwrap_or_default();
    Ok(blocking_json(move || {
        use seimei_core::search::{LogSource, search_logs};
        let threads = app.threads.list();
        let workers = app.pool.all();
        let mut sources = Vec::with_capacity(1 + threads.len() + workers.len());
        let chat_hint =
            app.events.before(None, 1).last().and_then(|e| e["t"].as_f64()).filter(|&t| t.is_finite() && t > 0.0);
        sources.push(LogSource {
            kind: "chat",
            id: String::new(),
            name: String::new(),
            log: &app.events,
            newest_hint: chat_hint,
        });
        for t in &threads {
            let m = t.meta();
            let t_hint = t.last_t().max(m.updated);
            let newest_hint = (!t.dispatcher.busy() && t_hint > 0.0).then_some(t_hint);
            sources.push(LogSource { kind: "thread", id: t.id.clone(), name: m.name, log: &t.log, newest_hint });
        }
        for w in &workers {
            let rec = w.rec();
            let active = seimei_core::workers::ACTIVE.contains(&rec.state.as_str()) || rec.state == "starting";
            let newest_hint = (!active && rec.updated > 0.0).then_some(rec.updated);
            sources.push(LogSource { kind: "worker", id: w.id.clone(), name: rec.name, log: &w.log, newest_hint });
        }
        let (hits, more) = search_logs(&sources, &query, before, HITS);
        json!({"hits": hits, "more": more})
    })
    .await)
}

/// A request another site started, by its Sec-Fetch-Site. The app sends none.
fn other_site(headers: &HeaderMap) -> bool {
    let site = headers.get("sec-fetch-site").map(|v| v.to_str().unwrap_or(""));
    site.is_some_and(|s| s != "same-origin" && s != "none")
}

/// Data export (docs/security.md): the history and lists as gzipped JSON Lines, secrets hidden, streamed as it is written.
/// The chat notes which device took it.
async fn export(State(app): Shared, method: Method, headers: HeaderMap) -> Response {
    // A GET that writes to the chat: no other site may start it.
    if other_site(&headers) {
        return json_status(
            StatusCode::FORBIDDEN,
            json!({"error": format!("An export starts on {}'s own page", app.brand)}),
        );
    }
    let name = format!(
        "{}-export-{}.jsonl.gz",
        seimei_core::brand::slug(&app.brand),
        seimei_core::util::local_time(now(), "%Y-%m-%d")
    );
    let head = [
        (header::CONTENT_TYPE, "application/gzip".to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        (header::CACHE_CONTROL, "no-store".to_string()),
    ];
    if method == Method::HEAD {
        return head.into_response();
    }
    let state = app.pool.state().to_path_buf();
    let mut secrets = match seimei_core::export::secrets_here(&state) {
        Ok(s) => s,
        Err(e) => return json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e})),
    };
    secrets.extend(app.pool.plugins.tokens());
    let deny = app.pool.denied();
    let text = match requester(&app, &headers) {
        Some(who) => format!("Your data was exported from {who}."),
        None => "Your data was exported.".into(),
    };
    let _ = app.events.add(json!({"type": "system", "level": "warn", "text": text}));
    let (tx, rx) = mpsc::channel::<std::io::Result<Bytes>>(16);
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let chunks = std::io::BufWriter::with_capacity(1 << 16, Chunks(tx.clone()));
        let mut gz = flate2::write::GzEncoder::new(chunks, flate2::Compression::default());
        let done = seimei_core::export::write(&state, &deny, &secrets, &mut gz).and_then(|_| gz.finish()?.flush());
        // A failure ends the download with an error, so the file is not taken for whole.
        if let Err(e) = done {
            let _ = tx.blocking_send(Err(e));
        }
        seimei_core::util::trim_heap();
    });
    (head, Body::from_stream(ReceiverStream::new(rx))).into_response()
}

/// What the export writes, handed to the response a chunk at a time.
struct Chunks(mpsc::Sender<std::io::Result<Bytes>>);

impl std::io::Write for Chunks {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let gone = |_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the download stopped");
        self.0.blocking_send(Ok(Bytes::copy_from_slice(buf))).map_err(gone)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Who a request comes from, for a note in the chat: a paired phone by name, or a browser; None with no login.
fn requester(app: &App, headers: &HeaderMap) -> Option<String> {
    let s = app.auth.as_ref()?.current(headers)?;
    let Some(id) = s.device else { return Some(browser(&s.agent).unwrap_or_else(|| "a browser".into())) };
    let named = auth(app).devices().into_iter().find(|d| d["id"] == json!(id));
    Some(format!("the phone {}", named.and_then(|d| d["name"].as_str().map(String::from)).unwrap_or(id)))
}

/// A browser's name and system from its user agent: "Firefox on Linux".
fn browser(ua: &str) -> Option<String> {
    let pick = |list: &[(&str, &'static str)]| list.iter().find(|(m, _)| ua.contains(m)).map(|(_, n)| *n);
    let name = pick(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let os = pick(&[
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iPadOS"),
        ("Windows", "Windows"),
        ("Mac OS", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    match (name, os) {
        (Some(n), Some(o)) => Some(format!("{n} on {o}")),
        (Some(n), None) => Some(n.into()),
        (None, Some(o)) => Some(format!("a browser on {o}")),
        (None, None) => None,
    }
}

fn sse(ev: &Value) -> Bytes {
    let mut buf = Vec::with_capacity(256);
    if let Some(i) = ev.get("id") {
        buf.extend_from_slice(b"id: ");
        let _ = serde_json::to_writer(&mut buf, i);
        buf.push(b'\n');
    }
    buf.extend_from_slice(b"data: ");
    let _ = serde_json::to_writer(&mut buf, ev);
    buf.extend_from_slice(b"\n\n");
    Bytes::from(buf)
}

/// Stable presence key for a connected client: paired device or cookie session with auth, or a synthetic desktop/client key without auth.
fn presence_client(app: &App, headers: &HeaderMap) -> Option<String> {
    match &app.auth {
        Some(a) => a.client_of(headers),
        None => Some(if seimei_core::push::is_pc_client(headers) { "anon:pc".into() } else { "anon:client".into() }),
    }
}

async fn stream(State(app): Shared, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let last: i64 = headers
        .get("last-event-id")
        .and_then(|h| h.to_str().ok())
        .map(String::from)
        .or_else(|| q.get("after").cloned())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let (mut frames, guard) = app.sse.subscribe();
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(64);
    // A phone, desktop app, or browser with its stream open has the app on screen, so it gets no pushes meanwhile.
    let device = presence_client(&app, &headers);
    let alive = tx.clone();
    let opened = app.push.opened(device.as_deref(), Box::new(move || !alive.is_closed()));
    tokio::spawn(async move {
        let _guard = guard;
        stream_events(&app, &headers, &mut frames, &tx, last).await;
        app.push.closed(device.as_deref(), opened);
    });
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(ReceiverStream::new(rx)),
    )
        .into_response()
}

/// Maximum missed events replayed on a single SSE connection (matching `/api/history`), preventing full-log OOM.
const STREAM_REPLAY_CAP: usize = 1000;
/// Maximum time an SSE send waits on a stalled TCP reader before closing the stream and re-enabling pushes.
const STREAM_SEND_TIMEOUT: Duration = Duration::from_secs(30);

async fn send_sse(
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    shut: &mut tokio::sync::watch::Receiver<bool>,
    b: Bytes,
) -> bool {
    if *shut.borrow() {
        return false;
    }
    match tx.try_send(Ok(b)) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(Ok(b))) => {
            tokio::select! {
                _ = wait_shutdown(shut) => false,
                r = tokio::time::timeout(STREAM_SEND_TIMEOUT, tx.send(Ok(b))) => matches!(r, Ok(Ok(()))),
            }
        }
        Err(_) => false,
    }
}

async fn stream_events(
    app: &App,
    headers: &HeaderMap,
    frames: &mut mpsc::Receiver<SseFrame>,
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    mut last: i64,
) {
    let mut shut = app.shutdown_rx();
    let ev = app.events.clone();
    let (missed, reset, head_last) = tokio::task::spawn_blocking(move || ev.after_bounded(last, STREAM_REPLAY_CAP))
        .await
        .unwrap_or_else(|_| (vec![], false, last));
    if reset {
        // Reset browser Last-Event-ID and tell clients to clear their timeline before replaying the bounded tail.
        if !send_sse(tx, &mut shut, Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n")).await {
            return;
        }
        last = 0;
    }
    for ev in missed {
        if !send_sse(tx, &mut shut, frame_event(&app.files, &ev)).await {
            return;
        }
        last = ev["id"].as_i64().unwrap_or(last);
    }
    if reset && last == 0 {
        last = head_last;
    }
    let snaps = [
        app.dispatcher.state(),
        app.pool.listing(),
        app.threads.listing(),
        app.usage.snapshot(),
        app.watcher.snapshot(),
        app.swarms.snapshot(&app.pool),
    ];
    for snap in snaps {
        if !send_sse(tx, &mut shut, sse(&snap)).await {
            return;
        }
    }
    let mut checked = Instant::now();
    let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
    loop {
        // Re-check the login on a clock, not only when quiet: a busy turn must not outlive an unpaired phone.
        if let Some(a) = &app.auth
            && checked.elapsed() > HEARTBEAT
        {
            if !a.session(headers) {
                break;
            }
            checked = Instant::now();
        }
        let chunk = tokio::select! {
            _ = wait_shutdown(&mut shut) => break,
            _ = beat.tick() => {
                // A data event, not a comment, so the page can tell a silent dead link from a quiet one.
                Bytes::from_static(b"data: {\"type\":\"ping\"}\n\n")
            }
            got = frames.recv() => match got {
                None => break,
                Some(frame) => {
                    if let Some(id) = frame.id {
                        if id <= last {
                            continue;
                        }
                        last = id;
                    }
                    frame.bytes
                }
            },
        };
        if !send_sse(tx, &mut shut, chunk).await {
            break;
        }
    }
}

/// The paired phone a request comes from; only the phone app registers for notifications.
fn this_phone(app: &App, headers: &HeaderMap) -> Result<String, Response> {
    app.auth
        .as_ref()
        .and_then(|a| a.device_of(headers))
        .ok_or_else(|| text(StatusCode::FORBIDDEN, "only the phone app registers for notifications"))
}

/// What the app needs to register (the VAPID key) and how this phone is reached now.
async fn push_info(State(app): Shared, headers: HeaderMap) -> ApiResult {
    let dev = this_phone(&app, &headers)?;
    let rec = auth(&app).device(&dev).and_then(|d| d.push);
    Ok(ok(json!({"vapid": app.push.webpush.public(), "way": rec.as_ref().map(Push::way),
                 "sending": rec.as_ref().is_some_and(|r| app.push.can_send(r))})))
}

/// The app registers after each login: {"token"} from Firebase, {"apns": hex, "sandbox"} from the iPhone, {"up": {endpoint, p256dh, auth}} from a UnifiedPush app, or {"ws": true} for the background connection (the answer carries its secret).
/// Nothing turns them off.
async fn push_token(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let dev = this_phone(&app, &headers)?;
    let b = body(&bytes)?;
    let mut out = json!({"ok": true});
    let rec = if let Some(up) = b.get("up").filter(|u| u.is_object()) {
        let field = |k: &str, n: usize| json!(seimei_core::util::cut(up[k].as_str().unwrap_or(""), n));
        let rec = json!({"up": field("endpoint", 2048), "p256dh": field("p256dh", 200), "auth": field("auth", 100)});
        if !app.push.webpush.valid_endpoint(rec["up"].as_str().unwrap()) || rec["p256dh"] == "" || rec["auth"] == "" {
            return Err(text(StatusCode::BAD_REQUEST, "not a push endpoint"));
        }
        Some(rec)
    } else if let Some(token) = b.get("apns") {
        let token = token.as_str().unwrap_or("").to_lowercase();
        if !(16..=200).contains(&token.len()) || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(text(StatusCode::BAD_REQUEST, "not an APNs device token"));
        }
        Some(json!({"apns": token, "sandbox": flag(&b["sandbox"])}))
    } else if b.get("ws").is_some_and(|w| w.as_bool() == Some(true) || w.as_i64().is_some_and(|n| n != 0)) {
        let secret = seimei_core::util::token_urlsafe(32);
        out["ws"] = json!(secret);
        Some(json!({"ws": push_mod::secret_hash(&secret)}))
    } else {
        Some(json!(seimei_core::util::cut(&as_text(&b["token"]), 4096))).filter(|t| t != "")
    };
    if !rec.as_ref().is_some_and(|r| r.get("ws").is_some()) {
        app.push.stream.drop_device(&dev);
    }
    auth(&app).set_push(&dev, rec.clone());
    out["sending"] = json!(rec.as_ref().is_some_and(|r| app.push.can_send(r)));
    Ok(ok(out))
}

async fn push_test(State(app): Shared, headers: HeaderMap) -> ApiResult {
    let dev = this_phone(&app, &headers)?;
    if auth(&app).device(&dev).and_then(|d| d.push).is_none() && !app.push.ntfy.ready() {
        return Err(text(StatusCode::CONFLICT, "this phone has no notifications registered"));
    }
    app.push.test(&dev);
    Ok(ok(json!({"ok": true})))
}

/// What the page needs to subscribe this browser (the VAPID key), and whether it is subscribed.
async fn web_push_info(State(app): Shared, headers: HeaderMap) -> Response {
    let Some(id) = auth(&app).browser_of(&headers) else {
        return text(StatusCode::FORBIDDEN, "the phone app has its own notifications");
    };
    let on = auth(&app).push_devices().iter().any(|d| d["id"] == id.as_str());
    ok(json!({"vapid": app.push.webpush.public(), "on": on}))
}

/// The page subscribes this browser with its Push API subscription ({endpoint, keys: {p256dh, auth}}), and a test notification follows; {"off": true} stops it.
/// It ends with the browser's session.
async fn web_push_set(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let Some(id) = auth(&app).browser_of(&headers) else {
        return Err(text(StatusCode::FORBIDDEN, "the phone app has its own notifications"));
    };
    let b = body(&bytes)?;
    if flag(&b["off"]) {
        auth(&app).set_browser_push(&id, None);
        return Ok(ok(json!({"on": false})));
    }
    let field = |v: &Value, n: usize| json!(seimei_core::util::cut(v.as_str().unwrap_or(""), n));
    let rec = json!({"up": field(&b["endpoint"], 2048), "p256dh": field(&b["keys"]["p256dh"], 200),
                     "auth": field(&b["keys"]["auth"], 100)});
    if !app.push.webpush.valid_endpoint(rec["up"].as_str().unwrap()) || rec["p256dh"] == "" || rec["auth"] == "" {
        return Err(text(StatusCode::BAD_REQUEST, "not a push subscription"));
    }
    auth(&app).set_browser_push(&id, Some(rec));
    app.push.test(&id);
    Ok(ok(json!({"on": true})))
}

/// GET /api/push/ws with "Authorization: Push <device> <secret>": the secret only opens this stream.
async fn push_ws(
    State(app): Shared,
    headers: HeaderMap,
    ws: Result<axum::extract::WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    let authz = headers.get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()).unwrap_or("");
    let Some(dev) = app.push.stream_device(authz) else {
        return text(StatusCode::UNAUTHORIZED, "not a push stream");
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };
    ws.on_upgrade(move |mut sock| async move {
        use axum::extract::ws::Message;
        let (id, mut rx) = app.push.stream.connect(&dev);
        let mut shut = app.shutdown_rx();
        let mut beat = tokio::time::interval(Duration::from_secs(45));
        beat.tick().await;
        loop {
            tokio::select! {
                _ = wait_shutdown(&mut shut) => {
                    let _ = sock.send(Message::Close(None)).await;
                    break;
                }
                msg = rx.recv() => match msg {
                    Some(text) => if sock.send(Message::Text(text.into())).await.is_err() { break },
                    // Dropped (unpaired, or the phone switched ways): close it.
                    None => {
                        let _ = sock.send(Message::Close(None)).await;
                        break;
                    }
                },
                incoming = sock.recv() => match incoming {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                _ = beat.tick() => if sock.send(Message::Ping(Bytes::new())).await.is_err() { break },
            }
        }
        app.push.stream.disconnect(&dev, id);
    })
}

/// The app tells which view it shows (chat, thread:<id>, another tab, an agent's page): replies skip only the matching view.
async fn presence(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let view = seimei_core::util::chars(&as_text(&b["view"]), 80);
    let focused = b.get("focused").and_then(Value::as_bool);
    let dev = presence_client(&app, &headers);
    if !view.is_empty() {
        app.push.shows(dev.as_deref(), &view);
    }
    if let Some(focused) = focused {
        app.push.set_focused(dev.as_deref(), focused);
    }
    Ok(ok(json!({"ok": true})))
}

/// An image: ?w=thumb for the chat-sized one, ?w=grid for a 384px gallery thumbnail, ?download=1 for the original as a download.
async fn file(
    State(app): Shared,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let variant = q.get("w").map(String::as_str);
    let is_thumb = matches!(variant, Some("thumb" | "grid"));
    let files = app.files.clone();
    let n = name.clone();
    let path = match variant {
        Some("thumb") => tokio::task::spawn_blocking(move || files.thumb(&n)).await.ok().flatten(),
        Some("grid") => tokio::task::spawn_blocking(move || files.grid_thumb(&n)).await.ok().flatten(),
        _ => app.files.path(&name),
    };
    let Some(path) = path else { return not_found().await };
    let Some((body, size)) = stream_file(&path).await else { return not_found().await };
    let name_s = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut r = (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime(&name_s))),
            (header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable")),
            (header::CONTENT_LENGTH, HeaderValue::from(size)),
        ],
        body,
    )
        .into_response();
    if q.get("download").is_some_and(|d| !d.is_empty()) && !is_thumb {
        let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let slug = seimei_core::brand::slug(&app.brand);
        let v = format!("attachment; filename=\"{slug}-{}{ext}\"", seimei_core::util::cut(&name, 8));
        r.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&v).unwrap());
    }
    r
}

/// Interactive HTML/SVG artifact served under a strict sandbox CSP so it cannot touch the app origin or network.
async fn artifact(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some((path, kind)) = app.artifacts.load(&id) else { return not_found().await };
    let Some((body, size)) = stream_file(&path).await else { return not_found().await };
    let mut r = (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(Artifacts::media_type(kind))),
            (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(SANDBOX_CSP)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            (header::CACHE_CONTROL, HeaderValue::from_static("private, no-store")),
            (header::CONTENT_LENGTH, HeaderValue::from(size)),
        ],
        body,
    )
        .into_response();
    if q.get("download").is_some_and(|d| !d.is_empty()) {
        let base = q
            .get("name")
            .map(|n| safe_disposition_name(n))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("artifact-{}", seimei_core::util::cut(&id, 8)));
        let ext = format!(".{kind}");
        let fname = if base.to_ascii_lowercase().ends_with(&ext) { base } else { format!("{base}{ext}") };
        r.headers_mut().insert(header::CONTENT_DISPOSITION, attachment_disposition(&fname));
    }
    r
}

const LOCAL_TEXT_CAP: usize = 512 * 1024;
const LOCAL_RAW_CAP: u64 = 50 * 1024 * 1024;

fn local_image_mime(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn safe_disposition_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\' && *c != '/').collect();
    if clean.is_empty() { "file".into() } else { clean }
}

/// Content-Disposition attachment header with RFC 5987 fallback so non-ASCII filenames never drop attachment.
fn attachment_disposition(name: &str) -> HeaderValue {
    let clean = safe_disposition_name(name);
    let disp = if clean.is_ascii() {
        format!("attachment; filename=\"{clean}\"")
    } else {
        let ascii: String = clean.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
        let encoded = percent_encoding::utf8_percent_encode(&clean, percent_encoding::NON_ALPHANUMERIC);
        format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
    };
    HeaderValue::from_str(&disp).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// Authenticated read-only access to a host file from a `file://` link: JSON metadata/text preview, or raw bytes (`?raw=1`).
async fn local_file(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let raw_path = q.get("path").map(String::as_str).unwrap_or("").trim();
    if raw_path.is_empty() {
        return text(StatusCode::BAD_REQUEST, "missing path");
    }
    let expanded = PathBuf::from(seimei_core::paths::expand(raw_path));
    if !expanded.is_absolute() {
        return text(StatusCode::BAD_REQUEST, "path must be absolute");
    }
    let mut denied = app.pool.denied();
    denied.push(app.config_path.display().to_string());
    denied.push(app.config_path.with_extension("toml.bak").display().to_string());
    if seimei_core::permissions::path_denied(&expanded, &denied) {
        return text(StatusCode::FORBIDDEN, "path is denied");
    }
    let Ok(meta) = tokio::fs::metadata(&expanded).await else { return not_found().await };
    if !meta.is_file() {
        return text(StatusCode::BAD_REQUEST, "not a regular file");
    }
    // Fail closed if canonicalize fails rather than serving an unresolved path.
    let Ok(canon) = tokio::fs::canonicalize(&expanded).await else { return not_found().await };
    if seimei_core::permissions::path_denied(&canon, &denied) {
        return text(StatusCode::FORBIDDEN, "path is denied");
    }
    let name = canon.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let size = meta.len();
    let img_mime = local_image_mime(&name);
    let want_raw = q.get("raw").is_some_and(|v| !v.is_empty());
    let want_dl = q.get("download").is_some_and(|v| !v.is_empty());
    if want_raw || want_dl {
        if size > LOCAL_RAW_CAP {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "file is larger than 50 MB");
        }
        let Some((body, len)) = stream_file(&canon).await else { return not_found().await };
        let ctype = if want_dl { "application/octet-stream" } else { img_mime.unwrap_or("application/octet-stream") };
        let mut r = (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(ctype)),
                (header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache")),
                (header::CONTENT_LENGTH, HeaderValue::from(len)),
            ],
            body,
        )
            .into_response();
        if want_dl || img_mime.is_none() {
            r.headers_mut().insert(header::CONTENT_DISPOSITION, attachment_disposition(&name));
        }
        return r;
    }
    let path_s = canon.display().to_string();
    if img_mime.is_some() {
        return ok(json!({"kind": "image", "name": name, "path": path_s, "size": size}));
    }
    let read_res = tokio::task::spawn_blocking(move || -> std::io::Result<(Vec<u8>, bool)> {
        use std::io::Read;
        let f = std::fs::File::open(&canon)?;
        let mut buf = Vec::with_capacity((size as usize).min(LOCAL_TEXT_CAP + 1));
        f.take((LOCAL_TEXT_CAP + 1) as u64).read_to_end(&mut buf)?;
        let truncated = buf.len() > LOCAL_TEXT_CAP;
        if truncated {
            buf.truncate(LOCAL_TEXT_CAP);
        }
        Ok((buf, truncated))
    })
    .await;
    let Ok(Ok((buf, truncated))) = read_res else { return not_found().await };
    let probe = &buf[..buf.len().min(8192)];
    if probe.contains(&0) {
        return ok(json!({"kind": "file", "name": name, "path": path_s, "size": size}));
    }
    let body = match std::str::from_utf8(&buf) {
        Ok(s) => s.to_string(),
        Err(e) if truncated && e.error_len().is_none() => {
            std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or("").to_string()
        }
        Err(_) => return ok(json!({"kind": "file", "name": name, "path": path_s, "size": size})),
    };
    let lines: Vec<&str> = body.lines().collect();
    ok(json!({"kind": "text", "name": name, "path": path_s, "size": size, "lines": lines, "truncated": truncated}))
}

async fn upload(State(app): Shared, Query(q): Query<HashMap<String, String>>, req: Request) -> Response {
    use futures_util::StreamExt;
    let name = q.get("name").cloned().unwrap_or("file".into());
    enum WriteMsg {
        Chunk(Bytes),
        Abort,
    }
    let (tx, mut rx) = mpsc::channel::<WriteMsg>(8);
    let uploads = app.uploads.clone();
    let writer_name = name.clone();
    let writer = tokio::task::spawn_blocking(move || -> Result<String, u8> {
        let Ok(mut inc) = uploads.receive(&writer_name) else { return Err(0) };
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                WriteMsg::Chunk(chunk) => {
                    if inc.write(&chunk).is_err() {
                        return Err(1);
                    }
                }
                WriteMsg::Abort => return Err(2),
            }
        }
        Ok(inc.finish())
    });
    let mut body = req.into_body().into_data_stream();
    let too_large = json!({"error": format!("files are limited to {} MB", seimei_core::uploads::MAX_BYTES >> 20)});
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            let _ = tx.send(WriteMsg::Abort).await;
            drop(tx);
            let _ = writer.await;
            return bad_request();
        };
        if tx.send(WriteMsg::Chunk(chunk)).await.is_err() {
            break;
        }
    }
    drop(tx);
    let id = match writer.await {
        Ok(Ok(id)) => id,
        Ok(Err(1)) => return json_status(StatusCode::PAYLOAD_TOO_LARGE, too_large),
        Ok(Err(2)) => return bad_request(),
        _ => return text(StatusCode::INTERNAL_SERVER_ERROR, "could not store the file"),
    };
    let uploads = app.uploads.clone();
    let id_c = id.clone();
    let info = tokio::task::spawn_blocking(move || {
        let _ = uploads.prepare_media(&id_c);
        uploads.info(&id_c)
    })
    .await
    .ok()
    .flatten();
    match info {
        Some(i) => ok(json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]})),
        None => text(StatusCode::INTERNAL_SERVER_ERROR, "could not store the file"),
    }
}

async fn uploaded(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let Some(path) = app.uploads.path(&id) else { return not_found().await };
    let Ok(meta) = tokio::fs::metadata(&path).await else { return not_found().await };
    let size = meta.len();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let audio_ct = audio_mime(&name);
    let want_dl = q.get("download").is_some_and(|d| !d.is_empty());
    let encoded = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC);
    // Audio uploads stream inline unless ?download=1; all other uploads stay untrusted downloads.
    let (ctype, disp_kind, cache) = match (audio_ct, want_dl) {
        (Some(ct), false) => (ct, "inline", "private, max-age=3600"),
        (Some(ct), true) => (ct, "attachment", "private, no-store"),
        (None, _) => ("application/octet-stream", "attachment", "private, no-store"),
    };
    let disp = format!("{disp_kind}; filename*=UTF-8''{encoded}");
    let disp_hv = HeaderValue::from_str(&disp).unwrap_or_else(|_| HeaderValue::from_static(disp_kind));
    let range =
        headers.get(header::RANGE).and_then(|v| v.to_str().ok()).map_or(ByteRange::Full, |r| parse_byte_range(r, size));

    match range {
        ByteRange::Unsatisfiable => {
            let mut r = (StatusCode::RANGE_NOT_SATISFIABLE, Body::empty()).into_response();
            let h = r.headers_mut();
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(hv) = HeaderValue::from_str(&format!("bytes */{size}")) {
                h.insert(header::CONTENT_RANGE, hv);
            }
            r
        }
        ByteRange::Partial(start, end) => {
            let len = end - start + 1;
            let body = if method == Method::HEAD {
                Body::empty()
            } else {
                let Some(b) = stream_file_range(&path, start, len).await else { return not_found().await };
                b
            };
            let mut r = (StatusCode::PARTIAL_CONTENT, body).into_response();
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
            if let Ok(hv) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
                h.insert(header::CONTENT_RANGE, hv);
            }
            h.insert(header::CONTENT_DISPOSITION, disp_hv);
            r
        }
        ByteRange::Full => {
            let body = if method == Method::HEAD {
                Body::empty()
            } else {
                let Some((b, _)) = stream_file(&path).await else { return not_found().await };
                b
            };
            (
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(ctype)),
                    (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
                    (header::ACCEPT_RANGES, HeaderValue::from_static("bytes")),
                    (header::CONTENT_LENGTH, HeaderValue::from(size)),
                    (header::CONTENT_DISPOSITION, disp_hv),
                ],
                body,
            )
                .into_response()
        }
    }
}

async fn usage_view(State(app): Shared) -> Response {
    app.usage.nudge();
    let resp = ok(app.usage.snapshot());
    seimei_core::util::trim_heap();
    resp
}

/// Today and weekly sessions per harness, seimei's and the user's own: kept off /api/usage, since it reads transcripts.
async fn usage_today(State(app): Shared) -> Response {
    blocking_json(move || {
        let own = app.pool.own_sessions();
        let mut meta = app.pool.session_meta(&app.worker_events);
        for (sid, m) in app.threads.session_meta() {
            meta.entry(sid).or_insert(m);
        }
        if let Some(sid) = app.dispatcher.session_id() {
            let ds = app.dispatcher.state();
            let busy = ds["busy"] == true;
            meta.entry(sid).or_insert_with(|| seimei_core::usage::SessionMeta {
                state: if busy { "working".into() } else { "idle".into() },
                model: ds["model"].as_str().unwrap_or("").to_string(),
                effort: ds["effort"].as_str().unwrap_or("").to_string(),
                cwd: ds["cwd"].as_str().unwrap_or("").to_string(),
                ..seimei_core::usage::SessionMeta::default()
            });
        }
        app.usage.today_enriched(
            &app.cost,
            &seimei_core::agy::default_root(),
            &seimei_core::usage_cache::default_codex_root(),
            &own,
            &meta,
        )
    })
    .await
}

async fn cost_view(State(app): Shared) -> Response {
    blocking_json(move || {
        let own = app.pool.own_sessions();
        app.usage.cost_all(
            &app.cost,
            &seimei_core::agy::default_root(),
            &seimei_core::usage_cache::default_codex_root(),
            &own,
        )
    })
    .await
}

async fn metrics_view(State(app): Shared) -> Response {
    blocking_json(move || json!({"workers": app.metrics(None)})).await
}

/// One shikigami's run so far, for the details sheet: kept off the page's own load, since pricing takes a while.
async fn worker_metrics(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let _ = worker_of(&app, &id)?;
    Ok(blocking_json(move || json!({"metrics": app.metrics(Some(&id)).into_iter().next()})).await)
}

async fn audit(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let limit = q.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(200).clamp(1, 1000);
    let path = app.audit.clone();
    blocking_json(move || json!({"calls": seimei_core::audit::tail(&path, limit)})).await
}

async fn workers_all(State(app): Shared) -> Response {
    let rows: Vec<Value> = app
        .pool
        .newest_first()
        .into_iter()
        .take(200)
        .map(|w| {
            let rec = w.rec();
            let mut row = app.pool.info(&rec);
            // The task too, trimmed: the Archived list searches it.
            row["task"] = json!(seimei_core::util::chars(&rec.task, 400));
            row
        })
        .collect();
    ok(json!({"workers": rows}))
}

/// Events a worker's page loads at most at once.
const PAGE: usize = 400;

fn page_log(log: &EventLog, before: Option<i64>, after: Option<i64>, limit: usize) -> (Vec<Event>, bool) {
    match (before, after) {
        (Some(b), _) => (log.before(Some(b), limit), false),
        (None, Some(a)) if a > 0 => {
            let (events, reset, _) = log.after_bounded(a, limit);
            (events, reset)
        }
        _ => (log.before(None, limit), true),
    }
}

/// Loads up to `limit` events from an EventLog, before `before` or incrementally after `after` when still in range.
pub(crate) async fn event_log_page(
    log: Arc<EventLog>,
    before: Option<i64>,
    after: Option<i64>,
    limit: usize,
) -> (Vec<Event>, bool) {
    tokio::task::spawn_blocking(move || page_log(&log, before, after, limit)).await.unwrap_or_else(|_| (vec![], true))
}

/// Loads up to `PAGE` events from a worker log, before `before` or incrementally after `after` when still in range.
pub(crate) async fn log_page(w: Arc<workers::Worker>, before: Option<i64>, after: Option<i64>) -> (Vec<Event>, bool) {
    tokio::task::spawn_blocking(move || page_log(&w.log, before, after, PAGE)).await.unwrap_or_else(|_| (vec![], true))
}

/// A shikigami's row and its log: the last PAGE events, those after ?after= (a page's cached copy), or those before ?before= (older scrollback).
/// When more than PAGE came since ?after=, only the last PAGE come, with "reset": the copy is too old to extend.
async fn worker_history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(w) = app.pool.get(&id) else { return text(StatusCode::NOT_FOUND, "404: Not Found") };
    let parse_id = |k: &str| {
        q.get(k).filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).and_then(|v| v.parse::<i64>().ok())
    };
    let (events, reset) = log_page(w.clone(), parse_id("before"), parse_id("after")).await;
    let rec = w.rec();
    let mut row = app.pool.info(&rec);
    row["task"] = json!(rec.task);
    let mut buf = Vec::with_capacity(events.len() * 256 + 512);
    buf.extend_from_slice(b"{\"worker\":");
    let _ = serde_json::to_writer(&mut buf, &row);
    buf.extend_from_slice(b",\"events\":[");
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            buf.push(b',');
        }
        let _ = serde_json::to_writer(&mut buf, &**e);
    }
    buf.extend_from_slice(if reset { b"],\"reset\":true}" } else { b"],\"reset\":false}" });
    ok_json_bytes(buf)
}

/// Photos and attached files per message.
const MAX_IMAGES: usize = 6;
const MAX_FILES: usize = 10;

/// Validates, decodes, and stores inline base64 images, appending animated GIF sidecar entries into `infos`.
pub(crate) async fn decode_images(
    app: &App,
    images: Vec<Value>,
    infos: &mut Vec<Value>,
) -> Result<(Vec<String>, Vec<(String, String)>), Response> {
    if images.len() > MAX_IMAGES {
        return Err(text(StatusCode::BAD_REQUEST, &format!("up to {MAX_IMAGES} images")));
    }
    let files = app.files.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<_, (bool, String)> {
        let mut images = images;
        // Every image is checked before any is stored, so a refused one leaves none behind.
        let mut decoded: Vec<(Vec<u8>, String)> = Vec::with_capacity(images.len());
        for img in &mut images {
            let Value::String(raw_b64) = img["data"].take() else {
                return Err((true, "an image is not base64".into()));
            };
            let Some(data) = seimei_core::util::b64_decode(&raw_b64) else {
                return Err((true, "an image is not base64".into()));
            };
            if data.len() > MAX_MODEL_BYTES {
                return Err((true, "an image is larger than 5 MB".into()));
            }
            if let Err(e) = Files::check(&data) {
                return Err((true, seimei_core::util::chars(&e, 200)));
            }
            decoded.push((data, raw_b64));
        }
        drop(images);
        let (mut names, mut saved, mut extra) = (vec![], vec![], vec![]);
        for (data, raw_b64) in decoded {
            let anim_gif = seimei_core::files::is_animated_gif(&data);
            match files.save(&data) {
                Ok((name, kind)) => {
                    names.push(name.clone());
                    if anim_gif {
                        let converted = files.video(&name).ok();
                        if let Some(mp4) = converted
                            && let Ok(meta) = std::fs::metadata(&mp4)
                        {
                            extra.push(json!({
                                "hidden": true,
                                "path": mp4.to_string_lossy(),
                                "size": meta.len(),
                                "kind": "video",
                                "model_note": "converted from animated GIF",
                            }));
                        } else {
                            saved.push((kind.to_string(), raw_b64));
                            if let Some(gif_path) = files.path(&name) {
                                extra.push(json!({
                                    "hidden": true,
                                    "path": gif_path.to_string_lossy(),
                                    "size": data.len() as u64,
                                    "kind": "image",
                                    "model_note": "animated GIF",
                                }));
                            }
                        }
                    } else {
                        saved.push((kind.to_string(), raw_b64));
                    }
                }
                Err(e) => return Err((false, seimei_core::util::chars(&e, 200))),
            }
        }
        Ok((names, saved, extra))
    })
    .await;
    match result {
        Ok(Ok((names, saved, extra))) => {
            infos.extend(extra);
            Ok((names, saved))
        }
        Ok(Err((bad, msg))) => {
            Err(text(if bad { StatusCode::BAD_REQUEST } else { StatusCode::INTERNAL_SERVER_ERROR }, &msg))
        }
        Err(_) => Err(text(StatusCode::INTERNAL_SERVER_ERROR, "image decode task failed")),
    }
}

async fn send(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    let mut b = body(&bytes)?;
    drop(bytes);
    let from_pc = seimei_core::push::is_pc_client(&headers);
    Ok(ok(send_message(&app, None, &mut b, from_pc).await?))
}

/// Shared send handler for Main (`thread = None`) and project threads (`thread = Some(t)`).
pub(crate) async fn send_message(
    app: &Arc<App>,
    thread: Option<&Arc<seimei_core::threads::ProjectThread>>,
    b: &mut Value,
    from_pc: bool,
) -> Result<Value, Response> {
    let said = as_text(&b["text"]).trim().to_string();
    let take_list = |b: &mut Value, k: &str| match b[k].take() {
        Value::Null => Some(vec![]),
        Value::Array(a) => Some(a),
        _ => None,
    };
    let (Some(images), Some(attached)) = (take_list(b, "images"), take_list(b, "files")) else {
        return Err(text(
            StatusCode::BAD_REQUEST,
            &format!("text, up to {MAX_IMAGES} images or up to {MAX_FILES} files"),
        ));
    };
    if (said.is_empty() && images.is_empty() && attached.is_empty())
        || images.len() > MAX_IMAGES
        || attached.len() > MAX_FILES
    {
        return Err(text(
            StatusCode::BAD_REQUEST,
            &format!("text, up to {MAX_IMAGES} images or up to {MAX_FILES} files"),
        ));
    }
    let id = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
    let ids: Vec<String> = attached.iter().map(id).collect();
    let uploads = app.uploads.clone();
    let infos: Option<Vec<Value>> =
        tokio::task::spawn_blocking(move || ids.iter().map(|i| uploads.model_info(i)).collect()).await.ok().flatten();
    let Some(mut infos) = infos else { return Err(text(StatusCode::BAD_REQUEST, "unknown file")) };
    let (names, saved) = decode_images(app, images, &mut infos).await?;
    let cid = Some(seimei_core::util::chars(&as_text(&b["cid"]), 40)).filter(|c| !c.is_empty());

    // Unarchive automatically if the user writes to an archived thread.
    if let Some(t) = thread
        && t.archived()
    {
        let patch = seimei_core::threads::UpdateThread {
            archived: Some(false),
            ..seimei_core::threads::UpdateThread::default()
        };
        let _ = app.threads.update(&t.id, patch).await;
    }

    let log = thread.map_or_else(|| &app.events, |t| &t.log);
    let disp = thread.map_or_else(|| &app.dispatcher, |t| &t.dispatcher);
    let tid = thread.map(|t| t.id.as_str());
    let touch = || {
        if let Some(id) = tid {
            app.threads.touch_activity(id);
        }
    };

    if names.is_empty()
        && infos.is_empty()
        && let Some((cmd_name, cmd_arg)) = commands::parse(&said)
    {
        let mut uev = json!({"type": "user", "text": said, "lane": "c"});
        if let Some(c) = cid.as_deref() {
            uev["cid"] = json!(c);
        }
        let user_ev = log.add(uev).map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
        let user_id = user_ev["id"].as_i64().unwrap_or(0);
        let reply_text = match thread {
            Some(t) => commands::run_thread(app, t, cmd_name, cmd_arg).await,
            None => commands::run(app, cmd_name, cmd_arg).await,
        };
        let reply_ev = log
            .add(json!({
                "type": "assistant",
                "text": reply_text,
                "lane": "c",
                "re": user_id,
                "command": cmd_name,
            }))
            .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
        touch();
        return Ok(json!({
            "ok": true,
            "mode": "command",
            "command": cmd_name,
            "id": user_id,
            "event": app.sized(&user_ev),
            "reply": app.sized(&reply_ev),
        }));
    }
    // A reply: the message of seimei's or the card (a report, a question, an approval) this one answers.
    let skill_cwd = match thread {
        Some(t) => PathBuf::from(t.cwd()),
        None => app.dispatcher.config().cwd,
    };
    let skill_prompt = commands::parse_skill(&said, Some(&skill_cwd)).map(|inv| commands::skill_prompt(&inv));
    let reply_id = match &b["reply"] {
        Value::Number(n) => n.as_i64(),
        Value::String(t) => t.trim().parse().ok(),
        _ => None,
    };
    let reply = match reply_id {
        Some(n) => {
            let ev = log.clone();
            tokio::task::spawn_blocking(move || ev.get(n))
                .await
                .ok()
                .flatten()
                .filter(|ev| !dispatcher::quoted(ev).0.is_empty())
        }
        None => None,
    };
    let mode = b["mode"].as_str().unwrap_or("");
    if disp.busy() && !app.approvals.open_for(tid) && (mode.is_empty() || mode == "queue" || mode == "parallel") {
        let ev = match &skill_prompt {
            Some(prompt) => disp.queue_with_prompt_from(
                &said,
                prompt,
                &names,
                saved,
                &infos,
                cid.as_deref(),
                reply.as_deref(),
                from_pc,
            ),
            None => disp.queue_from(&said, &names, saved, &infos, cid.as_deref(), reply.as_deref(), from_pc),
        };
        let id = ev["id"].as_i64().unwrap_or(0);
        touch();
        return Ok(json!({"ok": true, "mode": "queue", "id": id, "event": app.sized(&ev)}));
    }
    app.approvals.chat_for(tid);
    let ev = match &skill_prompt {
        Some(prompt) => {
            disp.send_with_prompt_from(&said, prompt, &names, saved, &infos, cid.as_deref(), reply.as_deref(), from_pc)
        }
        None => disp.send_from(&said, &names, saved, &infos, cid.as_deref(), reply.as_deref(), from_pc),
    };
    let id = ev["id"].as_i64().unwrap_or(0);
    touch();
    Ok(json!({"ok": true, "mode": "dispatcher", "id": id, "event": app.sized(&ev)}))
}

async fn interrupt(State(app): Shared) -> Response {
    app.dispatcher.interrupt();
    ok(json!({"ok": true}))
}

/// The user's tap on a card: approve or deny, with a permission card's option and a note for the agent.
async fn decide(State(app): Shared, UrlPath(aid): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let approve = match b["decision"].as_str() {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Err(bad_request()),
    };
    let option =
        Some(seimei_core::util::chars(&as_text(&b["option"]), 40)).filter(|o| !o.is_empty() && b["option"] != false);
    let note = Some(seimei_core::util::chars(as_text(&b["note"]).trim(), 2000)).filter(|n| !n.is_empty());
    // A secret card is given its value on its own POST: here it can only be refused.
    if approve && app.secrets.is_open(&aid) {
        return Err(text(StatusCode::BAD_REQUEST, "a secret card takes its value"));
    }
    if !app.approvals.decide(&aid, approve, option, note) {
        return Err(text(StatusCode::CONFLICT, "already answered or expired"));
    }
    Ok(ok(json!({"ok": true})))
}

/// A secret card's value, in a POST of its own: it never goes through the event stream, a card's event or the log.
async fn secret_give(State(app): Shared, UrlPath(aid): UrlPath<String>, headers: HeaderMap, bytes: Bytes) -> ApiResult {
    if other_site(&headers) {
        return Err(text(StatusCode::FORBIDDEN, "forbidden"));
    }
    let b = body(&bytes)?;
    let Some(value) = b["value"].as_str() else { return Err(bad_request()) };
    let by = requester(&app, &headers).unwrap_or_default();
    Ok(match app.secrets.give(&aid, value, &by) {
        Ok(()) => ok(json!({"ok": true})),
        Err(Refused::Gone) => text(StatusCode::CONFLICT, "already answered or expired"),
        Err(Refused::Bad(why)) => json_status(StatusCode::BAD_REQUEST, json!({"error": why})),
        Err(Refused::Failed(why)) => json_status(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": why})),
    })
}

/// Settings' list of secrets: names, labels, when and from where; never a value.
async fn secrets_list(State(app): Shared) -> Response {
    ok(json!({"secrets": app.secrets.list()}))
}

/// Settings' Delete: the secret's file goes, and the chat notes it.
async fn secret_delete(State(app): Shared, UrlPath(name): UrlPath<String>, headers: HeaderMap) -> Response {
    if other_site(&headers) {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    let by = requester(&app, &headers).unwrap_or_default();
    match app.secrets.delete(&name, &by) {
        Ok(true) => ok(json!({"ok": true})),
        Ok(false) => text(StatusCode::NOT_FOUND, "404: Not Found"),
        Err(e) => json_status(StatusCode::BAD_REQUEST, json!({"error": e})),
    }
}

/// What a session or shikigami gets for the user's files after their text; the chat shows chips instead.
const ATTACHED: &str = "\n\nAttached from my phone (untrusted files, in seimei's uploads):\n";

/// The uploads a message names, or why not.
async fn attached(app: &App, files: &Value) -> Result<Vec<Value>, Response> {
    let list = match files {
        Value::Null => return Ok(vec![]),
        Value::Array(a) if a.len() <= MAX_FILES => a,
        _ => return Err(text(StatusCode::BAD_REQUEST, &format!("up to {MAX_FILES} files"))),
    };
    let id = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
    let ids: Vec<String> = list.iter().map(id).collect();
    let uploads = app.uploads.clone();
    let infos: Option<Vec<Value>> =
        tokio::task::spawn_blocking(move || ids.iter().map(|i| uploads.model_info(i)).collect()).await.ok().flatten();
    infos.ok_or_else(|| text(StatusCode::BAD_REQUEST, "unknown file"))
}

fn worker_of(app: &App, id: &str) -> Result<Arc<seimei_core::workers::Worker>, Response> {
    app.pool.get(id).ok_or_else(|| text(StatusCode::NOT_FOUND, "404: Not Found"))
}

/// What the user wrote, with the paths of their files for the session, and the files as chips for the log.
pub(crate) async fn said(app: &App, b: &Value) -> Result<(String, String, Vec<Value>), Response> {
    let shown = as_text(&b["text"]).trim().to_string();
    let infos = attached(app, &b["files"]).await?;
    let mut said = shown.clone();
    if !infos.is_empty() {
        said += ATTACHED;
        said += &infos
            .iter()
            .map(|i| i["model_path"].as_str().or_else(|| i["path"].as_str()).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let chips =
        infos.iter().map(|i| json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]})).collect();
    Ok((said.trim().to_string(), shown, chips))
}

/// The user writes to a shikigami on its page.
async fn worker_send(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let b = body(&bytes)?;
    let (said, shown, chips) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(bad_request());
    }
    let asked = w.state() == "asking";
    let owner = w.rec().owner_thread;
    let mut extra = serde_json::Map::new();
    let cid = as_text(&b["cid"]);
    if !cid.is_empty() {
        extra.insert("cid".into(), json!(cid));
    }
    if let Err(e) = w.send_with(&said, Some(&shown), chips, extra).await {
        return Err(conflict(e));
    }
    // The owning chat says the user answered or messaged it; an open "asks" card settles on it.
    let quote = if shown.is_empty() { "(files)".to_string() } else { seimei_core::util::chars(&shown, 200) };
    let _ = app
        .pool
        .events_for(owner.as_deref())
        .add(json!({"type": "worker", "event": "replied", "worker": w.id, "name": w.name(), "asked": asked,
        "text": quote}));
    let line = format!(
        "the user messaged shikigami {} ({}) directly: {}",
        w.name(),
        w.id,
        seimei_core::util::chars(&said, 500)
    );
    app.pool.notify_for(owner.as_deref(), &line, false, None);
    Ok(ok(json!({"ok": true})))
}

/// The user marks a shikigami's question done without an answer: its open card settles in its owning chat, and nothing reaches the shikigami.
async fn worker_settle(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let owner = w.rec().owner_thread;
    let _ = app
        .pool
        .events_for(owner.as_deref())
        .add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "user"}));
    Ok(ok(json!({"ok": true})))
}

async fn worker_stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    w.stop().await;
    Ok(ok(json!({"ok": true})))
}

/// The user changes a shikigami's effort, model, permission mode or wakeup muting (the page's Details and Change sheets).
async fn worker_tune(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let b = body(&bytes)?;
    let pick = |k: &str| Some(as_text(&b[k])).filter(|v| !v.is_empty());
    let quiet = b.get("quiet").and_then(Value::as_bool);
    let tuned = async {
        if let Some(mode) = pick("mode").filter(|m| *m != w.mode()) {
            w.set_mode(&mode).await?;
        }
        w.tune(pick("effort").as_deref(), pick("model").as_deref(), quiet, None, None, "the user").await
    };
    match tuned.await {
        Ok(_) => Ok(ok(app.pool.info(&w.rec()))),
        Err(e) => Err(text(StatusCode::BAD_REQUEST, &e)),
    }
}

/// Hide a shikigami from the Agents list, or bring it back; nothing is stopped or deleted.
async fn worker_archive(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let b = body(&bytes)?;
    app.pool
        .set_archived(&w, flag(&b["archived"]))
        .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(ok(json!({"archived": app.pool.archive.worker(&w.rec())})))
}

/// Session transcripts hold the typed paths: show them as file chips, like the main chat.
fn unattach(app: &App, events: &mut Value) {
    let mark = ATTACHED.trim();
    for ev in events.as_array_mut().into_iter().flatten() {
        let Some(said) = ev["text"].as_str().filter(|t| ev["type"] == "user" && t.contains(mark)) else { continue };
        let (head, paths) = said.split_once(mark).expect("the mark");
        let infos: Vec<Value> = (paths.lines())
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| {
                let dir = Path::new(l.trim()).parent()?.file_name()?.to_string_lossy().into_owned();
                app.uploads.info(&dir)
            })
            .map(|i| json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]}))
            .collect();
        ev["text"] = json!(head.trim());
        if !infos.is_empty() {
            ev["files"] = json!(infos);
        }
    }
}

/// The files in an external session's prompts: the user's uploads as chips, and the host paths it attached, denied ones hidden.
fn session_files(app: &App, events: &mut Value) {
    unattach(app, events);
    hide_denied(events, &app.pool.denied());
}

/// Files a session's prompts attach from the host: a denied path keeps only its name, so the page shows a chip that opens nothing.
fn hide_denied(events: &mut Value, denied: &[String]) {
    for ev in events.as_array_mut().into_iter().flatten() {
        for a in ev["attachments"].as_array_mut().into_iter().flatten() {
            let Some(path) = a["path"].as_str() else { continue };
            if seimei_core::permissions::path_denied(Path::new(path), denied) {
                *a = json!({"name": a["name"], "kind": "file", "denied": true});
            }
        }
    }
}

/// The paths a session gets for the user's files; the chat shows chips instead.
async fn attachment_lines(app: &App, files: &Value) -> Result<String, Response> {
    let infos = attached(app, files).await?;
    if infos.is_empty() {
        return Ok(String::new());
    }
    let paths: Vec<&str> =
        infos.iter().map(|i| i["model_path"].as_str().or_else(|| i["path"].as_str()).unwrap_or("")).collect();
    Ok(format!("{ATTACHED}{}", paths.join("\n")))
}

/// One of the user's own sessions (never seimei, a dev seimei or a shikigami), and its transcript.
async fn user_session(app: &App, pid: &str) -> Result<(Live, Option<PathBuf>), Response> {
    let missing = || text(StatusCode::NOT_FOUND, "404: Not Found");
    let pid: i64 = pid.parse().ok().filter(|_| pid.bytes().all(|b| b.is_ascii_digit())).ok_or_else(missing)?;
    let pool = app.pool.clone();
    let found = tokio::task::spawn_blocking(move || {
        let own = pool.own_sessions();
        if let Some(src) = sessions::source_for_pid(pid) {
            return Some((src.scan(&own).into_iter().find(|x| x.pid == pid)?, None));
        }
        let s = sessions::live(&own).into_iter().find(|x| x.pid == pid)?;
        if sessions::hidden(&s, &own) {
            return None;
        }
        // A session gets its transcript with its first message.
        let path = sessions::transcript_of(&s.rec);
        Some((s, path))
    })
    .await;
    found.ok().flatten().ok_or_else(missing)
}

/// Merge fresh fields from the live session read onto the cached watcher row so status and reach never lag.
fn fresh_session_info(cached: Option<Value>, sess: &Live) -> Value {
    let mut info = if sess.is_external() {
        let project = cached.as_ref().map_or(Value::Null, |r| r["project"].clone());
        let mut row = sessions::outside_row(sess, project);
        if let Some(c) = cached {
            row["archived"] = c["archived"].clone();
            row["adoptable"] = c["adoptable"].clone();
        }
        row
    } else {
        let mut row = cached.unwrap_or_else(|| json!({"pid": sess.pid}));
        row["pid"] = json!(sess.pid);
        row["name"] = json!(sess.name);
        row["status"] = json!(sess.rec["status"].as_str().unwrap_or(&sess.status));
        row["waiting_for"] = sess.rec["waitingFor"].clone();
        row["waiting_text"] = json!(harness::waiting_text(sess.rec["waitingFor"].as_str()));
        row["since"] = json!(sess.since);
        row["active"] = json!(sess.active);
        row["cwd"] = json!(sess.cwd);
        row["kind"] = json!(sess.kind);
        row
    };
    // The transcript as of now, not as of the list's last scan: the page's byte offsets hold only within one transcript.
    info["session_id"] = json!(sess.session_id);
    info
}

/// One of the user's sessions: its row and its timeline (from byte ?from= on, else the latest events).
async fn session(
    State(app): Shared,
    UrlPath(pid): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let (sess, path) = user_session(&app, &pid).await?;
    app.watcher.touch_view(sess.pid);
    let start =
        q.get("from").filter(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())).and_then(|f| f.parse().ok());
    let info = fresh_session_info(app.watcher.row(sess.pid), &sess);
    if let Some(src) = sessions::source_for(&sess) {
        return Ok(outside_session(app.clone(), src, sess, info, start).await);
    }
    let (rec, spid) = (sess.rec.clone(), sess.screen_pid());
    let read = tokio::task::spawn_blocking(move || {
        let (tl, b) = match &path {
            Some(p) => (sessions::timeline(p, start, 400), brief(p).map_err(|e| e.to_string())?),
            None => (json!({"events": [], "next": 0}), json!({"ask": null, "doing": null})),
        };
        let ask = if b["ask"].is_null() { sessions::screen_ask(&rec, spid) } else { Some(b["ask"].clone()) };
        let live = (b["doing"]["tool"] == "Bash")
            .then(|| json!({"tool_id": b["doing"]["tool_id"], "output": sessions::running_output(spid, 4)}));
        Ok::<_, String>((tl, b, ask, live, terminal::reachable(spid)))
    })
    .await;
    let (mut tl, b, ask, live, reach) = match read {
        Ok(Ok(got)) => got,
        Ok(Err(e)) => return Err(text(StatusCode::INTERNAL_SERVER_ERROR, &e)),
        Err(e) => return Err(text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())),
    };
    let mut info = info;
    info["stoppable"] = json!(reach.is_none() && (sess.rec["kind"] != "bg" || sess.elsewhere()));
    unattach(&app, &mut tl["events"]);
    let mut out = json!({"session": info});
    for (k, v) in tl.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    out["ask"] = json!(ask);
    out["doing"] = b["doing"].clone();
    out["live"] = json!(live);
    out["via"] = json!(via(&sess, reach.is_none()));
    out["reach"] = json!(reach);
    Ok(ok(out))
}

/// An external session's page: its events from cursor `start` on, its open question and running call.
async fn outside_session(
    app: Arc<App>,
    src: &'static dyn SessionSource,
    sess: Live,
    info: Value,
    start: Option<u64>,
) -> Response {
    let (via, reach) = src.page_transport(&sess);
    let read = tokio::task::spawn_blocking(move || {
        let (mut tl, open) = src.page(&sess, start)?;
        session_files(&app, &mut tl["events"]);
        Ok::<_, String>((tl, open))
    })
    .await;
    let (tl, open) = match read {
        Ok(Ok(got)) => got,
        Ok(Err(e)) => return conflict(e),
        Err(e) => return text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let mut out = json!({"session": info});
    for (k, v) in tl.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    (out["ask"], out["doing"]) = (open["ask"].clone(), open["doing"].clone());
    (out["live"], out["via"], out["reach"]) = (Value::Null, json!(via), reach);
    ok(out)
}

/// How a message from the page reaches the session: typed into its terminal window, given to its background job by the daemon, or written to its inbox by seimei.
/// None: neither.
fn via(sess: &Live, typed: bool) -> Option<&'static str> {
    match () {
        _ if typed => Some("terminal"),
        _ if harness::job_reachable(&sess.rec) => Some("job"),
        _ if harness::inbox(&sess.rec, &sess.address()).is_some() => Some("seimei"),
        _ => None,
    }
}

/// Hide one of the user's sessions from the list, or bring it back. The session keeps running.
async fn session_archive(State(app): Shared, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let (sess, _) = user_session(&app, &pid).await?;
    let b = body(&bytes)?;
    let on = flag(&b["archived"]);
    app.watcher
        .set_archived(&sess.session_id, on)
        .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(ok(json!({"archived": on})))
}

/// Interrupt the active turn of one of the user's own sessions without closing it.
async fn session_stop(State(app): Shared, UrlPath(pid): UrlPath<String>) -> ApiResult {
    let (sess, _) = user_session(&app, &pid).await?;
    if let Some(src) = sessions::source_for(&sess) {
        app.watcher.touch_view(sess.pid);
        src.stop(&sess).await.map_err(conflict)?;
        app.watcher.nudge();
        return Ok(ok(json!({"ok": true})));
    }
    let (spid, elsewhere, name) = (sess.screen_pid(), sess.elsewhere(), sess.name.clone());
    if sess.rec["kind"] == "bg" && !elsewhere {
        return Err(conflict("Cannot interrupt a background session without an open terminal."));
    }
    terminal::interrupt(spid, elsewhere.then_some(name.as_str())).await.map_err(conflict)?;
    app.watcher.nudge();
    Ok(ok(json!({"ok": true})))
}

/// Type the user's message into the session's own terminal window; without one, write it to the session's inbox.
async fn session_send(State(app): Shared, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let (sess, _) = user_session(&app, &pid).await?;
    let b = body(&bytes)?;
    let lines = attachment_lines(&app, &b["files"]).await?;
    let said = format!("{}{lines}", as_text(&b["text"]).trim());
    if said.trim().is_empty() || said.chars().count() > 20000 {
        return Err(text(StatusCode::BAD_REQUEST, "text, up to 20000 characters"));
    }
    if let Some(src) = sessions::source_for(&sess) {
        app.watcher.touch_view(sess.pid);
        let outcome = src.send(&sess, said.trim()).await.map_err(conflict)?;
        app.watcher.nudge();
        let mut res = json!({"ok": true});
        if let Some(via) = outcome.via {
            res["via"] = json!(via);
        }
        if let Some(note) = outcome.note {
            res["note"] = json!(note);
        }
        return Ok(ok(res));
    }
    // A background job shown in a parked terminal: typed there while its title names the job, else through its inbox.
    let (pid, elsewhere, name) = (sess.screen_pid(), sess.elsewhere(), sess.name.clone());
    let named = name.clone();
    let typed = tokio::task::spawn_blocking(move || {
        terminal::reachable(pid).is_none() && (!elsewhere || terminal::shows(pid, &named))
    })
    .await
    .unwrap_or(false);
    // A background job no window shows takes it from the daemon, as the agent view's reply: the user's own prompt.
    let mut job_err = None;
    if !typed {
        match harness::reply_to_job(&sess.rec, said.trim()).await {
            Ok(()) => {
                app.watcher.nudge();
                return Ok(ok(json!({"ok": true, "via": "job"})));
            }
            Err(e) if harness::job_reachable(&sess.rec) => job_err = Some(e),
            Err(_) => {}
        }
    }
    if !typed && let Some(inbox) = harness::inbox(&sess.rec, &sess.address()) {
        return match harness::relay(&inbox, &app.dispatcher.mode(), said.trim()).await {
            Ok(Delivery::Inbox) => {
                app.watcher.nudge();
                Ok(ok(json!({"ok": true, "via": "seimei"})))
            }
            Ok(Delivery::Held(_)) => {
                app.watcher.nudge();
                Ok(ok(json!({"ok": true, "via": "seimei", "held": true, "note": harness::held_note(&sess.rec)})))
            }
            Ok(Delivery::Refused(why)) => Err(conflict(why)),
            Err(e) => Err(conflict(format!("Could not deliver message to inbox: {e}"))),
        };
    }
    if !typed && let Some(e) = job_err {
        return Err(conflict(format!("Could not deliver message to background job: {e}")));
    }
    terminal::type_message(pid, said.trim(), elsewhere.then_some(name.as_str())).await.map_err(conflict)?;
    app.watcher.nudge();
    Ok(ok(json!({"ok": true})))
}

/// Press an option of the session's open question, or answer it in the user's words.
async fn session_answer(State(app): Shared, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let (sess, path) = user_session(&app, &pid).await?;
    let b = body(&bytes)?;
    if let Some(app) = sess.app() {
        return Err(conflict(format!("Answer this one in {app}")));
    }
    let (rec, spid) = (sess.rec.clone(), sess.screen_pid());
    let ask = tokio::task::spawn_blocking(move || {
        let ask = path.and_then(|p| brief(&p).ok()).map(|b| b["ask"].clone()).filter(|a| !a.is_null());
        ask.or_else(|| {
            // Read the screen fresh: the cached one may predate this question.
            sessions::forget_screen(spid);
            sessions::screen_ask(&rec, spid)
        })
    })
    .await
    .ok()
    .flatten();
    let Some(ask) = ask.filter(|a| a["tool_id"] == b["tool_id"]) else {
        return Err(conflict("That question was already answered"));
    };
    if !truthy(&ask["answerable"]) {
        return Err(conflict("Answer this one on the server"));
    }
    let q = &ask["questions"][0];
    let question = as_text(&q["question"]);
    let options: Vec<String> =
        q["options"].as_array().into_iter().flatten().filter(|o| o.is_object()).map(|o| as_text(&o["label"])).collect();
    let done = if b.get("text").is_some() {
        let lines = attachment_lines(&app, &b["files"]).await?;
        let said = format!("{}{lines}", as_text(&b["text"]).trim());
        if said.trim().is_empty() {
            return Err(text(StatusCode::BAD_REQUEST, "Message text is required."));
        }
        let other = ask["other"].as_i64().filter(|&o| o != 0).unwrap_or(options.len() as i64 + 1);
        terminal::answer_text(sess.screen_pid(), &question, other, said.trim()).await
    } else {
        let n = match &b["option"] {
            Value::Null => Some(0),
            Value::Number(n) => n.as_i64(),
            Value::String(x) => x.trim().parse().ok(),
            _ => None,
        };
        let Some(n) = n.filter(|&n| n >= 1 && n <= options.len() as i64) else {
            return Err(text(StatusCode::BAD_REQUEST, "Option is required."));
        };
        terminal::answer(sess.screen_pid(), &question, n, &options[n as usize - 1]).await
    };
    done.map_err(conflict)?;
    app.watcher.nudge();
    Ok(ok(json!({"ok": true})))
}

/// Open on server: the shikigami's session opens in a terminal there, and stays a shikigami.
async fn worker_laptop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let owner = w.rec().owner_thread;
    let win = w.hand_over().await.map_err(conflict)?;
    let _ = app
        .pool
        .events_for(owner.as_deref())
        .add(json!({"type": "system", "text": format!("{} is open in a terminal on the server", w.name())}));
    let line = format!(
        "the user opened shikigami {} ({}) on the server: its session now runs in a terminal window there, so message \
         it only after that window is closed.",
        w.name(),
        w.id
    );
    app.pool.notify_for(owner.as_deref(), &line, false, None);
    Ok(ok(json!({"ok": true, "window": win.map(|w| w["id"].clone())})))
}

/// Take over: the shikigami becomes one of the user's sessions (their tap is the OK).
async fn worker_release(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let owner = w.rec().owner_thread;
    if w.state() == "released" {
        return Err(conflict(format!("{} is your session already.", w.name())));
    }
    let said = app.adopter.release(&w, false).await.map_err(conflict)?;
    if w.state() != "released" {
        return Err(conflict(said));
    }
    app.pool.notify_for(owner.as_deref(), &format!("the user took it themselves: {said}"), false, None);
    Ok(ok(json!({"ok": true})))
}

/// Hand off: adopt this session as a shikigami, through the same card as seimei's adopt.
async fn session_adopt(State(app): Shared, UrlPath(pid): UrlPath<String>) -> ApiResult {
    let (sess, _) = user_session(&app, &pid).await?;
    app.pool.adopt_harness(&sess.kind).map_err(|e| conflict(format!("{}: {e}", sess.name)))?;
    let app = app.clone();
    tokio::spawn(async move {
        let said = match app.adopter.request(&sess.pid.to_string(), "idle", Wish::default()).await {
            Ok(said) => said,
            Err(e) => format!("handing session \"{}\" to seimei failed: {e}", sess.name),
        };
        let line = format!("the user tapped Hand off on their session \"{}\": {said}", sess.name);
        app.dispatcher.note(&line, None);
    });
    Ok(ok(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use seimei_core::plugins::Plugins;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn post(port: u16, host: &str, path: &str, bearer: Option<&str>, body: &str) -> (u16, String) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let auth = bearer.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (code, body.to_string())
    }

    fn test_app(
        tag: &str,
        brand: Option<&str>,
        theme: seimei_core::theme::Config,
        prep: impl FnOnce(&Path, &EventLog, &Plugins),
    ) -> (Arc<App>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("seimei-server-{tag}-{}", seimei_core::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let fcm = seimei_core::push::Fcm::new(dir.join("fcm.json"));
        let wp = seimei_core::push::WebPush::new(dir.join("vapid.pem"), "http://localhost");
        let apns = seimei_core::push::Apns::new(dir.join("apns"));
        let push = match brand {
            Some(b) => Push::with_brand(events.clone(), None, fcm, wp, apns, b),
            None => Push::new(events.clone(), None, fcm, wp, apns),
        };
        let plugins = Arc::new(Plugins::load_at(&Default::default(), &dir, "seimei", &[]));
        prep(&dir, &events, &plugins);
        let app = Arc::new(
            App::new(Setup {
                events,
                auth: None,
                origins: ["https://example.test".into()].into(),
                web: None,
                state: dir.clone(),
                push,
                dispatcher: dispatcher::Config::new(&Default::default(), "default", "test", false),
                shikigami: "default".into(),
                terminal: "sh".into(),
                plugins,
                asr: None,
                voice: seimei_core::voice::Config::from_toml(None),
                memory: seimei_core::memory::Config::default(),
                theme,
            })
            .unwrap(),
        );
        (app, dir)
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn mcp_http_route_roundtrip_and_auth() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut token = String::new();
        let (app, dir) = test_app("mcp", None, Default::default(), |_, _, plugins| {
            plugins.set_http_base(format!("http://127.0.0.1:{port}"));
            let own = plugins.own_server("seimei", None);
            token = own["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
        });
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router(app)).await;
        });

        let host = format!("127.0.0.1:{port}");
        // Non-localhost Host -> 403 Forbidden.
        let (code, _) =
            post(port, "example.test", "/_mcp/seimei", Some(&token), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
                .await;
        assert_eq!(code, 403);

        // Missing or invalid bearer token -> 401 Unauthorized.
        let (code, _) = post(port, &host, "/_mcp/seimei", None, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await;
        assert_eq!(code, 401);
        let (code, _) =
            post(port, &host, "/_mcp/seimei", Some("bad-token"), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await;
        assert_eq!(code, 401);

        // initialize -> 200.
        let (code, body) = post(
            port,
            &host,
            "/_mcp/seimei",
            Some(&token),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        )
        .await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["protocolVersion"], "2025-03-26");

        // notifications/initialized -> 202 Accepted.
        let (code, _) = post(
            port,
            &host,
            "/_mcp/seimei",
            Some(&token),
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        )
        .await;
        assert_eq!(code, 202);

        // tools/list -> 200.
        let (code, body) =
            post(port, &host, "/_mcp/seimei", Some(&token), r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["result"]["tools"].as_array().is_some_and(|t| !t.is_empty()));

        // tools/call -> 200.
        let (code, body) = post(
            port,
            &host,
            "/_mcp/seimei",
            Some(&token),
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
        )
        .await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["result"]["content"].is_array());

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mcp_http_scoped_route_separates_swarm_and_direct_toolsets() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let (app, dir) = test_app("mcp-scoped", None, Default::default(), |dir, _, plugins| {
            plugins.set_http_base(format!("http://127.0.0.1:{port}"));
            std::fs::write(
                dir.join("workers.json"),
                json!([
                    {"id": "w-direct", "name": "direct", "cwd": "/tmp", "task": "t", "state": "done", "created": 1.0},
                    {"id": "w-swarm", "name": "member", "cwd": "/tmp", "task": "t", "state": "done", "created": 1.0, "swarm": "sw1"}
                ])
                .to_string(),
            )
            .unwrap();
        });

        let direct_entry = app.pool.plugins.own_server("direct", Some("w-direct"));
        let swarm_entry = app.pool.plugins.own_server("member", Some("w-swarm"));
        let direct_url = direct_entry["url"].as_str().unwrap().to_string();
        let swarm_url = swarm_entry["url"].as_str().unwrap().to_string();
        assert_ne!(direct_url, swarm_url, "swarm and standalone workers must use distinct scoped URLs");
        let direct_path = direct_url.strip_prefix(&base).unwrap().to_string();
        let swarm_path = swarm_url.strip_prefix(&base).unwrap().to_string();
        let direct_tok =
            direct_entry["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
        let swarm_tok =
            swarm_entry["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router(app)).await;
        });

        let host = format!("127.0.0.1:{port}");
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

        let (code, _) = post(port, "example.test", &swarm_path, Some(&swarm_tok), req).await;
        assert_eq!(code, 403);
        let (code, _) = post(port, &host, &swarm_path, None, req).await;
        assert_eq!(code, 401);

        let (code, body) = post(port, &host, &swarm_path, Some(&swarm_tok), req).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let swarm_names: Vec<&str> =
            v["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(swarm_names.contains(&"swarm_post"), "{swarm_names:?}");
        assert!(swarm_names.contains(&"swarm_read"), "{swarm_names:?}");
        for forbidden in ["ask", "show_image", "send_file", "show_artifact"] {
            assert!(!swarm_names.contains(&forbidden), "{forbidden} leaked: {swarm_names:?}");
        }

        let (code, body) = post(port, &host, &direct_path, Some(&direct_tok), req).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let direct_names: Vec<&str> =
            v["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(direct_names.contains(&"ask"), "{direct_names:?}");
        assert!(!direct_names.contains(&"swarm_post"), "{direct_names:?}");

        // Cross-worker token reuse against another worker's scoped URL is rejected.
        let (code, _) = post(port, &host, &swarm_path, Some(&direct_tok), req).await;
        assert_eq!(code, 403);
        let (code, _) = post(port, &host, &direct_path, Some(&swarm_tok), req).await;
        assert_eq!(code, 403);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_session_info_merges_live_status_over_stale_watcher_row() {
        let cached = Some(json!({
            "pid": 42, "name": "work", "status": "idle", "waiting_for": null,
            "project": "demo", "archived": true, "session_id": "old-sid"
        }));
        let sess = Live {
            pid: 42,
            session_id: "new-sid".into(),
            cwd: "/tmp/demo".into(),
            name: "work".into(),
            status: "busy".into(),
            since: 10.0,
            active: 20.0,
            kind: "terminal".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"status": "waiting", "waitingFor": "permission_prompt"}),
        };
        let info = fresh_session_info(cached, &sess);
        assert_eq!(info["status"], "waiting");
        assert_eq!(info["waiting_for"], "permission_prompt");
        assert_eq!(info["session_id"], "new-sid");
        assert_eq!(info["project"], "demo");
        assert_eq!(info["archived"], true);
    }

    #[tokio::test]
    async fn worker_history_resets_when_after_exceeds_cold_log() {
        let (app, dir) = test_app("wh", None, Default::default(), |dir, _, _| {
            let wdir = dir.join("workers");
            std::fs::create_dir_all(&wdir).unwrap();
            let wlog = EventLog::open(&wdir.join("w1.jsonl")).unwrap();
            let _ = wlog.add(json!({"type": "user", "text": "one"}));
            let _ = wlog.add(json!({"type": "assistant", "text": "two"}));
            std::fs::write(
                dir.join("workers.json"),
                json!([{
                    "id": "w1", "name": "alpha", "cwd": "/tmp", "task": "t",
                    "state": "done", "created": 1.0, "ended": 2.0
                }])
                .to_string(),
            )
            .unwrap();
        });
        // Stale cursor (after=99 > last_id=2) must reset and return the worker's events.
        let resp =
            worker_history(State(app.clone()), UrlPath("w1".into()), Query([("after".into(), "99".into())].into()))
                .await;
        let v = body_json(resp).await;
        assert_eq!(v["reset"], true);
        assert_eq!(v["events"].as_array().unwrap().len(), 2);

        // Normal cursor (after=1) returns only event 2 without reset.
        let resp = worker_history(State(app), UrlPath("w1".into()), Query([("after".into(), "1".into())].into())).await;
        let v = body_json(resp).await;
        assert_eq!(v["reset"], false);
        assert_eq!(v["events"].as_array().unwrap().len(), 1);
        assert_eq!(v["events"][0]["text"], "two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn history_and_gallery_serve_disk_fallback_events() {
        let (app, dir) = test_app("hist", None, Default::default(), |_, events, _| {
            // Seed more than CACHE (64) events so history and gallery hit the disk-fallback scan via spawn_blocking.
            let _ = events.add(json!({"type": "file", "file": "f1", "name": "a.txt", "size": 3, "kind": "text/plain"}));
            for i in 0..80 {
                let _ = events.add(json!({"type": "assistant", "text": format!("msg-{i}")}));
            }
        });
        let v = body_json(history(State(app.clone()), Query([("limit".into(), "200".into())].into())).await).await;
        assert_eq!(v["events"].as_array().unwrap().len(), 81);

        let v = body_json(threads::gallery(State(app)).await).await;
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
        assert_eq!(v["items"][0]["file"], "f1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn history_omits_episodes_and_paginates_events() {
        let (app, dir) = test_app("hist-plain", None, Default::default(), |_, events, _| {
            let u1 = events.add(json!({"type": "user", "text": "first message", "lane": "c"})).unwrap();
            let _ = events.add(json!({"type": "assistant", "text": "first reply", "lane": "c", "re": u1["id"]}));
        });
        let u2 = app.events.add(json!({"type": "user", "text": "second message", "lane": "c"})).unwrap();
        let _ = app.events.add(json!({"type": "assistant", "text": "second reply", "lane": "c", "re": u2["id"]}));

        let v = body_json(history(State(app.clone()), Query([("limit".into(), "200".into())].into())).await).await;
        assert!(v.get("episodes").is_none(), "{v}");
        assert_eq!(v["events"].as_array().unwrap().len(), 4);

        let older = body_json(
            history(State(app), Query([("before".into(), u2["id"].to_string()), ("limit".into(), "4".into())].into()))
                .await,
        )
        .await;
        assert!(older.get("episodes").is_none(), "{older}");
        let evs = older["events"].as_array().unwrap();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0]["text"], json!("first message"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_stop_route_returns_404_for_missing_or_invalid_pid() {
        let (app, dir) = test_app("sstop", None, Default::default(), |_, _, _| {});
        let resp = session_stop(State(app.clone()), UrlPath("not-a-pid".into())).await.into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = session_stop(State(app), UrlPath("999999999".into())).await.into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn external_session_prompts_show_uploads_as_chips() {
        let (app, dir) = test_app("sfiles", None, Default::default(), |_, _, _| {});
        let src = dir.join("notes.txt");
        std::fs::write(&src, b"hello").unwrap();
        let up = app.uploads.add(&src, None).unwrap();
        let path = up["path"].as_str().unwrap();
        let mut evs = json!([
            {"id": "u1", "type": "user", "text": format!("see this{ATTACHED}{path}")},
            {"id": "u2", "type": "user", "text": format!("{ATTACHED}{path}"), "attachments": [{"path": src, "name": "notes.txt", "kind": "text"}]},
            {"id": "a1", "type": "assistant", "text": format!("quoted{ATTACHED}{path}")},
        ]);
        session_files(&app, &mut evs);
        let chip = json!([{"id": up["id"], "name": "notes.txt", "size": 5, "kind": "text"}]);
        assert_eq!((&evs[0]["text"], &evs[0]["files"]), (&json!("see this"), &chip));
        assert_eq!((&evs[1]["text"], &evs[1]["files"]), (&json!(""), &chip));
        assert_eq!(evs[1]["attachments"][0]["path"], json!(src), "a host path outside the deny list stays");
        assert!(evs[2]["files"].is_null(), "only the user's prompts lose the paths");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn denied_host_attachments_keep_only_their_name() {
        let mut evs = json!([{"type": "user", "attachments": [
            {"path": "/srv/keys/id.pem", "name": "id.pem", "kind": "file", "size": 3, "mime": "application/x-pem-file"},
            {"path": "/srv/pics/a.png", "name": "a.png", "kind": "image", "size": 9},
        ]}]);
        hide_denied(&mut evs, &["/srv/keys/".into()]);
        assert_eq!(evs[0]["attachments"][0], json!({"name": "id.pem", "kind": "file", "denied": true}));
        assert_eq!(evs[0]["attachments"][1]["path"], "/srv/pics/a.png");
    }

    #[tokio::test]
    async fn branding_defaults_to_seimei_and_applies_custom_name() {
        let make = |brand: Option<&str>| {
            test_app("brand", brand, Default::default(), |_, events, _| {
                let _ =
                    events.add(json!({"type": "file", "file": "f1", "name": "a.txt", "size": 3, "kind": "text/plain"}));
            })
        };

        // Default branding: "meimei".
        let (def, dir_def) = make(None);
        assert_eq!(def.brand, seimei_core::brand::DEFAULT);
        let h_def = body_json(hello(State(def.clone())).await).await;
        assert_eq!((&h_def["seimei"], &h_def["name"]), (&json!(1), &json!(seimei_core::brand::DEFAULT)));
        assert_eq!(h_def["harnesses"]["default"], harness::KIND);
        assert_eq!(h_def["harnesses"]["list"][harness::KIND]["effort"], true);
        let me_body = body_json(me(State(def.clone())).await).await;
        assert_eq!(me_body["name"], seimei_core::brand::DEFAULT);
        assert_eq!(me_body["build_commit"], json!(seimei_core::build::BUILD_COMMIT));
        assert_eq!(me_body["client_protocol"], json!(seimei_core::build::CLIENT_PROTOCOL));
        let hist = body_json(history(State(def.clone()), Query(HashMap::new())).await).await;
        assert_eq!(hist["name"], seimei_core::brand::DEFAULT);
        assert_eq!(hist["build_commit"], json!(seimei_core::build::BUILD_COMMIT));
        assert_eq!(hist["client_protocol"], json!(seimei_core::build::CLIENT_PROTOCOL));
        assert_eq!(hist["state"]["build_commit"], json!(seimei_core::build::BUILD_COMMIT));
        assert_eq!(hist["state"]["client_protocol"], json!(seimei_core::build::CLIENT_PROTOCOL));
        assert_eq!(
            body_json(threads::gallery(State(def.clone())).await).await["items"][0]["from"],
            seimei_core::brand::DEFAULT
        );
        {
            let def_web = def.web.read().unwrap();
            let def_index = String::from_utf8_lossy(&raw_asset(&def_web.pages["index.html"])).into_owned();
            let def_login = String::from_utf8_lossy(&raw_asset(&def_web.pages["login.html"])).into_owned();
            assert!(def_index.contains("<title>meimei</title>"));
            assert!(def_index.contains("<meta name=\"application-name\" content=\"meimei\">"));
            assert!(def_login.contains("<h1>meimei</h1>"));
            let def_manifest: Value =
                serde_json::from_slice(&raw_asset(&def_web.assets["manifest.webmanifest"])).unwrap();
            assert_eq!(
                (&def_manifest["name"], &def_manifest["short_name"]),
                (&json!(seimei_core::brand::DEFAULT), &json!(seimei_core::brand::DEFAULT))
            );
        }

        // Custom branding with HTML-special characters.
        let (custom, dir_custom) = make(Some("Kuro & <Lab>"));
        assert_eq!(custom.brand, "Kuro & <Lab>");
        let h_custom = body_json(hello(State(custom.clone())).await).await;
        assert_eq!((&h_custom["seimei"], &h_custom["name"]), (&json!(1), &json!("Kuro & <Lab>")));
        assert!(h_custom["harnesses"]["list"][harness::KIND]["models"].is_array());
        assert_eq!(body_json(me(State(custom.clone())).await).await["name"], "Kuro & <Lab>");
        assert_eq!(
            body_json(history(State(custom.clone()), Query(HashMap::new())).await).await["name"],
            "Kuro & <Lab>"
        );
        assert_eq!(body_json(threads::gallery(State(custom.clone())).await).await["items"][0]["from"], "Kuro & <Lab>");
        {
            let custom_web = custom.web.read().unwrap();
            let custom_index = String::from_utf8_lossy(&raw_asset(&custom_web.pages["index.html"])).into_owned();
            let custom_login = String::from_utf8_lossy(&raw_asset(&custom_web.pages["login.html"])).into_owned();
            assert!(custom_index.contains("<title>Kuro &amp; &lt;Lab&gt;</title>"));
            assert!(custom_index.contains("<meta name=\"application-name\" content=\"Kuro &amp; &lt;Lab&gt;\">"));
            assert!(custom_index.contains("<h1 id=\"title\">Kuro &amp; &lt;Lab&gt;</h1>"));
            assert!(custom_index.contains("placeholder=\"Message Kuro &amp; &lt;Lab&gt;\""));
            assert!(custom_login.contains("<h1>Kuro &amp; &lt;Lab&gt;</h1>"));
            let manifest: Value =
                serde_json::from_slice(&raw_asset(&custom_web.assets["manifest.webmanifest"])).unwrap();
            assert_eq!((&manifest["name"], &manifest["short_name"]), (&json!("Kuro & <Lab>"), &json!("Kuro & <Lab>")));
            let sw_raw = raw_asset(&custom_web.assets["sw.js"]);
            let sw = String::from_utf8_lossy(&sw_raw);
            assert!(sw.contains("d.title || \"Kuro & <Lab>\""), "{sw}");
        }
        let resp = export(State(custom.clone()), Method::HEAD, HeaderMap::new()).await;
        let cd = resp.headers().get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap();
        assert!(cd.starts_with("attachment; filename=\"kuro-lab-export-"), "{cd}");

        let _ = std::fs::remove_dir_all(&dir_def);
        let _ = std::fs::remove_dir_all(&dir_custom);
    }

    #[tokio::test]
    async fn custom_theme_config_flows_to_api_and_web_assets() {
        let make = |theme_toml: Option<&str>| {
            let theme =
                theme_toml.map_or_else(Default::default, |s| seimei_core::theme::Config::from_toml_str(s).unwrap());
            test_app("theme", None, theme, |_, _, _| {})
        };

        // Omitted [theme]: no "theme" field in API responses, no custom.json, no seimei-theme meta tag.
        let (def, dir_def) = make(None);
        assert!(body_json(hello(State(def.clone())).await).await.get("theme").is_none());
        assert!(body_json(me(State(def.clone())).await).await.get("theme").is_none());
        assert!(body_json(history(State(def.clone()), Query(HashMap::new())).await).await.get("theme").is_none());
        {
            let def_web = def.web.read().unwrap();
            assert!(!def_web.assets.contains_key("themes/custom.json"));
            assert!(
                !String::from_utf8_lossy(&raw_asset(&def_web.pages["index.html"])).contains("name=\"seimei-theme\"")
            );
            assert!(
                !String::from_utf8_lossy(&raw_asset(&def_web.pages["login.html"])).contains("name=\"seimei-theme\"")
            );
        }

        // Custom [theme]: API exposes full resolved palette; web gets custom.json, meta tag, theme-color, manifest, and CSS vars.
        let (custom, dir_custom) = make(Some(
            r##"
name = "Midnight"
preset = "nord"
mode = "dark"
accent = "#f59"
[dark]
surface = "#101218"
[light]
surface = "#fafbff"
"##,
        ));
        let h = body_json(hello(State(custom.clone())).await).await;
        assert_eq!(h["theme"]["preset"], "custom");
        assert_eq!(h["theme"]["mode"], "dark");
        assert_eq!(h["theme"]["custom"]["name"], "Midnight");
        assert_eq!(h["theme"]["custom"]["dark"]["surface"], "#101218");
        assert_eq!(h["theme"]["custom"]["dark"]["primary"], "#ff5599");
        assert_eq!(h["theme"]["custom"]["light"]["surface"], "#fafbff");
        assert_eq!(body_json(me(State(custom.clone())).await).await["theme"], h["theme"]);
        assert_eq!(body_json(history(State(custom.clone()), Query(HashMap::new())).await).await["theme"], h["theme"]);

        let custom_web = custom.web.read().unwrap();
        let custom_index = String::from_utf8_lossy(&raw_asset(&custom_web.pages["index.html"])).into_owned();
        let custom_login = String::from_utf8_lossy(&raw_asset(&custom_web.pages["login.html"])).into_owned();
        assert!(custom_index.contains("<meta name=\"theme-color\" content=\"#101218\">"));
        assert!(custom_index.contains("<meta name=\"seimei-theme\" content="));
        assert!(custom_login.contains("<meta name=\"seimei-theme\" content="));
        let custom_asset: Value = serde_json::from_slice(&raw_asset(&custom_web.assets["themes/custom.json"])).unwrap();
        assert_eq!(custom_asset["name"], "Midnight");
        assert_eq!(custom_asset["dark"]["surface"], "#101218");
        let manifest: Value = serde_json::from_slice(&raw_asset(&custom_web.assets["manifest.webmanifest"])).unwrap();
        assert_eq!(manifest["background_color"], "#101218");
        assert_eq!(manifest["theme_color"], "#101218");
        let css_raw = raw_asset(&custom_web.assets["style.css"]);
        drop(custom_web);
        let css = String::from_utf8_lossy(&css_raw);
        assert!(css.contains("--surface:#101218;") && css.contains("--primary:#ff5599;"));

        let _ = std::fs::remove_dir_all(&dir_def);
        let _ = std::fs::remove_dir_all(&dir_custom);
    }

    async fn get_raw(port: u16, path: &str, bearer: Option<&str>) -> (u16, HashMap<String, String>, String) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let auth = bearer.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let mut lines = head.lines();
        let code = lines.next().unwrap_or("").split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        (code, headers, body.to_string())
    }

    #[tokio::test]
    async fn artifact_endpoint_enforces_auth_and_strict_sandbox_csp() {
        let dir = std::env::temp_dir().join(format!("seimei-srv-art-{}", seimei_core::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let auth = Arc::new(Auth::new(&dir, "http://localhost"));
        let token = auth.new_session("password", "test", None);
        let push = Push::new(
            events.clone(),
            Some(auth.clone()),
            seimei_core::push::Fcm::new(dir.join("fcm.json")),
            seimei_core::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
            seimei_core::push::Apns::new(dir.join("apns")),
        );
        let plugins = Arc::new(Plugins::load_at(&Default::default(), &dir, "seimei", &[]));
        let app = Arc::new(
            App::new(Setup {
                events,
                auth: Some(auth),
                origins: HashSet::from(["http://localhost".into()]),
                web: None,
                state: dir.clone(),
                push,
                dispatcher: dispatcher::Config::new(&Default::default(), "default", "test", false),
                shikigami: "default".into(),
                terminal: "sh".into(),
                plugins,
                asr: None,
                voice: seimei_core::voice::Config::from_toml(None),
                memory: seimei_core::memory::Config::default(),
                theme: Default::default(),
            })
            .unwrap(),
        );

        let html = "<!doctype html><body><script>window.x=1</script></body>";
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"10\" height=\"10\"/></svg>";
        let (hid, _, _) = app.artifacts.save("html", html.as_bytes()).unwrap();
        let (sid, _, _) = app.artifacts.save("svg", svg.as_bytes()).unwrap();

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router(app)).await;
        });

        // Unauthenticated requests are rejected with 401.
        let (code, _, _) = get_raw(port, &format!("/api/artifacts/{hid}"), None).await;
        assert_eq!(code, 401);

        // Authenticated HTML artifact carries exact strict sandbox CSP and nosniff.
        let (code, hdrs, body) = get_raw(port, &format!("/api/artifacts/{hid}"), Some(&token)).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("text/html; charset=utf-8"));
        assert_eq!(hdrs.get("content-security-policy").map(String::as_str), Some(SANDBOX_CSP));
        assert_eq!(hdrs.get("x-content-type-options").map(String::as_str), Some("nosniff"));
        assert_eq!(hdrs.get("referrer-policy").map(String::as_str), Some("no-referrer"));
        assert_eq!(body, html);

        // Authenticated SVG artifact with ?download=1 returns attachment disposition and strict CSP.
        let (code, hdrs, body) =
            get_raw(port, &format!("/api/artifacts/{sid}?download=1&name=My%20Chart"), Some(&token)).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("image/svg+xml; charset=utf-8"));
        assert_eq!(hdrs.get("content-security-policy").map(String::as_str), Some(SANDBOX_CSP));
        assert_eq!(hdrs.get("content-disposition").map(String::as_str), Some("attachment; filename=\"My Chart.svg\""));
        assert_eq!(body, svg);

        // Missing or invalid id returns 404.
        let (code, _, _) = get_raw(port, "/api/artifacts/not-a-valid-id", Some(&token)).await;
        assert_eq!(code, 404);

        // Regular routes still receive the app shell CSP.
        let (code, hdrs, _) = get_raw(port, "/api/hello", None).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-security-policy").map(String::as_str), Some(CSP));

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn req_raw(
        port: u16,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        extra: &[(&str, &str)],
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
        if let Some(t) = bearer {
            req.push_str(&format!("Authorization: Bearer {t}\r\n"));
        }
        for (k, v) in extra {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len());
        let head = String::from_utf8_lossy(&raw[..split]);
        let body = if split + 4 <= raw.len() { raw[split + 4..].to_vec() } else { Vec::new() };
        let mut lines = head.lines();
        let code = lines.next().unwrap_or("").split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        (code, headers, body)
    }

    #[test]
    fn byte_range_and_audio_mime_parsing() {
        assert_eq!(audio_mime("mix.FLAC"), Some("audio/flac"));
        assert_eq!(audio_mime("track.mp3"), Some("audio/mpeg"));
        assert_eq!(audio_mime("voice.wav"), Some("audio/wav"));
        assert_eq!(audio_mime("clip.m4a"), Some("audio/mp4"));
        assert_eq!(audio_mime("stream.aac"), Some("audio/aac"));
        assert_eq!(audio_mime("song.ogg"), Some("audio/ogg"));
        assert_eq!(audio_mime("song.oga"), Some("audio/ogg"));
        assert_eq!(audio_mime("note.opus"), Some("audio/opus"));
        assert_eq!(audio_mime("page.html"), None);
        assert_eq!(audio_mime("noext"), None);

        assert_eq!(parse_byte_range("bytes=0-1", 100), ByteRange::Partial(0, 1));
        assert_eq!(parse_byte_range("bytes=0-", 100), ByteRange::Partial(0, 99));
        assert_eq!(parse_byte_range("bytes=50-999", 100), ByteRange::Partial(50, 99));
        assert_eq!(parse_byte_range("bytes=-10", 100), ByteRange::Partial(90, 99));
        assert_eq!(parse_byte_range("bytes=-500", 100), ByteRange::Partial(0, 99));
        assert_eq!(parse_byte_range("bytes=100-", 100), ByteRange::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=20-10", 100), ByteRange::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=-0", 100), ByteRange::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=0-0", 0), ByteRange::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=0-1, 4-5", 100), ByteRange::Full);
        assert_eq!(parse_byte_range("items=0-5", 100), ByteRange::Full);
    }

    #[tokio::test]
    async fn uploaded_audio_supports_mime_types_ranges_and_safe_non_audio() {
        let dir = std::env::temp_dir().join(format!("seimei-srv-audio-{}", seimei_core::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let auth = Arc::new(Auth::new(&dir, "http://localhost"));
        let token = auth.new_session("password", "test", None);
        let push = Push::new(
            events.clone(),
            Some(auth.clone()),
            seimei_core::push::Fcm::new(dir.join("fcm.json")),
            seimei_core::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
            seimei_core::push::Apns::new(dir.join("apns")),
        );
        let plugins = Arc::new(Plugins::load_at(&Default::default(), &dir, "seimei", &[]));
        let app = Arc::new(
            App::new(Setup {
                events,
                auth: Some(auth),
                origins: HashSet::from(["http://localhost".into()]),
                web: None,
                state: dir.clone(),
                push,
                dispatcher: dispatcher::Config::new(&Default::default(), "default", "test", false),
                shikigami: "default".into(),
                terminal: "sh".into(),
                plugins,
                asr: None,
                voice: seimei_core::voice::Config::from_toml(None),
                memory: seimei_core::memory::Config::default(),
                theme: Default::default(),
            })
            .unwrap(),
        );

        let payload: Vec<u8> = (0u8..=25).collect();
        let flac_id = app.uploads.save_bytes("render.flac", &payload).unwrap()["id"].as_str().unwrap().to_string();
        let mp3_id = app.uploads.save_bytes("mix.mp3", &payload).unwrap()["id"].as_str().unwrap().to_string();
        let html_id = app.uploads.save_bytes("evil.html", b"<script>alert(1)</script>").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router(app)).await;
        });

        // Unauthenticated requests are rejected with 401.
        let (code, _, _) = req_raw(port, "GET", &format!("/api/uploads/{flac_id}"), None, &[]).await;
        assert_eq!(code, 401);

        // Full GET returns accurate audio MIME, inline disposition, and Accept-Ranges.
        let (code, hdrs, body) = req_raw(port, "GET", &format!("/api/uploads/{flac_id}"), Some(&token), &[]).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("audio/flac"));
        assert_eq!(hdrs.get("accept-ranges").map(String::as_str), Some("bytes"));
        assert_eq!(hdrs.get("content-length").map(String::as_str), Some("26"));
        assert!(hdrs.get("content-disposition").is_some_and(|v| v.starts_with("inline;")));
        assert_eq!(body, payload);

        // Safari-style probe Range: bytes=0-1 returns 206 Partial Content with exact 2-byte slice.
        let (code, hdrs, body) =
            req_raw(port, "GET", &format!("/api/uploads/{flac_id}"), Some(&token), &[("Range", "bytes=0-1")]).await;
        assert_eq!(code, 206);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("audio/flac"));
        assert_eq!(hdrs.get("accept-ranges").map(String::as_str), Some("bytes"));
        assert_eq!(hdrs.get("content-range").map(String::as_str), Some("bytes 0-1/26"));
        assert_eq!(hdrs.get("content-length").map(String::as_str), Some("2"));
        assert_eq!(body, &payload[0..2]);

        // Open-ended range and suffix range return accurate partial slices.
        let (code, hdrs, body) =
            req_raw(port, "GET", &format!("/api/uploads/{mp3_id}"), Some(&token), &[("Range", "bytes=20-")]).await;
        assert_eq!(code, 206);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("audio/mpeg"));
        assert_eq!(hdrs.get("content-range").map(String::as_str), Some("bytes 20-25/26"));
        assert_eq!(body, &payload[20..]);

        let (code, hdrs, body) =
            req_raw(port, "GET", &format!("/api/uploads/{mp3_id}"), Some(&token), &[("Range", "bytes=-4")]).await;
        assert_eq!(code, 206);
        assert_eq!(hdrs.get("content-range").map(String::as_str), Some("bytes 22-25/26"));
        assert_eq!(body, &payload[22..]);

        // Unsatisfiable range returns 416 with total length.
        let (code, hdrs, body) =
            req_raw(port, "GET", &format!("/api/uploads/{flac_id}"), Some(&token), &[("Range", "bytes=999-")]).await;
        assert_eq!(code, 416);
        assert_eq!(hdrs.get("content-range").map(String::as_str), Some("bytes */26"));
        assert!(body.is_empty());

        // HEAD returns headers and content-length with an empty body.
        let (code, hdrs, body) = req_raw(port, "HEAD", &format!("/api/uploads/{flac_id}"), Some(&token), &[]).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("audio/flac"));
        assert_eq!(hdrs.get("content-length").map(String::as_str), Some("26"));
        assert!(body.is_empty());

        // ?download=1 forces attachment disposition while preserving audio MIME.
        let (code, hdrs, _) =
            req_raw(port, "GET", &format!("/api/uploads/{flac_id}?download=1"), Some(&token), &[]).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("audio/flac"));
        assert!(hdrs.get("content-disposition").is_some_and(|v| v.starts_with("attachment;")));

        // Untrusted non-audio uploads remain application/octet-stream attachments.
        let (code, hdrs, _) = req_raw(port, "GET", &format!("/api/uploads/{html_id}"), Some(&token), &[]).await;
        assert_eq!(code, 200);
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("application/octet-stream"));
        assert!(hdrs.get("content-disposition").is_some_and(|v| v.starts_with("attachment;")));

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stream_events_emits_reset_when_cursor_overflows_or_exceeds_head() {
        let (app, dir) = test_app("sse-reset", None, Default::default(), |_, events, _| {
            for i in 1..=(STREAM_REPLAY_CAP as i64 + 5) {
                let _ = events.add(json!({"type": "user", "text": format!("msg {i}")}));
            }
        });
        let (tx, mut rx) = mpsc::channel(STREAM_REPLAY_CAP + 32);
        let (mut frames, guard) = app.sse.subscribe();
        let app_clone = app.clone();
        let task = tokio::spawn(async move {
            let _guard = guard;
            stream_events(&app_clone, &HeaderMap::new(), &mut frames, &tx, 1).await;
        });
        let first = rx.recv().await.unwrap().unwrap();
        assert_eq!(first, Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n"));
        let second = rx.recv().await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&second).starts_with("id: 6\n"), "got: {:?}", second);
        task.abort();

        // Cursor ahead of log head also emits reset before replaying the head tail.
        let (tx2, mut rx2) = mpsc::channel(STREAM_REPLAY_CAP + 32);
        let (mut frames2, guard2) = app.sse.subscribe();
        let app_clone2 = app.clone();
        let task2 = tokio::spawn(async move {
            let _guard = guard2;
            stream_events(&app_clone2, &HeaderMap::new(), &mut frames2, &tx2, 999_999).await;
        });
        let first2 = rx2.recv().await.unwrap().unwrap();
        assert_eq!(first2, Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n"));
        task2.abort();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sse_frames_once_and_swarm_snapshots_keep_the_full_board() {
        let (app, dir) = test_app("sse-frame", None, Default::default(), |_, _, _| {});
        let swarm = app.swarms.create("board", "goal", "/tmp", None).unwrap();

        let (mut f1, g1) = app.sse.subscribe();
        let (mut f2, g2) = app.sse.subscribe();
        let (swarm, _) = app.swarms.post(&swarm.id, "coordinator", "hello board", vec![]).unwrap();
        let mut saw_swarms = false;
        for _ in 0..4 {
            let first = tokio::time::timeout(Duration::from_secs(2), f1.recv()).await.unwrap().unwrap();
            let second = tokio::time::timeout(Duration::from_secs(2), f2.recv()).await.unwrap().unwrap();
            assert_eq!(first.id, second.id);
            assert_eq!(first.bytes, second.bytes);
            assert_eq!(first.bytes.as_ptr(), second.bytes.as_ptr(), "both streams share one pre-framed buffer");
            let text = String::from_utf8_lossy(&first.bytes);
            if text.contains("\"type\":\"swarms\"") {
                assert!(text.contains("\"board\":["), "SSE swarm snapshot keeps its board: {text}");
                assert!(text.contains("hello board"), "{text}");
                saw_swarms = true;
                break;
            }
        }
        assert!(saw_swarms, "a swarms snapshot reaches every subscriber");
        drop((g1, g2));

        let hist = body_json(history(State(app.clone()), Query([("limit".into(), "10".into())].into())).await).await;
        let rows = hist["swarms"].as_array().unwrap();
        let row = rows.iter().find(|r| r["id"] == swarm.id).unwrap();
        assert_eq!(row["board"].as_array().unwrap().len(), 1, "history keeps the board: {row}");
        assert_eq!(row["board"][0]["text"], "hello board");

        let listed = body_json(swarms::list(State(app.clone())).await).await;
        let row = listed["swarms"].as_array().unwrap().iter().find(|r| r["id"] == swarm.id).unwrap();
        assert_eq!(row["board"].as_array().unwrap().len(), 1, "swarm list keeps the board: {row}");

        let detail = body_json(swarms::get(State(app), UrlPath(swarm.id.clone())).await.unwrap()).await;
        assert_eq!(detail["board"].as_array().unwrap().len(), 1);
        assert_eq!(detail["board"][0]["text"], "hello board");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn upload_streams_to_the_blocking_writer_and_returns_its_info() {
        let (app, dir) = test_app("upload-offload", None, Default::default(), |_, _, _| {});
        let body = Bytes::from(vec![7u8; 100_000]);
        let req = Request::builder()
            .method("POST")
            .uri("/api/upload?name=blob.bin")
            .header("content-type", "application/octet-stream")
            .body(Body::from(body))
            .unwrap();
        let resp = upload(State(app.clone()), Query([("name".into(), "blob.bin".into())].into()), req).await;
        let v = body_json(resp).await;
        assert_eq!(v["name"], "blob.bin");
        assert_eq!(v["size"], 100_000);
        let id = v["id"].as_str().unwrap().to_string();
        assert_eq!(app.uploads.info(&id).unwrap()["size"], 100_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
