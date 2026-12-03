//! Just enough of Socket.IO v4 for Uptime Kuma's API: Engine.IO v4 text packets over a WebSocket, with events and acks.
//! A reader task answers Kuma's pings, keeps what Kuma pushes, and hands each ack to the call that waits for it.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use seimei_core::plugins::int;
use seimei_core::util::{as_text, flag};

/// The most of one message that is read.
const MAX_MESSAGE: usize = 16 << 20;
/// A connection no call used for this long closes. Kuma allows 20 logins a minute, so calls close together share one.
pub const IDLE: Duration = Duration::from_secs(30);
/// How long the reader waits for the close to go out.
const CLOSING: Duration = Duration::from_secs(1);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Acks = Mutex<HashMap<u64, oneshot::Sender<Value>>>;

const CLOSED: &str = "Uptime Kuma's connection closed.";

/// What Kuma pushed since the login, kept as it last sent it.
#[derive(Default)]
pub struct Pushed {
    pub monitors: BTreeMap<i64, Value>,
    pub pages: Vec<Value>,
    pub notifications: Vec<Value>,
    pub proxies: Vec<Value>,
    /// Kuma's version, like "1.23.16": the info it sends a login.
    pub version: String,
}

/// One logged-in connection to Kuma.
pub struct Socket {
    out: mpsc::UnboundedSender<String>,
    acks: Arc<Acks>,
    next: AtomicU64,
    pub pushed: Arc<Mutex<Pushed>>,
    used: Arc<Mutex<Instant>>,
    open: Arc<AtomicBool>,
    /// How long one answer may take.
    wait: Duration,
}

/// Kuma's message in an answer, on one line. Kuma 2 sends some as keys of its translations.
fn message(r: &Value) -> String {
    let said = as_text(&r["msg"]);
    let plain = match said.as_str() {
        "authIncorrectCreds" => "Incorrect username or password",
        "authInvalidToken" => "Invalid token",
        "authUserInactiveOrDeleted" => "The user is inactive or deleted",
        other => other,
    };
    let plain: String = plain.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
    plain.trim().trim_end_matches('.').to_string()
}

impl Socket {
    /// Connects to `url` (ws:// or wss://, ending in /socket.io/), logs in and reads the monitor list.
    pub async fn connect(
        url: &str,
        tls: native_tls::TlsConnector,
        user: &str,
        password: &str,
        wait: Duration,
    ) -> Result<Socket, String> {
        let late = format!("Uptime Kuma did not answer within {wait:?}");
        let (ws, quiet) = tokio::time::timeout(wait, Socket::open(url, tls)).await.map_err(|_| late)??;
        let s = Socket::start(ws, quiet, wait);
        let r = s.send("login", vec![json!({"username": user, "password": password, "token": ""})]).await?;
        if flag(&r["tokenRequired"]) {
            return Err("Uptime Kuma asks this login for a 2FA code, which seimei can't give. Turn 2FA off in Kuma (Settings, Security) for seimei to change monitors.".into());
        }
        if r["ok"] != true {
            let why = Some(message(&r)).filter(|m| !m.is_empty()).unwrap_or("no reason given".into());
            return Err(format!(
                "Uptime Kuma refused the login: {why}. Check username and password_file in [plugins.uptimekuma]."
            ));
        }
        // Kuma pushes the monitor list after a login; asking again waits until it has.
        s.emit("getMonitorList", vec![]).await?;
        Ok(s)
    }

