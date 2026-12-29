//! The computer plugin: the user's other computers through the seimei desktop app, which connects to GET /api/plugins/computer/ws with its device login.
//! Its tools run inside seimei, which holds each computer's connection; `seimei plugin computer` forwards each call.
//! run and clipboard_read need the user's card each time. The app enforces its own switches and stop key whatever seimei sends.
//!
//! Frames are JSON text: {"id", "op", "args"} to the app and {"id", "ok", "result" | "error"} back, {"event": "halt"} out and {"event": "stop"} in.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::net::{TcpStream, UdpSocket};
use tokio::process::Command;
use tokio::sync::oneshot;

use seimei_core::approvals::DETAIL;
use seimei_core::files::{Files, sniff};
use seimei_core::paths::expand;
use seimei_core::plugins::{Builtin, Factory, Fut, Host, Peer, Session, int, shot_file, strip};
use seimei_core::tools::text;
use seimei_core::util::{as_text, b64, b64_decode, chars, flag, now};

/// What the input tools say while the stop key holds them back, and what the dispatcher hears.
pub const BLOCKED: &str = "Computer input is blocked for a minute: do not drive the computers again until they say so.";
pub const NONE: &str =
    "No computer is connected. Install the seimei desktop app on one and pair it with a code from `seimei pair`.";
/// The tools that drive a computer: the stop key blocks them.
const INPUT: [&str; 8] = ["click", "drag", "scroll", "type_text", "press_keys", "clipboard_write", "open_url", "run"];
/// run's text is cut to this many characters.
const RUN_MAX: usize = 30000;
/// Maximum seconds wake or unlock may wait for a machine to come online.
const WAIT_MAX: i64 = 180;
/// Default broadcast address and port for Wake-on-LAN magic packets.
const DEFAULT_BROADCAST: IpAddr = IpAddr::V4(Ipv4Addr::BROADCAST);
const DEFAULT_WOL_PORT: u16 = 9;
/// Default SSH port and unlock command for [plugins.computer.machines.<name>].
const DEFAULT_SSH_PORT: u16 = 22;
const DEFAULT_UNLOCK_CMD: &str = "loginctl unlock-sessions";
/// Timeout for the SSH unlock command itself.
const SSH_TIMEOUT: Duration = Duration::from_secs(30);

pub const PLUGIN: Factory = Factory {
    name: "computer",
    what: "other computers through the seimei desktop app: screen, mouse, keyboard, windows, clipboard, commands",
    needs: "the seimei desktop app, paired, on each computer",
    // What it needs is on the other computers, not here.
    found: || false,
    manifest: include_str!("../plugin.toml"),
    prompt: include_str!("../prompt.md"),
    spec: include_str!("../tools.json"),
    hosted: true,
    make: |cfg, state| Ok(Arc::new(Computer::from_config(cfg, state)?)),
};

/// Static per-machine settings from [plugins.computer.machines.<name>] for Wake-on-LAN and SSH unlock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineConfig {
    pub name: String,
    pub mac: Option<[u8; 6]>,
    pub broadcast: IpAddr,
    pub wol_port: u16,
    pub ssh_host: Option<String>,
    pub ssh_user: Option<String>,
    pub ssh_port: u16,
    pub ssh_identity: Option<PathBuf>,
    pub unlock_cmd: String,
}

impl MachineConfig {
    pub fn has_wol(&self) -> bool {
        self.mac.is_some()
    }

    pub fn has_unlock(&self) -> bool {
        self.ssh_host.is_some()
    }
}

/// Parses a MAC address separated by `:` or `-` (six two-digit hex octets).
pub fn parse_mac(text: &str) -> Result<[u8; 6], String> {
    let s = text.trim();
    let sep = if s.contains(':') && !s.contains('-') {
        ':'
    } else if s.contains('-') && !s.contains(':') {
        '-'
    } else {
        return Err(format!("invalid MAC address {text:?}: expected six hex octets separated by ':' or '-'"));
    };
    let parts: Vec<&str> = s.split(sep).collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(format!("invalid MAC address {text:?}: expected six hex octets separated by ':' or '-'"));
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16)
            .map_err(|_| format!("invalid MAC address {text:?}: expected six hex octets separated by ':' or '-'"))?;
    }
    Ok(out)
}

/// Builds a 102-byte Wake-on-LAN magic packet: six 0xFF bytes followed by 16 copies of the MAC address.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut pkt = [0u8; 102];
    pkt[..6].fill(0xff);
    for i in 0..16 {
        let start = 6 + i * 6;
        pkt[start..start + 6].copy_from_slice(&mac);
    }
    pkt
}

