//! The control socket to the server's computer plugin, the frames on it and the ops it asks for.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, interval, sleep, sleep_until};
use tokio_tungstenite::tungstenite::Message;

use crate::Host;
use crate::device::{self, Error, Session, Socket};
use crate::{input, run, screen};

/// The ops that act on the computer: the stop key blocks them.
pub const INPUT: [&str; 8] = ["click", "drag", "scroll", "type", "keys", "clipboard_write", "open_url", "run"];
pub const STOP: &str = r#"{"event":"stop"}"#;
pub const NO_PLUGIN: &str = "The server has no computer plugin enabled.";
/// What a long op answers when `live` turned false; dispatch says why when it can.
pub const STOPPED: &str = "The user stopped it on this computer.";
/// The server pings every 30 s; this long without a frame means the link is dead.
const QUIET: Duration = Duration::from_secs(90);
/// How often an idle link checks for a newer login to move to.
const MOVE: Duration = Duration::from_secs(60);

/// What the op dispatch needs of a computer.
pub trait Machine: Send + Sync {
    /// A long op checks `live` as it goes and ends early once it is false.
    fn call(&self, op: &str, args: &Value, live: &dyn Fn() -> bool) -> Result<Value, String>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Switches {
    pub control: bool,
    pub commands: bool,
    pub blocked: bool,
}

/// Why the user's switches refuse an op other than about, if they do.
fn refused(name: &str, brand: &str, s: Switches, op: &str) -> Option<String> {
    if !s.control {
        return Some(format!("Control is turned off on {name}."));
    }
    if s.blocked && INPUT.contains(&op) {
        return Some(format!("The user pressed the stop key on {name}: input is blocked for a minute."));
    }
    if op == "run" && !s.commands {
        return Some(format!("Commands are turned off on {name}: the user can turn them on in the {brand} tray menu."));
    }
    None
}

/// An op from the server, after the user's own switches on this computer, which hold whatever the server asks.
/// The switches are read again while the op runs, so a stop, a switch turned off or the end of the link `open` also ends an op under way.
pub fn dispatch(
    m: &dyn Machine,
    name: &str,
    brand: &str,
    switches: &dyn Fn() -> Switches,
    open: &AtomicBool,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    if op == "about" {
        let s = switches();
        let mut about = m.call(op, args, &|| true)?;
        about["name"] = json!(name);
        about["control"] = json!(s.control);
        about["commands"] = json!(s.commands);
        return Ok(about);
    }
    if let Some(why) = refused(name, brand, switches(), op) {
        return Err(why);
    }
    if op == "open_url" {
        let url = url::Url::parse(args["url"].as_str().unwrap_or_default());
        if !url.is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
            return Err("open_url opens only http and https links.".into());
        }
    }
    let r = m.call(op, args, &|| open.load(SeqCst) && refused(name, brand, switches(), op).is_none());
    match refused(name, brand, switches(), op) {
        Some(why) if r.is_err() => Err(why),
        _ => r,
    }
}

#[derive(Debug, PartialEq)]
pub enum Frame {
    Call { id: u64, op: String, args: Value },
    Halt,
    Other,
}

pub fn parse(text: &str) -> Frame {
    let Ok(mut v) = serde_json::from_str::<Value>(text) else { return Frame::Other };
    if v["event"] == "halt" {
        return Frame::Halt;
    }
    let Some(id) = v["id"].as_u64() else { return Frame::Other };
    let Some(op) = v["op"].as_str().map(String::from) else { return Frame::Other };
    let args = if v["args"].is_object() { v["args"].take() } else { json!({}) };
    Frame::Call { id, op, args }
}

pub fn reply(id: u64, r: Result<Value, String>) -> String {
    match r {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    }
    .to_string()
}