    /// The WebSocket once Socket.IO connected, and how long Kuma may go without a ping: its interval and timeout.
    async fn open(url: &str, tls: native_tls::TlsConnector) -> Result<(Ws, Duration), String> {
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let connector = Some(Connector::NativeTls(tls));
        let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(url, Some(config), true, connector)
            .await
            .map_err(|e| format!("Cannot reach Uptime Kuma: {e}"))?;
        let mut quiet = Duration::from_secs(45);
        loop {
            let t = match ws.next().await {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(Message::Close(_))) | None => return Err(CLOSED.into()),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(format!("Cannot reach Uptime Kuma: {e}")),
            };
            let t = t.as_str();
            let reply = match t {
                _ if t.starts_with("40") => return Ok((ws, quiet)),
                _ if t.starts_with("44") => {
                    let said: Value = serde_json::from_str(&t[2..]).unwrap_or(Value::Null);
                    let said = Some(as_text(&said["message"])).filter(|m| !m.is_empty()).unwrap_or("no".into());
                    let said: String = said.chars().filter(|c| !c.is_control()).take(300).collect();
                    return Err(format!("Uptime Kuma refused the connection: {said}."));
                }
                _ if t.starts_with('0') => {
                    let o: Value = serde_json::from_str(&t[1..]).unwrap_or(Value::Null);
                    let ms = o["pingInterval"].as_u64().unwrap_or(25_000) + o["pingTimeout"].as_u64().unwrap_or(20_000);
                    quiet = Duration::from_millis(ms.clamp(5_000, 300_000));
                    "40"
                }
                "2" => "3",
                _ if t.starts_with('1') || t.starts_with("41") => return Err(CLOSED.into()),
                _ => continue,
            };
            ws.send(Message::text(reply)).await.map_err(|e| format!("Cannot reach Uptime Kuma: {e}"))?;
        }
    }

    /// Hands the connection to a reader task, which ends when the connection does, Kuma goes quiet, or no call used it for IDLE.
    fn start(ws: Ws, quiet: Duration, wait: Duration) -> Socket {
        let (out, rx) = mpsc::unbounded_channel::<String>();
        let acks: Arc<Acks> = Arc::default();
        let pushed: Arc<Mutex<Pushed>> = Arc::default();
        let used = Arc::new(Mutex::new(Instant::now()));
        let open = Arc::new(AtomicBool::new(true));
        let end = Ending { open: open.clone(), acks: acks.clone(), rx };
        tokio::spawn(read(ws, end, pushed.clone(), used.clone(), quiet, wait));
        Socket { out, acks, next: AtomicU64::new(0), pushed, used, open, wait }
    }

    /// Whether a call can still use it: open, and used recently enough that it won't close under the call.
    pub fn fresh(&self) -> bool {
        self.open.load(Ordering::SeqCst) && self.used.lock().unwrap().elapsed() + Duration::from_secs(5) < IDLE
    }

    /// Emits `event` with `args` and waits for Kuma's ack: its first argument. A late answer or a send that fails closes it.
    async fn send(&self, event: &str, args: Vec<Value>) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.acks.lock().unwrap().insert(id, tx);
        let mut packet = vec![json!(event)];
        packet.extend(args);
        let got = match self.out.send(format!("42{id}{}", Value::Array(packet))) {
            Ok(()) => Some(tokio::time::timeout(self.wait, rx).await),
            Err(_) => None,
        };
        self.acks.lock().unwrap().remove(&id);
        if let Some(Ok(Ok(r))) = got {
            *self.used.lock().unwrap() = Instant::now();
            return Ok(r);
        }
        self.open.store(false, Ordering::SeqCst);
        match got {
            Some(Err(_)) => Err(format!("Uptime Kuma did not answer {event} within {:?}", self.wait)),
            _ => Err(CLOSED.into()),
        }
    }

    /// As send, and Kuma's message as the error when its answer is not ok.
    pub async fn emit(&self, event: &str, args: Vec<Value>) -> Result<Value, String> {
        let r = self.send(event, args).await?;
        if r["ok"] == false {
            let why = Some(message(&r)).filter(|m| !m.is_empty()).unwrap_or("no reason given".into());
            return Err(format!("Uptime Kuma said: {why}."));
        }
        Ok(r)
    }
}