/// Parses an optional port field (1..=65535) from a machine config table.
fn parse_port(tbl: &toml::Table, machine: &str, key: &str, default: u16) -> Result<u16, String> {
    let Some(val) = tbl.get(key) else { return Ok(default) };
    let n =
        val.as_integer().ok_or_else(|| format!("[plugins.computer.machines.{machine}] {key} must be an integer"))?;
    if !(1..=65535).contains(&n) {
        return Err(format!("[plugins.computer.machines.{machine}] {key} must be between 1 and 65535"));
    }
    Ok(n as u16)
}

/// Parses an optional non-empty string field from a machine config table.
fn parse_opt_str(tbl: &toml::Table, machine: &str, key: &str) -> Result<Option<String>, String> {
    let Some(val) = tbl.get(key) else { return Ok(None) };
    let s = val.as_str().ok_or_else(|| format!("[plugins.computer.machines.{machine}] {key} must be a string"))?.trim();
    if s.is_empty() { Ok(None) } else { Ok(Some(s.to_string())) }
}

/// Rejects tokens that could smuggle SSH options or control characters.
fn check_ssh_token(machine: &str, key: &str, value: &str) -> Result<(), String> {
    if value.starts_with('-') || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "[plugins.computer.machines.{machine}] {key} must not start with '-' or contain whitespace"
        ));
    }
    Ok(())
}

/// Parses `[plugins.computer.machines.<name>]` entries from `[plugins.computer]`.
pub fn parse_machines(cfg: &toml::Table) -> Result<Vec<MachineConfig>, String> {
    let Some(raw) = cfg.get("machines") else { return Ok(vec![]) };
    let tbl = raw.as_table().ok_or("[plugins.computer.machines] must be a table")?;
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(tbl.len());
    for (name, val) in tbl {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("[plugins.computer.machines] machine name cannot be empty".into());
        }
        let low = trimmed.to_lowercase();
        if !seen.insert(low) {
            return Err(format!("[plugins.computer.machines] duplicate machine name {trimmed:?}"));
        }
        let m = val.as_table().ok_or_else(|| format!("[plugins.computer.machines.{trimmed}] must be a table"))?;
        let mac = match parse_opt_str(m, trimmed, "mac")? {
            Some(s) => Some(parse_mac(&s).map_err(|e| format!("[plugins.computer.machines.{trimmed}] {e}"))?),
            None => None,
        };
        let broadcast = match parse_opt_str(m, trimmed, "broadcast")? {
            Some(s) => s.parse::<IpAddr>().map_err(|_| {
                format!("[plugins.computer.machines.{trimmed}] broadcast {s:?} is not a valid IP address")
            })?,
            None => DEFAULT_BROADCAST,
        };
        let wol_port = parse_port(m, trimmed, "wol_port", DEFAULT_WOL_PORT)?;
        let ssh_host = parse_opt_str(m, trimmed, "ssh_host")?;
        if let Some(h) = &ssh_host {
            check_ssh_token(trimmed, "ssh_host", h)?;
        }
        let ssh_user = parse_opt_str(m, trimmed, "ssh_user")?;
        if let Some(u) = &ssh_user {
            check_ssh_token(trimmed, "ssh_user", u)?;
        }
        let ssh_port = parse_port(m, trimmed, "ssh_port", DEFAULT_SSH_PORT)?;
        let ssh_identity = parse_opt_str(m, trimmed, "ssh_identity")?.map(|s| PathBuf::from(expand(&s)));
        let unlock_cmd = match m.get("unlock_cmd") {
            None => DEFAULT_UNLOCK_CMD.to_string(),
            Some(v) => {
                let s = v
                    .as_str()
                    .ok_or_else(|| format!("[plugins.computer.machines.{trimmed}] unlock_cmd must be a string"))?
                    .trim();
                if s.is_empty() {
                    return Err(format!("[plugins.computer.machines.{trimmed}] unlock_cmd cannot be empty"));
                }
                s.to_string()
            }
        };
        out.push(MachineConfig {
            name: trimmed.to_string(),
            mac,
            broadcast,
            wol_port,
            ssh_host,
            ssh_user,
            ssh_port,
            ssh_identity,
            unlock_cmd,
        });
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

/// Builds the argument vector passed to `ssh` for unlocking a configured machine.
pub fn ssh_args(cfg: &MachineConfig) -> Result<Vec<String>, String> {
    let host = cfg.ssh_host.as_deref().ok_or_else(|| {
        format!("No ssh_host is configured for {} in [plugins.computer.machines.{}].", cfg.name, cfg.name)
    })?;
    let dest = match &cfg.ssh_user {
        Some(user) => format!("{user}@{host}"),
        None => host.to_string(),
    };
    let mut args = vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=5".into(),
        "-o".into(),
        "StrictHostKeyChecking=accept-new".into(),
        "-p".into(),
        cfg.ssh_port.to_string(),
    ];
    if let Some(id) = &cfg.ssh_identity {
        args.push("-i".into());
        args.push(id.display().to_string());
    }
    args.push("--".into());
    args.push(dest);
    args.push(cfg.unlock_cmd.clone());
    Ok(args)
}