/// Turns its flag false when dropped, also when the task that holds it is aborted.
struct Open(Arc<AtomicBool>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

/// Main-thread runner callback used on macOS for keyboard layout lookup.
#[cfg(target_os = "macos")]
pub type MainThread = Arc<dyn Fn(Box<dyn FnOnce() + Send>) -> Result<(), String> + Send + Sync>;

/// This computer. The clipboard stays open: on Linux what was copied lives only as long as it.
pub struct Local {
    #[cfg(target_os = "macos")]
    main_thread: Option<MainThread>,
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl Default for Local {
    fn default() -> Self {
        Self::new()
    }
}

impl Local {
    pub fn new() -> Local {
        Local {
            #[cfg(target_os = "macos")]
            main_thread: None,
            clipboard: Mutex::new(None),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn with_main_thread(main_thread: MainThread) -> Local {
        Local { main_thread: Some(main_thread), clipboard: Mutex::new(None) }
    }

    /// enigo looks up the keyboard layout for a character key, which macOS allows only on the main thread.
    #[cfg(target_os = "macos")]
    fn on_main<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
        let Some(run) = &self.main_thread else {
            return Ok(f());
        };
        let (tx, rx) = std::sync::mpsc::channel();
        run(Box::new(move || {
            let _ = tx.send(f());
        }))?;
        rx.recv().map_err(|_| "The app is closing.".to_string())
    }

    fn clipboard<T>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, String> {
        let mut c = self.clipboard.lock().unwrap();
        if c.is_none() {
            *c = Some(arboard::Clipboard::new().map_err(|e| format!("The clipboard isn't available: {e}"))?);
        }
        f(c.as_mut().expect("opened above")).map_err(|e| format!("The clipboard failed: {e}"))
    }

    /// Closes the clipboard, which hands what was copied to a clipboard manager where there is one.
    pub fn close(&self) {
        self.clipboard.lock().unwrap().take();
    }
}

fn number(a: &Value, k: &str) -> Result<f64, String> {
    a[k].as_f64().ok_or_else(|| format!("{k} is missing"))
}

fn text<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().ok_or_else(|| format!("{k} is missing"))
}

/// The points named by pairs of keys, on the screen the args name, in input coordinates.
fn points(a: &Value, keys: &[(&str, &str)]) -> Result<Vec<(i32, i32)>, String> {
    let screens = screen::screens()?;
    let s = screen::pick(&screens, a["screen"].as_i64())?;
    keys.iter().map(|(x, y)| screen::to_os(s.os, s.shot_size(), number(a, x)?, number(a, y)?)).collect()
}

impl Machine for Local {
    fn call(&self, op: &str, a: &Value, live: &dyn Fn() -> bool) -> Result<Value, String> {
        let done = |t: &str| Ok(json!(t));
        match op {
            "about" => Ok(
                json!({"os": std::env::consts::OS, "version": env!("CARGO_PKG_VERSION"), "screens": screen::about()}),
            ),
            "screenshot" => screen::shot(a),
            "click" => {
                let count = a["count"].as_u64().unwrap_or(1);
                if count > 3 {
                    return Err("count is 0 to 3.".into());
                }
                let button = input::button(a["button"].as_str().unwrap_or_default())?;
                input::click(points(a, &[("x", "y")])?[0], button, count as u32)?;
                done(if count == 0 { "Moved." } else { "Clicked." })
            }
            "drag" => {
                let p = points(a, &[("x", "y"), ("to_x", "to_y")])?;
                input::drag(p[0], p[1], input::button(a["button"].as_str().unwrap_or_default())?)?;
                done("Dragged.")
            }
            "scroll" => {
                let amount = a["amount"].as_i64().ok_or("amount is missing")?.clamp(-1000, 1000) as i32;
                input::scroll(points(a, &[("x", "y")])?[0], amount, a["horizontal"] == true)?;
                done("Scrolled.")
            }
            "type" => {
                input::type_text(text(a, "text")?, live)?;
                done("Typed.")
            }
            "keys" => {
                let names = a["keys"].as_array().ok_or("keys is missing")?;
                let mut combos = vec![];
                for name in names {
                    combos.push(input::combo(name.as_str().ok_or("keys holds key names")?)?);
                }
                for keys in combos {
                    if !live() {
                        return Err(STOPPED.into());
                    }
                    #[cfg(target_os = "macos")]
                    self.on_main(move || input::press(&keys))??;
                    #[cfg(not(target_os = "macos"))]
                    input::press(&keys)?;
                }
                done("Pressed.")
            }
            "windows" => screen::windows(),
            "clipboard_read" => {
                let got = self.clipboard(|c| match c.get_text() {
                    Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
                    other => other,
                })?;
                Ok(json!({"text": got}))
            }
            "clipboard_write" => {
                let t = text(a, "text")?.to_string();
                self.clipboard(|c| c.set_text(t))?;
                done("Copied.")
            }
            "open_url" => {
                run::open(text(a, "url")?)?;
                done("Opened.")
            }
            "run" => run::run(a, live),
            _ => Err(format!("This app doesn't know the op {op}: update it.")),
        }
    }
}

/// Keeps the control socket open while the pairing lasts.
pub async fn serve<H: Host>(desk: Arc<H>, session: Arc<Session>) {
    let url = device::ws_url(&session.server.base, "api/plugins/computer/ws");
    let host =
        url::Url::parse(&session.server.base).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let mut wait = 1;
    loop {
        desk.set_status(&format!("connecting to {host}"));
        match session.token().await {
            Err(Error::Unpaired) => return desk.forget(&session, &Error::Unpaired.to_string()),
            Err(e) => desk.set_status(&e.to_string()),
            Ok(token) => match device::connect(&url, &format!("Bearer {token}")).await {
                Ok(ws) => {
                    desk.set_status(&format!("connected to {host}"));
                    wait = 1;
                    talk(&desk, &session, &token, ws).await;
                }
                Err(Error::Status(401, _)) => session.refused(&token).await,
                Err(Error::Status(403 | 404, _)) => {
                    desk.set_status(NO_PLUGIN);
                    sleep(Duration::from_secs(300)).await;
                    continue;
                }
                Err(e) => desk.set_status(&e.to_string()),
            },
        }
        sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(60);
    }
}

/// One connection: requests run each in their own task, so a long run doesn't hold up a click.
/// The ops it started end when it does, as their answers can't reach the server.
async fn talk<H: Host>(desk: &Arc<H>, session: &Session, token: &str, ws: Socket) {
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    desk.linked(tx.clone());
    let open = Arc::new(AtomicBool::new(true));
    let _open = Open(open.clone());
    let busy = Arc::new(AtomicUsize::new(0));
    let quiet = sleep_until(Instant::now() + QUIET);
    tokio::pin!(quiet);
    let mut check = interval(MOVE);
    loop {
        tokio::select! {
            Some(out) = rx.recv() => {
                if sink.send(Message::text(out)).await.is_err() {
                    break;
                }
            }
            msg = stream.next() => {
                quiet.as_mut().reset(Instant::now() + QUIET);
                match msg {
                    Some(Ok(Message::Text(t))) => match parse(&t) {
                        Frame::Call { id, op, args } => {
                            busy.fetch_add(1, SeqCst);
                            let (desk, tx, open, busy) = (desk.clone(), tx.clone(), open.clone(), busy.clone());
                            tokio::task::spawn_blocking(move || {
                                let r = desk.answer(&op, &args, &open);
                                let _ = tx.send(reply(id, r));
                                busy.fetch_sub(1, SeqCst);
                            });
                        }
                        Frame::Halt => desk.halt(),
                        Frame::Other => {}
                    },
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
            _ = &mut quiet => break,
            // The server cuts the socket when the login it opened with ends: reconnect with a newer one while idle.
            _ = check.tick() => {
                if busy.load(SeqCst) == 0 && rx.is_empty() && session.cached().is_some_and(|t| t != token) {
                    break;
                }
            }
        }
    }
    desk.unlink(&tx);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Echoes each op and its args, so a test sees what got past the switches.
    struct Fake;

    impl Machine for Fake {
        fn call(&self, op: &str, args: &Value, _: &dyn Fn() -> bool) -> Result<Value, String> {
            if op == "about" {
                return Ok(json!({"os": "linux", "version": "0.1.0", "screens": []}));
            }
            Ok(json!({"op": op, "args": args}))
        }
    }

    /// Plays the user who sets the switches to `.1` while an op runs.
    struct Midway(Mutex<Switches>, Switches);

    impl Machine for Midway {
        fn call(&self, _: &str, _: &Value, live: &dyn Fn() -> bool) -> Result<Value, String> {
            assert!(live());
            *self.0.lock().unwrap() = self.1;
            if live() { Ok(json!("Done.")) } else { Err(STOPPED.into()) }
        }
    }

    /// Plays the link that ends while an op runs.
    struct Cut(Mutex<Option<Open>>);

    impl Machine for Cut {
        fn call(&self, _: &str, _: &Value, live: &dyn Fn() -> bool) -> Result<Value, String> {
            assert!(live());
            self.0.lock().unwrap().take();
            if live() { Ok(json!("Done.")) } else { Err(STOPPED.into()) }
        }
    }

    const ON: Switches = Switches { control: true, commands: true, blocked: false };
    static OPEN: AtomicBool = AtomicBool::new(true);

    #[test]
    fn frames() {
        let call = parse(r#"{"id": 7, "op": "click", "args": {"x": 1, "y": 2}}"#);
        assert_eq!(call, Frame::Call { id: 7, op: "click".into(), args: json!({"x": 1, "y": 2}) });
        assert_eq!(parse(r#"{"id": 1, "op": "about"}"#), Frame::Call { id: 1, op: "about".into(), args: json!({}) });
        assert_eq!(parse(r#"{"event": "halt"}"#), Frame::Halt);
        assert_eq!(parse(r#"{"event": "other"}"#), Frame::Other);
        assert_eq!(parse(r#"{"id": -1, "op": "about"}"#), Frame::Other);
        assert_eq!(parse("not json"), Frame::Other);
        let back = |text: String| serde_json::from_str::<Value>(&text).unwrap();
        assert_eq!(back(reply(3, Ok(json!("Typed.")))), json!({"id": 3, "ok": true, "result": "Typed."}));
        assert_eq!(back(reply(4, Err("no".into()))), json!({"id": 4, "ok": false, "error": "no"}));
        assert_eq!(serde_json::from_str::<Value>(STOP).unwrap(), json!({"event": "stop"}));
    }

    #[test]
    fn about_says_the_switches() {
        let off = Switches { control: false, commands: false, blocked: true };
        let about = dispatch(&Fake, "desk", "meimei", &|| off, &OPEN, "about", &json!({})).unwrap();
        let want = json!({"name": "desk", "os": "linux", "version": "0.1.0", "control": false, "commands": false, "screens": []});
        assert_eq!(about, want);
    }

    #[test]
    fn switches_hold() {
        let off = Switches { control: false, ..ON };
        for op in ["screenshot", "windows", "clipboard_read", "click", "run"] {
            assert_eq!(
                dispatch(&Fake, "desk", "meimei", &|| off, &OPEN, op, &json!({})),
                Err("Control is turned off on desk.".into())
            );
        }
        let blocked = Switches { blocked: true, ..ON };
        for op in INPUT {
            let r = dispatch(&Fake, "desk", "meimei", &|| blocked, &OPEN, op, &json!({"url": "https://example.com"}));
            assert_eq!(r, Err("The user pressed the stop key on desk: input is blocked for a minute.".into()), "{op}");
        }
        for op in ["screenshot", "windows", "clipboard_read"] {
            assert_eq!(
                dispatch(&Fake, "desk", "meimei", &|| blocked, &OPEN, op, &json!({})),
                Ok(json!({"op": op, "args": {}}))
            );
        }
        let no_commands = Switches { commands: false, ..ON };
        let r = dispatch(&Fake, "desk", "meimei", &|| no_commands, &OPEN, "run", &json!({"command": "ls"}));
        assert_eq!(
            r,
            Err("Commands are turned off on desk: the user can turn them on in the meimei tray menu.".into())
        );
        let r_custom = dispatch(&Fake, "desk", "kuro", &|| no_commands, &OPEN, "run", &json!({"command": "ls"}));
        assert_eq!(
            r_custom,
            Err("Commands are turned off on desk: the user can turn them on in the kuro tray menu.".into())
        );
        let r = dispatch(&Fake, "desk", "meimei", &|| no_commands, &OPEN, "type", &json!({"text": "hi"}));
        assert_eq!(r, Ok(json!({"op": "type", "args": {"text": "hi"}})));
        let r = dispatch(&Fake, "desk", "meimei", &|| ON, &OPEN, "run", &json!({"command": "ls"}));
        assert_eq!(r, Ok(json!({"op": "run", "args": {"command": "ls"}})));
    }

    #[test]
    fn switches_end_an_op_under_way() {
        let midway = |then: Switches, op: &str| {
            let m = Midway(Mutex::new(ON), then);
            dispatch(&m, "desk", "meimei", &|| *m.0.lock().unwrap(), &OPEN, op, &json!({}))
        };
        let stopped = "The user pressed the stop key on desk: input is blocked for a minute.";
        assert_eq!(midway(Switches { blocked: true, ..ON }, "type"), Err(stopped.into()));
        let no_commands = "Commands are turned off on desk: the user can turn them on in the meimei tray menu.";
        assert_eq!(midway(Switches { commands: false, ..ON }, "run"), Err(no_commands.into()));
        assert_eq!(midway(Switches { control: false, ..ON }, "keys"), Err("Control is turned off on desk.".into()));
        assert_eq!(midway(Switches { commands: false, ..ON }, "type"), Ok(json!("Done.")));
        assert_eq!(midway(Switches { blocked: true, ..ON }, "screenshot"), Ok(json!("Done.")));
    }

    #[test]
    fn the_end_of_the_link_ends_an_op_under_way() {
        let open = Arc::new(AtomicBool::new(true));
        let cut = Cut(Mutex::new(Some(Open(open.clone()))));
        assert_eq!(dispatch(&cut, "desk", "meimei", &|| ON, &open, "run", &json!({})), Err(STOPPED.into()));
    }

    #[test]
    fn links_are_web_only() {
        for url in ["file:///etc/passwd", "javascript:alert(1)", "ftp://example.com", "example.com", ""] {
            let r = dispatch(&Fake, "desk", "meimei", &|| ON, &OPEN, "open_url", &json!({"url": url}));
            assert_eq!(r, Err("open_url opens only http and https links.".into()), "{url}");
        }
        let r = dispatch(&Fake, "desk", "meimei", &|| ON, &OPEN, "open_url", &json!({"url": "HTTPS://example.com/a"}));
        assert!(r.is_ok());
    }
}