/// Ends the socket however the reader ends, a panic too: first no call can send, then each call still waiting hears it closed.
struct Ending {
    open: Arc<AtomicBool>,
    acks: Arc<Acks>,
    rx: mpsc::UnboundedReceiver<String>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
        self.rx.close();
        self.acks.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// The reader task: Kuma's packets in, the calls' packets out.
async fn read(
    mut ws: Ws,
    mut end: Ending,
    pushed: Arc<Mutex<Pushed>>,
    used: Arc<Mutex<Instant>>,
    quiet: Duration,
    wait: Duration,
) {
    let mut heard = Instant::now();
    loop {
        // At least a second ahead: while a call waits for its ack, the connection is not idle.
        let idle_at = (*used.lock().unwrap() + IDLE).max(Instant::now() + Duration::from_secs(1));
        tokio::select! {
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(t))) => {
                    heard = Instant::now();
                    if !packet(t.as_str(), &mut ws, &end.acks, &pushed, wait).await {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => heard = Instant::now(),
            },
            s = end.rx.recv() => {
                let Some(s) = s else { break };
                if !sent(&mut ws, Message::text(s), wait).await {
                    break;
                }
            }
            _ = tokio::time::sleep_until(idle_at.min(heard + quiet).into()) => {
                // Engine.IO: no ping within Kuma's interval and timeout means the connection is gone.
                if heard.elapsed() >= quiet {
                    break;
                }
                if end.acks.lock().unwrap().is_empty() && used.lock().unwrap().elapsed() >= IDLE {
                    break;
                }
            }
        }
    }
    drop(end);
    *pushed.lock().unwrap() = Pushed::default();
    let _ = tokio::time::timeout(CLOSING, ws.close(None)).await;
}

/// Sends `m` within `wait`: a Kuma that stops reading ends the connection.
async fn sent(ws: &mut Ws, m: Message, wait: Duration) -> bool {
    matches!(tokio::time::timeout(wait, ws.send(m)).await, Ok(Ok(())))
}

/// One packet from Kuma. False: the connection ends.
async fn packet(t: &str, ws: &mut Ws, acks: &Acks, pushed: &Mutex<Pushed>, wait: Duration) -> bool {
    if t == "2" {
        return sent(ws, Message::text("3"), wait).await;
    }
    if t.starts_with('1') || t.starts_with("41") {
        return false;
    }
    let Some(r) = t.strip_prefix('4') else { return true };
    let mut chars = r.chars();
    let Some(kind) = chars.next() else { return true };
    let rest = chars.as_str();
    // ASCII digits: their count is their length in bytes.
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    let payload = &rest[digits..];
    if kind == '2' && skip_event(payload) {
        return true;
    }
    let body: Value = serde_json::from_str(payload).unwrap_or(json!([]));
    match kind {
        '3' => {
            let waiting = rest[..digits].parse().ok().and_then(|id: u64| acks.lock().unwrap().remove(&id));
            if let Some(tx) = waiting {
                let _ = tx.send(body[0].clone());
            }
        }
        '2' => event(&as_text(&body[0]), &body[1], pushed),
        _ => {}
    }
    true
}

/// Skip Socket.IO events we ignore (like multi-MB heartbeatList payloads) before JSON parsing.
fn skip_event(payload: &str) -> bool {
    let Some(after) = payload.trim_start().strip_prefix("[\"") else { return false };
    let Some(end) = after.find('"') else { return false };
    let name = &after[..end];
    if name.contains('\\') {
        return false;
    }
    !matches!(
        name,
        "monitorList"
            | "updateMonitorIntoList"
            | "deleteMonitorFromList"
            | "statusPageList"
            | "notificationList"
            | "proxyList"
            | "info"
    )
}

/// What Kuma pushes: its lists, which it sends whole or one monitor at a time.
fn event(name: &str, data: &Value, pushed: &Mutex<Pushed>) {
    let values = |v: &Value| -> Vec<Value> {
        match v {
            Value::Object(o) => o.values().cloned().collect(),
            Value::Array(a) => a.clone(),
            _ => vec![],
        }
    };
    let mut p = pushed.lock().unwrap();
    match name {
        "monitorList" => p.monitors = values(data).into_iter().filter_map(|m| Some((m["id"].as_i64()?, m))).collect(),
        "updateMonitorIntoList" => {
            for m in values(data) {
                if let Some(id) = m["id"].as_i64() {
                    p.monitors.insert(id, m);
                }
            }
        }
        "deleteMonitorFromList" => {
            if let Ok(id) = int(data) {
                p.monitors.remove(&id);
            }
        }
        "statusPageList" => p.pages = values(data),
        "notificationList" => p.notifications = values(data),
        "proxyList" => p.proxies = values(data),
        "info" if data["version"].is_string() => p.version = as_text(&data["version"]),
        _ => {}
    }
}