/// One configured machine that is currently offline, for the computer tool's list.
pub fn offline_text(cfg: &MachineConfig) -> String {
    let on = |b: bool| if b { "on" } else { "off" };
    format!("{}: offline, wol {}, unlock {}", cfg.name, on(cfg.has_wol()), on(cfg.has_unlock()))
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, String>>>;

/// A connected computer.
struct Machine {
    name: String,
    /// Which connection this is: the reader of an older one leaves it alone.
    conn: u64,
    tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// Calls waiting for their reply: dropping one fails it as gone away.
    pending: Pending,
}

/// The computer a call goes to.
struct Target {
    device: String,
    name: String,
}

pub struct Computer {
    state: PathBuf,
    host: OnceLock<Arc<Host>>,
    /// By device id: a newer connection of a device replaces its older one.
    machines: Mutex<HashMap<String, Machine>>,
    /// Optional configured machines from [plugins.computer.machines.<name>].
    configured: Vec<MachineConfig>,
    conns: AtomicU64,
    ids: AtomicU64,
    /// The stop key: the input tools refuse until then.
    halted_until: Mutex<f64>,
}

impl Builtin for Computer {
    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value> {
        Box::pin(Computer::call(self, tool, args, session))
    }

    /// Its stop key and its pictures in the chat go through seimei.
    fn start(self: Arc<Self>, host: Arc<Host>) {
        let _ = self.host.set(host);
    }

    fn halt(&self) -> String {
        Computer::halt(self)
    }

    fn attach(self: Arc<Self>, peer: Peer) -> Result<(), String> {
        self.connect(peer);
        Ok(())
    }
}

/// One computer in the computer tool's list, from its app's about.
pub fn about_text(name: &str, r: &Value) -> String {
    let on = |k: &str| if r[k] == true { "on" } else { "off" };
    let (os, version) = (as_text(&r["os"]), as_text(&r["version"]));
    let mut out = format!("{name}: {os}, seimei app {version}, control {}, commands {}", on("control"), on("commands"));
    for s in r["screens"].as_array().into_iter().flatten() {
        let primary = if s["primary"] == true { " (primary)" } else { "" };
        let (id, label, w, h) = (as_text(&s["id"]), as_text(&s["name"]), as_text(&s["width"]), as_text(&s["height"]));
        out += &format!("\n  screen {id} \"{label}\" {w}x{h}{primary}");
    }
    out
}

/// The windows tool's text: one line per window, its bounds in pixels of its screen's full screenshot.
pub fn windows_text(r: &Value) -> String {
    let ws = r.as_array().map_or(&[][..], |v| v);
    if ws.is_empty() {
        return "No windows.".into();
    }
    let line = |w: &Value| {
        let s = |k: &str| as_text(&w[k]);
        let mut l = format!(
            "{} {} \"{}\" screen {} at {},{} {}x{}",
            s("id"),
            s("app"),
            s("title"),
            s("screen"),
            s("x"),
            s("y"),
            s("width"),
            s("height")
        );
        if w["focused"] == true {
            l += " focused";
        }
        if w["minimized"] == true {
            l += " minimized";
        }
        l
    };
    ws.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// run's text: how the command ended, then its output, cut to RUN_MAX characters in all.
pub fn run_text(r: &Value, timeout: i64) -> String {
    let mut out = if r["timed_out"] == true {
        format!("timed out after {timeout} s")
    } else if r["code"].is_null() {
        "ended by a signal".into()
    } else {
        format!("exit {}", as_text(&r["code"]))
    };
    let mut count = out.chars().count();
    let mut cut = false;
    for k in ["stdout", "stderr"] {
        let owned;
        let s = match r.get(k) {
            Some(Value::String(v)) => v.as_str(),
            Some(v) if !v.is_null() => {
                owned = as_text(v);
                owned.as_str()
            }
            _ => "",
        };
        let s = s.trim_end_matches(['\n', '\r']);
        if s.is_empty() {
            continue;
        }
        let header = format!("\n[{k}]\n");
        let hlen = header.chars().count();
        if count + hlen >= RUN_MAX {
            let take = RUN_MAX.saturating_sub(count);
            out.extend(header.chars().take(take));
            cut = true;
            break;
        }
        out += &header;
        count += hlen;
        let room = RUN_MAX - count;
        let mut iter = s.char_indices();
        if let Some((idx, _)) = iter.nth(room) {
            out += &s[..idx];
            cut = true;
            break;
        }
        out += s;
        count += s.chars().count();
    }
    if cut {
        out += &format!("\n[Cut: the output is longer than {RUN_MAX} characters.]");
    }
    out
}

/// A required number, kept as given; a string that reads as one counts.
fn number(a: &Value, k: &str) -> Result<Value, String> {
    let bad = || format!("{k} must be a number");
    match &a[k] {
        Value::Number(_) => Ok(a[k].clone()),
        Value::String(s) => match (strip(s).parse::<i64>(), strip(s).parse::<f64>()) {
            (Ok(i), _) => Ok(json!(i)),
            (_, Ok(f)) if f.is_finite() => Ok(json!(f)),
            _ => Err(bad()),
        },
        Value::Null => Err(format!("{k} is missing")),
        _ => Err(bad()),
    }
}

/// An op's args: these numbers, all required, and the screen when one is given.
fn point(a: &Value, keys: &[&str]) -> Result<Value, String> {
    let mut out = json!({});
    if !a["screen"].is_null() {
        out["screen"] = json!(int(&a["screen"])?);
    }
    for k in keys {
        out[*k] = number(a, k)?;
    }
    Ok(out)
}

fn button(a: &Value) -> Result<Value, String> {
    let b = if a["button"].is_null() { "left".into() } else { as_text(&a["button"]) };
    if !["left", "right", "middle"].contains(&b.as_str()) {
        return Err("button is left, right or middle".into());
    }
    Ok(json!(b))
}

/// A required string argument.
fn string(a: &Value, k: &str) -> Result<String, String> {
    a[k].as_str().map(String::from).ok_or_else(|| format!("{k} is missing"))
}

impl Computer {
    /// The plugin, with nothing connected yet; screenshots go to state/shots and shown ones to state/files.
    pub fn new(state: &Path) -> Computer {
        Computer {
            state: state.into(),
            host: OnceLock::new(),
            machines: Mutex::default(),
            configured: vec![],
            conns: AtomicU64::new(0),
            ids: AtomicU64::new(0),
            halted_until: Mutex::new(0.0),
        }
    }

    /// The plugin built from `[plugins.computer]` config and seimei's state folder.
    pub fn from_config(cfg: &toml::Table, state: &Path) -> Result<Computer, String> {
        let configured = parse_machines(cfg)?;
        Ok(Computer { configured, ..Computer::new(state) })
    }

    /// A computer's app connected. It replaces an older connection of the same device, whose calls then fail.
    pub fn connect(self: Arc<Self>, peer: Peer) {
        let Peer { device, name, tx, mut rx } = peer;
        let conn = self.conns.fetch_add(1, Ordering::Relaxed) + 1;
        let m = Machine { name: name.clone(), conn, tx, pending: Pending::new() };
        self.machines.lock().unwrap().insert(device.clone(), m);
        eprintln!("seimei: computer {name} connected");
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                self.read(&device, conn, &name, &line);
            }
            let mut machines = self.machines.lock().unwrap();
            if machines.get(&device).is_some_and(|m| m.conn == conn) {
                machines.remove(&device);
            }
            drop(machines);
            eprintln!("seimei: computer {name} disconnected");
        });
    }

    /// One message from a computer's app: a reply to a call, or its stop key.
    fn read(&self, device: &str, conn: u64, name: &str, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else { return };
        if msg["event"] == "stop" {
            if let Some(h) = self.host.get() {
                (h.stop)(&format!("on {name}"));
            }
            return;
        }
        let Some(id) = msg["id"].as_u64() else { return };
        let waiting = {
            let mut machines = self.machines.lock().unwrap();
            machines.get_mut(device).filter(|m| m.conn == conn).and_then(|m| m.pending.remove(&id))
        };
        let Some(tx) = waiting else { return };
        let _ = tx.send(if msg["ok"] == true {
            Ok(msg.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(msg
                .get("error")
                .filter(|e| !e.is_null())
                .map_or("failed".into(), |e| e.as_str().map_or(e.to_string(), String::from)))
        });
    }

    /// The stop key: no input on any computer for a minute, and each app blocks its own input too.
    /// The dispatcher's line, "" with no computer connected.
    pub fn halt(&self) -> String {
        *self.halted_until.lock().unwrap() = now() + 60.0;
        let machines = self.machines.lock().unwrap();
        for m in machines.values() {
            let _ = m.tx.send(json!({"event": "halt"}).to_string());
        }
        if machines.is_empty() { String::new() } else { BLOCKED.into() }
    }

    /// The connected computers, by name.
    fn all(&self) -> Vec<Target> {
        let machines = self.machines.lock().unwrap();
        let mut all: Vec<Target> =
            machines.iter().map(|(d, m)| Target { device: d.clone(), name: m.name.clone() }).collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// The computer a call names in machine, or the only one connected.
    fn pick(&self, a: &Value) -> Result<Target, String> {
        let mut all = self.all();
        let names = all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
        let want = strip(&as_text(&a["machine"])).to_lowercase();
        if all.is_empty() {
            return Err(NONE.into());
        }
        if !want.is_empty() {
            let mut found: Vec<Target> = all.into_iter().filter(|t| t.name.to_lowercase() == want).collect();
            // Pairing keeps any name: a card "on laptop" must not stand for either of two.
            if found.len() > 1 {
                return Err(format!(
                    "Several computers are named {}: unpair one in its seimei tray menu and pair it again under another name.",
                    found[0].name
                ));
            }
            return found
                .pop()
                .ok_or(format!("No computer named {} is connected; connected: {names}.", as_text(&a["machine"])));
        }
        if all.len() > 1 {
            return Err(format!("Several computers are connected ({names}): name one with machine."));
        }
        Ok(all.remove(0))
    }

    /// One request to a computer's app: its result, or the error to show.
    async fn ask(&self, t: &Target, op: &str, timeout: u64, args: Value) -> Result<Value, String> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        let conn = {
            let mut machines = self.machines.lock().unwrap();
            let Some(m) = machines.get_mut(&t.device) else { return Err(format!("{} went away", t.name)) };
            if m.tx.send(json!({"id": id, "op": op, "args": args}).to_string()).is_err() {
                return Err(format!("{} went away", t.name));
            }
            m.pending.insert(id, tx);
            m.conn
        };
        let got = tokio::time::timeout(Duration::from_secs(timeout), rx).await;
        if let Some(m) = self.machines.lock().unwrap().get_mut(&t.device).filter(|m| m.conn == conn) {
            m.pending.remove(&id);
        }
        match got {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(format!("{} went away", t.name)),
            Err(_) => Err(format!("{} did not answer in time", t.name)),
        }
    }

    /// One tool call, for the session that makes it.
    pub async fn call(&self, tool: &str, a: &Value, session: &dyn Session) -> Value {
        if INPUT.contains(&tool) && now() < *self.halted_until.lock().unwrap() {
            return text(BLOCKED, true);
        }
        self.tool(tool, a, session).await.unwrap_or_else(|e| text(&e, true))
    }

    async fn tool(&self, tool: &str, a: &Value, session: &dyn Session) -> Result<Value, String> {
        let ok = |t: String| Ok(text(&t, false));
        let said = |r: Value| Ok(text(&as_text(&r), false));
        match tool {
            "computer" => ok(self.list(a).await?),
            "screenshot" => self.screenshot(a).await,
            "click" => {
                let mut args = point(a, &["x", "y"])?;
                let count = if a["count"].is_null() { 1 } else { int(&a["count"])? };
                if !(0..=3).contains(&count) {
                    return Err("count is 0 to 3".into());
                }
                args["button"] = button(a)?;
                args["count"] = json!(count);
                said(self.ask(&self.pick(a)?, "click", 30, args).await?)
            }
            "drag" => {
                let mut args = point(a, &["x", "y", "to_x", "to_y"])?;
                args["button"] = button(a)?;
                said(self.ask(&self.pick(a)?, "drag", 30, args).await?)
            }
            "scroll" => {
                let mut args = point(a, &["x", "y"])?;
                args["amount"] = json!(int(&a["amount"])?);
                args["horizontal"] = json!(flag(&a["horizontal"]));
                said(self.ask(&self.pick(a)?, "scroll", 30, args).await?)
            }
            "type_text" => {
                let args = json!({"text": string(a, "text")?});
                said(self.ask(&self.pick(a)?, "type", 60, args).await?)
            }
            "press_keys" => {
                let keys = a["keys"].as_array().filter(|k| !k.is_empty() && k.iter().all(Value::is_string));
                let keys = keys.ok_or("keys is a list of key names, like [\"ctrl+c\"]")?;
                said(self.ask(&self.pick(a)?, "keys", 30, json!({"keys": keys})).await?)
            }
            "windows" => ok(windows_text(&self.ask(&self.pick(a)?, "windows", 15, json!({})).await?)),
            "clipboard_read" => {
                let t = self.pick(a)?;
                let card = json!({
                    "action": "computer",
                    "target": format!("read the clipboard on {}", t.name),
                    "detail": format!("seimei reads what was copied last on {}, once. It may be a password: deny if so.", t.name),
                });
                match session.card(card).await? {
                    o if o == "approved" => {}
                    o => return Ok(text(&format!("The user {o} it; the clipboard was not read."), true)),
                }
                let r = self.ask(&t, "clipboard_read", 10, json!({})).await?;
                let clip = as_text(&r["text"]);
                ok(if clip.is_empty() { "The clipboard holds no text.".into() } else { clip })
            }
            "clipboard_write" => {
                let args = json!({"text": string(a, "text")?});
                said(self.ask(&self.pick(a)?, "clipboard_write", 10, args).await?)
            }
            "open_url" => {
                let url = strip(&string(a, "url")?).to_string();
                let low = url.to_ascii_lowercase();
                if !low.starts_with("http://") && !low.starts_with("https://") {
                    return Err("open_url opens only http and https links.".into());
                }
                said(self.ask(&self.pick(a)?, "open_url", 15, json!({"url": url})).await?)
            }
            "run" => self.run(a, session).await,
            "wake" => ok(self.wake(a).await?),
            "unlock" => ok(self.unlock(a).await?),
            _ => Err(format!("no such tool: {tool}")),
        }
    }

    /// Whether a computer with this name (case-insensitive) currently has a desktop app connected.
    fn is_connected(&self, name: &str) -> bool {
        let want = name.to_lowercase();
        self.machines.lock().unwrap().values().any(|m| m.name.to_lowercase() == want)
    }

    /// Finds a configured machine by name (case-insensitive).
    fn find_configured(&self, name: &str) -> Result<&MachineConfig, String> {
        let want = name.to_lowercase();
        if let Some(cfg) = self.configured.iter().find(|c| c.name.to_lowercase() == want) {
            return Ok(cfg);
        }
        if self.configured.is_empty() {
            return Err(format!("No computer named {name} is configured under [plugins.computer.machines.<name>]."));
        }
        let known = self.configured.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
        Err(format!("No computer named {name} is configured; configured: {known}."))
    }

    /// The computer tool's text: each connected computer as its app describes itself, plus offline configured ones.
    async fn list(&self, a: &Value) -> Result<String, String> {
        let want = strip(&as_text(&a["machine"])).to_lowercase();
        let connected = self.all();
        if !want.is_empty() {
            let mut found: Vec<Target> = connected
                .iter()
                .filter(|t| t.name.to_lowercase() == want)
                .map(|t| Target { device: t.device.clone(), name: t.name.clone() })
                .collect();
            if found.len() > 1 {
                return Err(format!(
                    "Several computers are named {}: unpair one in its seimei tray menu and pair it again under another name.",
                    found[0].name
                ));
            }
            if let Some(t) = found.pop() {
                return Ok(match self.ask(&t, "about", 10, json!({})).await {
                    Ok(r) => about_text(&t.name, &r),
                    Err(e) => format!("{}: {e}", t.name),
                });
            }
            if let Some(cfg) = self.configured.iter().find(|c| c.name.to_lowercase() == want) {
                return Ok(offline_text(cfg));
            }
            if connected.is_empty() && self.configured.is_empty() {
                return Err(NONE.into());
            }
            let raw = as_text(&a["machine"]);
            if self.configured.is_empty() {
                let names = connected.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
                return Err(format!("No computer named {raw} is connected; connected: {names}."));
            }
            let mut known: Vec<&str> = connected.iter().map(|t| t.name.as_str()).collect();
            for cfg in &self.configured {
                if !known.iter().any(|n| n.eq_ignore_ascii_case(&cfg.name)) {
                    known.push(&cfg.name);
                }
            }
            known.sort_by_key(|n| n.to_lowercase());
            return Err(format!("No computer named {raw} is connected or configured; known: {}.", known.join(", ")));
        }
        if connected.is_empty() && self.configured.is_empty() {
            return Ok(NONE.into());
        }
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut online_names = HashSet::new();
        for t in &connected {
            online_names.insert(t.name.to_lowercase());
            let line = match self.ask(t, "about", 10, json!({})).await {
                Ok(r) => about_text(&t.name, &r),
                Err(e) => format!("{}: {e}", t.name),
            };
            entries.push((t.name.to_lowercase(), line));
        }
        for cfg in &self.configured {
            let low = cfg.name.to_lowercase();
            if !online_names.contains(&low) {
                entries.push((low, offline_text(cfg)));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(entries.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n"))
    }

    /// Sends a Wake-on-LAN magic packet to a configured machine, optionally waiting until it comes online.
    async fn wake(&self, a: &Value) -> Result<String, String> {
        let name = strip(&string(a, "machine")?).to_string();
        if name.is_empty() {
            return Err("machine is missing".into());
        }
        let cfg = self.find_configured(&name)?.clone();
        let mac = cfg.mac.ok_or_else(|| {
            format!("No MAC address is configured for {} in [plugins.computer.machines.{}].", cfg.name, cfg.name)
        })?;
        let wait = if a["wait_seconds"].is_null() { 0 } else { int(&a["wait_seconds"])? }.clamp(0, WAIT_MAX) as u64;
        send_wol(mac, cfg.broadcast, cfg.wol_port).await?;
        if wait == 0 {
            return Ok(format!("Sent Wake-on-LAN packet to {}.", cfg.name));
        }
        let start = Instant::now();
        let deadline = start + Duration::from_secs(wait);
        loop {
            if self.is_connected(&cfg.name) {
                return Ok(format!(
                    "Sent Wake-on-LAN packet to {}; desktop app connected after {}s.",
                    cfg.name,
                    start.elapsed().as_secs()
                ));
            }
            if let Some(host) = &cfg.ssh_host {
                let rem = deadline.saturating_duration_since(Instant::now());
                if !rem.is_zero() && tcp_reachable(host, cfg.ssh_port, rem.min(Duration::from_secs(1))).await {
                    return Ok(format!(
                        "Sent Wake-on-LAN packet to {}; SSH is reachable on {}:{} after {}s.",
                        cfg.name,
                        host,
                        cfg.ssh_port,
                        start.elapsed().as_secs()
                    ));
                }
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            tokio::time::sleep(rem.min(Duration::from_millis(500))).await;
        }
        if cfg.ssh_host.is_some() {
            Ok(format!(
                "Sent Wake-on-LAN packet to {}, but neither the desktop app nor SSH responded within {wait}s.",
                cfg.name
            ))
        } else {
            Ok(format!("Sent Wake-on-LAN packet to {}, but the desktop app did not connect within {wait}s.", cfg.name))
        }
    }

    /// Runs the configured unlock_cmd over SSH on a configured machine, optionally waiting for SSH first.
    async fn unlock(&self, a: &Value) -> Result<String, String> {
        let name = strip(&string(a, "machine")?).to_string();
        if name.is_empty() {
            return Err("machine is missing".into());
        }
        let cfg = self.find_configured(&name)?.clone();
        let host = cfg.ssh_host.as_deref().ok_or_else(|| {
            format!("No ssh_host is configured for {} in [plugins.computer.machines.{}].", cfg.name, cfg.name)
        })?;
        let wait = if a["wait_seconds"].is_null() { 0 } else { int(&a["wait_seconds"])? }.clamp(0, WAIT_MAX) as u64;
        if wait > 0 && !wait_for_ssh(host, cfg.ssh_port, Duration::from_secs(wait)).await {
            return Err(format!("{} SSH ({}:{}) did not respond within {wait}s.", cfg.name, host, cfg.ssh_port));
        }
        let args = ssh_args(&cfg)?;
        let mut cmd = Command::new("ssh");
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let child = cmd.spawn().map_err(|e| format!("ssh: {e}"))?;
        let out = tokio::time::timeout(SSH_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| format!("SSH unlock on {} timed out.", cfg.name))?
            .map_err(|e| format!("ssh: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            return Ok(if stdout.is_empty() {
                format!("Unlocked {}.", cfg.name)
            } else {
                format!("Unlocked {}.\n{stdout}", cfg.name)
            });
        }
        let detail = match (stderr.is_empty(), stdout.is_empty()) {
            (false, _) => stderr,
            (true, false) => stdout,
            (true, true) => "no output".into(),
        };
        let code = out.status.code().map_or("signal".into(), |c| format!("exit {c}"));
        Err(format!("SSH unlock on {} failed ({code}): {detail}", cfg.name))
    }

    async fn screenshot(&self, a: &Value) -> Result<Value, String> {
        let mut args = json!({});
        for k in ["screen", "window"] {
            if !a[k].is_null() {
                args[k] = json!(int(&a[k])?);
            }
        }
        let mut region = None;
        if !a["region"].is_null() {
            let r = a["region"].as_array().filter(|r| r.len() == 4);
            let nums: Option<Vec<f64>> = r.and_then(|r| r.iter().map(Value::as_f64).collect());
            region = Some(nums.ok_or("region is [x, y, width, height]")?);
            args["region"] = a["region"].clone();
        }
        let window = args["window"].clone();
        let t = self.pick(a)?;
        let r = self.ask(&t, "screenshot", 30, args).await?;
        let data = b64_decode(&as_text(&r["data"])).ok_or(format!("{} sent a broken image", t.name))?;
        let mime = sniff(&data).ok_or(format!("{} sent no image", t.name))?;
        let screen = as_text(&r["screen"]);
        let note = if !window.is_null() {
            format!("Window {window} of {}; not for click coordinates.", t.name)
        } else if let Some([x, y, w, h]) = region.as_deref() {
            format!("Region {x},{y} {w}x{h} of screen {screen} at full resolution; not for click coordinates.")
        } else {
            let (w, h) = (as_text(&r["width"]), as_text(&r["height"]));
            format!("Screen {screen} of {}, {w}x{h}; click coordinates are pixels of this image.", t.name)
        };
        self.deliver(&data, mime, note, a)
    }

    /// A screenshot as the tool returns it: a path to Read, or with show=true the image in the chat and in the result.
    fn deliver(&self, data: &[u8], mime: &str, note: String, a: &Value) -> Result<Value, String> {
        if flag(&a["show"]) {
            let (name, _) = Files::new(&self.state).save(data)?;
            let caption = chars(&as_text(&a["caption"]), 300);
            if let Some(h) = self.host.get() {
                let _ = h.events.add(json!({"type": "image", "file": name, "caption": caption}));
            }
            return Ok(json!({"content": [{"type": "image", "data": b64(data), "mimeType": mime},
                                         {"type": "text", "text": format!("{note} Shown to the user.")}]}));
        }
        // A path, not the pixels: an image in every result would fill the agent's context.
        let path = shot_file(&self.state.join("shots"), data, mime)?;
        Ok(text(&format!("{}\n{note}", path.display()), false))
    }

    /// The run tool: the user's card every time, then the command on the computer.
    async fn run(&self, a: &Value, session: &dyn Session) -> Result<Value, String> {
        let command = string(a, "command")?;
        if strip(&command).is_empty() {
            return Err("command is empty".into());
        }
        let cwd = strip(&as_text(&a["cwd"])).to_string();
        if cwd.chars().any(char::is_control) {
            return Err("cwd holds a control character".into());
        }
        let timeout = if a["timeout"].is_null() { 60 } else { int(&a["timeout"])? }.clamp(1, 600);
        // The folder line comes first, so no line of the command can pose as it. Without cwd the app runs in the home folder.
        let detail = format!("in {}\n{command}", if cwd.is_empty() { "~" } else { &cwd });
        // The card cuts a longer detail: the user must see the whole command they approve.
        if detail.chars().count() > DETAIL {
            return Err("The command is too long for its card: write it to a script and run that.".into());
        }
        let t = self.pick(a)?;
        let card = json!({"action": "computer", "target": format!("run a command on {}", t.name), "detail": detail});
        match session.card(card).await? {
            o if o == "approved" => {}
            o => return Ok(text(&format!("The user {o} it; nothing ran."), true)),
        }
        let mut args = json!({"command": command, "timeout": timeout});
        if !cwd.is_empty() {
            args["cwd"] = json!(cwd);
        }
        let r = self.ask(&t, "run", timeout as u64 + 15, args).await?;
        Ok(text(&run_text(&r, timeout), false))
    }
}

/// Sends a Wake-on-LAN UDP magic packet to `broadcast:port` with SO_BROADCAST enabled.
async fn send_wol(mac: [u8; 6], broadcast: IpAddr, port: u16) -> Result<(), String> {
    let bind_addr = match broadcast {
        IpAddr::V4(_) => "0.0.0.0:0",
        IpAddr::V6(_) => "[::]:0",
    };
    let sock = UdpSocket::bind(bind_addr).await.map_err(|e| format!("Wake-on-LAN socket: {e}"))?;
    if broadcast.is_ipv4() {
        sock.set_broadcast(true).map_err(|e| format!("Wake-on-LAN SO_BROADCAST: {e}"))?;
    }
    let pkt = magic_packet(mac);
    let target = SocketAddr::new(broadcast, port);
    sock.send_to(&pkt, target).await.map_err(|e| format!("Wake-on-LAN send to {target}: {e}"))?;
    Ok(())
}

/// Probes whether `host:port` accepts a TCP connection within `timeout`.
async fn tcp_reachable(host: &str, port: u16, timeout: Duration) -> bool {
    tokio::time::timeout(timeout, TcpStream::connect((host, port))).await.is_ok_and(|r| r.is_ok())
}

/// Polls `host:port` until a TCP connection succeeds or `wait` elapses.
async fn wait_for_ssh(host: &str, port: u16, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return false;
        }
        if tcp_reachable(host, port, rem.min(Duration::from_secs(2))).await {
            return true;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return false;
        }
        tokio::time::sleep(rem.min(Duration::from_millis(500))).await;
    }
}
