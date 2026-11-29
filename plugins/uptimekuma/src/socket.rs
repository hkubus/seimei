//! Just enough of Socket.IO v4 for Uptime Kuma's API, which its web page uses: Engine.IO v4 text packets over a
//! WebSocket, with events and acks on the default namespace. A reader task answers Kuma's pings, keeps what Kuma
//! pushes, and hands each ack to the call that waits for it.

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
        let ws = tokio::time::timeout(wait, Socket::open(url, tls)).await.map_err(|_| late)??;
        let s = Socket::start(ws, wait);
        let r = s.send("login", vec![json!({"username": user, "password": password, "token": ""})]).await?;
        if flag(&r["tokenRequired"]) {
            return Err("Uptime Kuma asks this login for a 2FA code, which seimei can't give. Turn 2FA off in Kuma (Settings, Security) for seimei to change monitors.".into());
        }
        if r["ok"] != true {
            let said = as_text(&r["msg"]);
            let said: String = said.trim().trim_end_matches('.').chars().take(300).collect();
            let why = Some(said).filter(|m| !m.is_empty()).unwrap_or("no reason given".into());
            return Err(format!(
                "Uptime Kuma refused the login: {why}. Check username and password_file in [plugins.uptimekuma]."
            ));
        }
        // Kuma pushes the monitor list after a login; asking again waits until it has.
        s.emit("getMonitorList", vec![]).await?;
        Ok(s)
    }

    /// The WebSocket, once Engine.IO opened and Socket.IO connected to the default namespace.
    async fn open(url: &str, tls: native_tls::TlsConnector) -> Result<Ws, String> {
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let connector = Some(Connector::NativeTls(tls));
        let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(url, Some(config), true, connector)
            .await
            .map_err(|e| format!("Cannot reach Uptime Kuma: {e}"))?;
        loop {
            let t = match ws.next().await {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(Message::Close(_))) | None => return Err(CLOSED.into()),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(format!("Cannot reach Uptime Kuma: {e}")),
            };
            let t = t.as_str();
            let reply = match t {
                _ if t.starts_with("40") => return Ok(ws),
                _ if t.starts_with("44") => {
                    let said: Value = serde_json::from_str(&t[2..]).unwrap_or(Value::Null);
                    let said = Some(as_text(&said["message"])).filter(|m| !m.is_empty()).unwrap_or("no".into());
                    return Err(format!("Uptime Kuma refused the connection: {said}."));
                }
                _ if t.starts_with('0') => "40",
                "2" => "3",
                _ if t.starts_with('1') || t.starts_with("41") => return Err(CLOSED.into()),
                _ => continue,
            };
            ws.send(Message::text(reply)).await.map_err(|e| format!("Cannot reach Uptime Kuma: {e}"))?;
        }
    }

    /// Hands the connection to a reader task, which ends when the connection does or no call used it for IDLE.
    fn start(mut ws: Ws, wait: Duration) -> Socket {
        let (out, mut rx) = mpsc::unbounded_channel::<String>();
        let acks: Arc<Acks> = Arc::default();
        let pushed: Arc<Mutex<Pushed>> = Arc::default();
        let used = Arc::new(Mutex::new(Instant::now()));
        let open = Arc::new(AtomicBool::new(true));
        let (a, p, u, o) = (acks.clone(), pushed.clone(), used.clone(), open.clone());
        tokio::spawn(async move {
            loop {
                // At least a second ahead: while a call waits for its ack, the connection is not idle.
                let idle_at = (*u.lock().unwrap() + IDLE).max(Instant::now() + Duration::from_secs(1));
                tokio::select! {
                    msg = ws.next() => match msg {
                        Some(Ok(Message::Text(t))) => {
                            if !packet(t.as_str(), &mut ws, &a, &p).await {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        Some(Ok(_)) => {}
                    },
                    s = rx.recv() => {
                        let Some(s) = s else { break };
                        if ws.send(Message::text(s)).await.is_err() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep_until(idle_at.into()) => {
                        if a.lock().unwrap().is_empty() && u.lock().unwrap().elapsed() >= IDLE {
                            break;
                        }
                    }
                }
            }
            o.store(false, Ordering::SeqCst);
            // The calls still waiting hear that it closed.
            a.lock().unwrap().clear();
            let _ = ws.close(None).await;
        });
        Socket { out, acks, next: AtomicU64::new(0), pushed, used, open, wait }
    }

    /// Whether a call can still use it: open, and used recently enough that it won't close under the call.
    pub fn fresh(&self) -> bool {
        self.open.load(Ordering::SeqCst) && self.used.lock().unwrap().elapsed() + Duration::from_secs(5) < IDLE
    }

    fn touch(&self) {
        *self.used.lock().unwrap() = Instant::now();
    }

    /// Emits `event` with `args` and waits for Kuma's ack: its first argument.
    async fn send(&self, event: &str, args: Vec<Value>) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.acks.lock().unwrap().insert(id, tx);
        self.touch();
        let mut packet = vec![json!(event)];
        packet.extend(args);
        if self.out.send(format!("42{id}{}", Value::Array(packet))).is_err() {
            self.acks.lock().unwrap().remove(&id);
            return Err(CLOSED.into());
        }
        let reply = tokio::time::timeout(self.wait, rx).await;
        self.acks.lock().unwrap().remove(&id);
        self.touch();
        match reply {
            Err(_) => Err(format!("Uptime Kuma did not answer {event} within {:?}", self.wait)),
            Ok(Err(_)) => Err(CLOSED.into()),
            Ok(Ok(r)) => Ok(r),
        }
    }

    /// As send, and Kuma's message as the error when its answer is not ok.
    pub async fn emit(&self, event: &str, args: Vec<Value>) -> Result<Value, String> {
        let r = self.send(event, args).await?;
        if r["ok"] == false {
            let why = Some(as_text(&r["msg"])).filter(|m| !m.is_empty()).unwrap_or("no".into());
            return Err(format!("Uptime Kuma said: {}", why.chars().take(300).collect::<String>()));
        }
        Ok(r)
    }
}

/// One packet from Kuma. False: the connection ends.
async fn packet(t: &str, ws: &mut Ws, acks: &Acks, pushed: &Mutex<Pushed>) -> bool {
    if t == "2" {
        return ws.send(Message::text("3")).await.is_ok();
    }
    if t.starts_with('1') || t.starts_with("41") {
        return false;
    }
    let (kind, rest) = match t.strip_prefix('4').and_then(|r| r.char_indices().next().map(|(_, c)| (c, &r[1..]))) {
        Some(p) => p,
        None => return true,
    };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    let body: Value = serde_json::from_str(&rest[digits..]).unwrap_or(json!([]));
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
