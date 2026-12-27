//! seimei for the desktop: pairs this computer with a seimei server, shows the server's page and lets its agent use this computer.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use p256::ecdsa::SigningKey;
use seimei_host::device::{self, Error, Pairing, Session};
use seimei_host::{Host, link, notify, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::async_runtime::{self, JoinHandle};
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::webview::{Cookie, NewWindowResponse};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use url::Url;

const BLOCK: Duration = Duration::from_secs(60);
/// Not CmdOrCtrl+Alt+Esc: macOS keeps Cmd+Option+Esc for Force Quit, and KDE and Xfce kill a window with Ctrl+Alt+Esc.
const SHORTCUT: &str = "Ctrl+Alt+Shift+Escape";
const SETTINGS: &str = "settings.json";
const UNPAIRED: &str = "not paired";
/// Where Tauri serves desktop/ui.
#[cfg(windows)]
const LOCAL: &str = "http://tauri.localhost/index.html";
#[cfg(not(windows))]
const LOCAL: &str = "tauri://localhost/index.html";

/// The tray's switches, kept in settings.json: control on and commands off until the user says otherwise.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    control: bool,
    commands: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { control: true, commands: false }
    }
}

pub struct Desktop {
    app: AppHandle,
    dir: PathBuf,
    settings: Mutex<Settings>,
    session: Mutex<Option<Arc<Session>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    blocked: Mutex<Option<Instant>>,
    /// When the user pressed the stop key, until the server's halt says the stop reached it.
    stopping: Mutex<Option<Instant>>,
    used: Mutex<Option<Instant>>,
    status: Mutex<String>,
    /// User-facing brand name from the paired server's /api/hello (defaults to "meimei").
    brand: Mutex<String>,
    /// What the pairing page says above its form: why the pairing ended, or why the server page isn't open.
    note: Mutex<String>,
    /// The open control socket's writer.
    pub link: Mutex<Option<UnboundedSender<String>>>,
    /// The window shows, or is about to show, the server's page; its open stream holds this computer's pushes.
    page: AtomicBool,
    /// Counts the times the page was opened, so an older retry loop knows it was replaced.
    opened: AtomicU64,
    /// Latest window focus state, forwarded to `/api/presence` while the page is open.
    focus: watch::Sender<bool>,
    machine: link::Local,
}

impl Desktop {
    fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().unwrap().clone()
    }

    fn name(&self) -> String {
        self.session().map(|s| s.pairing.name.clone()).unwrap_or_else(host_name)
    }

    pub fn brand(&self) -> String {
        self.brand.lock().unwrap().clone()
    }

    fn set_brand(&self, raw: &str) {
        let next = device::normalize_brand(Some(raw));
        let mut cur = self.brand.lock().unwrap();
        if *cur == next {
            return;
        }
        *cur = next.clone();
        drop(cur);
        if let Some(w) = self.window() {
            let _ = w.set_title(&next);
        }
    }

    fn switches(&self) -> link::Switches {
        let s = *self.settings.lock().unwrap();
        let blocked = self.blocked.lock().unwrap().is_some_and(|until| Instant::now() < until);
        link::Switches { control: s.control, commands: s.commands, blocked }
    }

    /// Answers one op of the server on the link `open`; runs on a blocking thread.
    pub fn answer(&self, op: &str, args: &Value, open: &AtomicBool) -> Result<Value, String> {
        let r = link::dispatch(&self.machine, &self.name(), &self.brand(), &|| self.switches(), open, op, args);
        if r.is_ok() && link::INPUT.contains(&op) {
            *self.used.lock().unwrap() = Some(Instant::now());
        }
        r
    }

    pub fn block(&self) {
        *self.blocked.lock().unwrap() = Some(Instant::now() + BLOCK);
    }

    /// The stop key and the tray's Stop: the server ends the agent's turn, and this computer takes no input for a minute.
    /// A sent stop may be lost with a dead link, so it counts as done only when the server's halt comes back.
    fn stop(&self) {
        self.block();
        let sent = {
            let out = self.link.lock().unwrap();
            *self.stopping.lock().unwrap() = Some(Instant::now());
            out.as_ref().is_some_and(|l| l.send(link::STOP.into()).is_ok())
        };
        let body = if sent {
            "Stop sent to the server. Input on this computer is blocked for a minute."
        } else {
            "Input on this computer is blocked for a minute. The server isn't connected: it gets the stop if it connects within the minute."
        };
        self.notify(&self.brand(), body);
    }

    /// A new control socket sends first a stop of the last minute that the server hasn't confirmed.
    pub fn linked(&self, tx: UnboundedSender<String>) {
        let mut out = self.link.lock().unwrap();
        if self.stopping.lock().unwrap().is_some_and(|at| at.elapsed() < BLOCK) {
            let _ = tx.send(link::STOP.into());
        }
        *out = Some(tx);
    }

    /// The server's halt: this computer takes no input for a minute, and a stop pressed here is confirmed.
    pub fn halt(&self) {
        self.block();
        if self.stopping.lock().unwrap().take().is_some() {
            self.notify(&self.brand(), "The agent was stopped.");
        }
    }

    pub fn set_status(&self, text: &str) {
        *self.status.lock().unwrap() = text.into();
    }

    pub fn notify(&self, title: &str, body: &str) {
        if let Err(e) = self.app.notification().builder().title(title).body(body).show() {
            eprintln!("seimei: notification failed: {e}");
        }
    }

    fn set(&self, change: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.lock().unwrap();
        change(&mut s);
        let text = serde_json::to_vec_pretty(&*s).expect("settings encode");
        if let Err(e) = device::write(&self.dir.join(SETTINGS), &text, false) {
            eprintln!("seimei: settings not saved: {e}");
        }
    }

    fn start(self: &Arc<Self>, pairing: Pairing, key: SigningKey) {
        if let Some(b) = pairing.brand.as_deref() {
            self.set_brand(b);
        }
        let desk = Arc::downgrade(self);
        let on_login: device::OnLogin = Box::new(move |token, ended| {
            if let Some(desk) = desk.upgrade() {
                desk.on_login(token, ended);
            }
        });
        let session = Arc::new(Session::new(pairing, key, on_login));
        *self.session.lock().unwrap() = Some(session.clone());
        let link = async_runtime::spawn(link::serve(self.clone(), session.clone()));
        let push = async_runtime::spawn(notify::listen(self.clone(), session.clone()));
        let presence = async_runtime::spawn(self.clone().presence(session.clone()));
        let fresh = async_runtime::spawn(self.clone().fresh(session.clone()));
        let brand_sync = async_runtime::spawn(self.clone().refresh_brand(session));
        *self.tasks.lock().unwrap() = vec![link, push, presence, fresh, brand_sync];
    }

    /// Refreshes the server's configured brand name from /api/hello after startup.
    async fn refresh_brand(self: Arc<Self>, session: Arc<Session>) {
        if let Ok(b) = session.server.hello().await {
            self.set_brand(&b);
        }
    }

    /// Reports window focus changes so the server delivers OS notifications while the window is unfocused.
    async fn presence(self: Arc<Self>, session: Arc<Session>) {
        let mut rx = self.focus.subscribe();
        while rx.changed().await.is_ok() {
            let focused = *rx.borrow_and_update();
            if !self.page.load(SeqCst) {
                continue;
            }
            let _ = session.post("api/presence", json!({"focused": focused})).await;
        }
    }

    /// Logs in again an hour before the session ends, so the page's cookie never expires under it.
    async fn fresh(self: Arc<Self>, session: Arc<Session>) {
        loop {
            tokio::time::sleep(Duration::from_secs(600)).await;
            if let Err(Error::Unpaired) = session.token().await {
                return self.forget(&session, &Error::Unpaired.to_string());
            }
        }
    }

    /// Ends the pairing on this computer and shows the pairing page with `note`, unless `session` was already replaced.
    pub fn forget(self: &Arc<Self>, session: &Arc<Session>, note: &str) {
        {
            let mut current = self.session.lock().unwrap();
            if !current.as_ref().is_some_and(|c| Arc::ptr_eq(c, session)) {
                return;
            }
            *current = None;
        }
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        self.link.lock().unwrap().take();
        device::forget(&self.dir);
        self.set_brand(device::DEFAULT_BRAND);
        *self.note.lock().unwrap() = note.into();
        self.set_status(UNPAIRED);
        self.page.store(false, SeqCst);
        self.navigate(LOCAL);
        self.show();
    }

    fn unpair(self: &Arc<Self>) {
        let Some(session) = self.session() else { return self.show() };
        let desk = self.clone();
        async_runtime::spawn(async move {
            let path = format!("api/devices/{}/revoke", session.pairing.device);
            let note = match session.post(&path, json!({})).await {
                Ok(_) | Err(Error::Unpaired) => Error::Unpaired.to_string(),
                Err(e) => format!("Unpaired here only: the server wasn't told ({e}). Remove this computer there too."),
            };
            desk.forget(&session, &note);
        });
    }

    async fn pair(self: Arc<Self>, server: &str, code: &str, name: &str) -> Result<(), String> {
        if self.session().is_some() {
            return Err("This computer is already paired: unpair it in the tray menu first.".into());
        }
        let base = device::normalize(server)?;
        let name: String = name.trim().chars().take(60).collect();
        let name = if name.is_empty() { host_name() } else { name };
        let server = device::Server::new(&base);
        let brand = server.hello().await?;
        let key = device::new_key();
        let device = server.claim(code.trim(), &name, &key).await?;
        let pairing = Pairing { server: base, device, name, brand: Some(brand.clone()) };
        device::save(&self.dir, &pairing, &key)?;
        self.set_brand(&brand);
        self.note.lock().unwrap().clear();
        self.start(pairing, key);
        self.open_page();
        Ok(())
    }

    fn window(&self) -> Option<WebviewWindow> {
        self.app.get_webview_window("main")
    }

    fn navigate(&self, to: &str) {
        if let (Some(w), Ok(url)) = (self.window(), Url::parse(to)) {
            let _ = w.navigate(url);
        }
    }

    fn show(self: &Arc<Self>) {
        let Some(w) = self.window() else { return };
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        if self.session().is_some() && !self.page.load(SeqCst) {
            self.open_page();
        }
    }

    /// Hides to the tray and closes the page, so the server sends pushes to this computer again.
    fn hide(&self) {
        let Some(w) = self.window() else { return };
        let _ = w.hide();
        if self.page.swap(false, SeqCst) {
            self.navigate("about:blank");
        }
    }

    /// Logs in and loads the server's page; while the server can't be reached the pairing page says so and it tries again.
    fn open_page(self: &Arc<Self>) {
        let Some(session) = self.session() else { return };
        self.page.store(true, SeqCst);
        let turn = self.opened.fetch_add(1, SeqCst) + 1;
        let desk = self.clone();
        async_runtime::spawn(async move {
            for tries in 0.. {
                let login = session.token().await;
                if !desk.page.load(SeqCst) || desk.opened.load(SeqCst) != turn {
                    return;
                }
                match login {
                    Ok(token) => return desk.load(&session, &token, true),
                    Err(Error::Unpaired) => return desk.forget(&session, &Error::Unpaired.to_string()),
                    Err(e) => {
                        *desk.note.lock().unwrap() = format!("{}. Trying again.", e.to_string().trim_end_matches('.'));
                        if tries == 0 {
                            desk.navigate(LOCAL);
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }

    /// Sets the session cookie, then loads the page if `open`: both on the main thread, where they run in order.
    fn load(&self, session: &Session, token: &str, open: bool) {
        let (Some(w), Some(cookie)) = (self.window(), session_cookie(&session.pairing.server, token)) else { return };
        let page = Url::parse(&format!("{}/", session.pairing.server)).ok().filter(|_| open);
        if open {
            self.note.lock().unwrap().clear();
        }
        let _ = self.app.run_on_main_thread(move || {
            if let Err(e) = w.set_cookie(cookie) {
                eprintln!("seimei: the session cookie wasn't set: {e}");
            }
            if let Some(page) = page {
                let _ = w.navigate(page);
            }
        });
    }

    /// After each login the page's cookie gets the new token; a page whose session may have ended is loaded again.
    fn on_login(&self, token: &str, ended: bool) {
        if let Some(session) = self.session().filter(|_| self.page.load(SeqCst)) {
            self.load(&session, token, ended);
        }
    }
}

impl Host for Desktop {
    fn brand(&self) -> String {
        Desktop::brand(self)
    }

    fn set_status(&self, text: &str) {
        Desktop::set_status(self, text);
    }

    fn notify(&self, title: &str, body: &str) {
        Desktop::notify(self, title, body);
    }

    fn forget(self: &Arc<Self>, session: &Arc<Session>, note: &str) {
        Desktop::forget(self, session, note);
    }

    fn linked(&self, tx: UnboundedSender<String>) {
        Desktop::linked(self, tx);
    }

    fn unlink(&self, tx: &UnboundedSender<String>) {
        let mut link = self.link.lock().unwrap();
        if link.as_ref().is_some_and(|l| l.same_channel(tx)) {
            *link = None;
        }
    }

    fn answer(&self, op: &str, args: &Value, open: &AtomicBool) -> Result<Value, String> {
        Desktop::answer(self, op, args, open)
    }

    fn halt(&self) {
        Desktop::halt(self);
    }
}

/// The page's session cookie, as the server names it for its scheme.
fn session_cookie(server: &str, token: &str) -> Option<Cookie<'static>> {
    let url = Url::parse(server).ok()?;
    let host = url.host_str()?;
    let text = if url.scheme() == "https" {
        format!("__Host-seimei={token}; Domain={host}; Path=/; Secure; HttpOnly; SameSite=Lax")
    } else {
        format!("seimei={token}; Domain={host}; Path=/; HttpOnly; SameSite=Lax")
    };
    Cookie::parse(text).ok()
}

fn same_origin(url: &Url, server: &str) -> bool {
    Url::parse(server).is_ok_and(|s| s.origin() == url.origin())
}

/// What the window may show: the pairing page, about:blank and the paired server's origin.
fn allowed(url: &Url, server: Option<&str>) -> bool {
    url.as_str() == "about:blank"
        || Url::parse(LOCAL).is_ok_and(|local| local.scheme() == url.scheme() && local.host() == url.host())
        || server.is_some_and(|s| same_origin(url, s))
}

fn open_outside(url: &Url) {
    if matches!(url.scheme(), "http" | "https")
        && let Err(e) = run::open(url.as_str())
    {
        eprintln!("seimei: {e}");
    }
}

fn host_name() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(all(unix, not(target_os = "macos")))]
    let name = fs::read_to_string("/proc/sys/kernel/hostname").ok();
    name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "computer".into())
}

#[tauri::command]
async fn pair(desk: State<'_, Arc<Desktop>>, server: String, code: String, name: String) -> Result<(), String> {
    desk.inner().clone().pair(&server, &code, &name).await
}

#[tauri::command]
fn status(desk: State<'_, Arc<Desktop>>) -> Value {
    let session = desk.session();
    let server = session.as_ref().map(|s| s.pairing.server.clone());
    let note = desk.note.lock().unwrap().clone();
    json!({"paired": session.is_some(), "server": server, "name": desk.name(), "brand": desk.brand(), "note": note})
}

fn window(app: &AppHandle, desk: &Arc<Desktop>, url: WebviewUrl, visible: bool) -> tauri::Result<()> {
    let server = |desk: &std::sync::Weak<Desktop>| desk.upgrade()?.session().map(|s| s.pairing.server.clone());
    let (nav, new, close) = (Arc::downgrade(desk), Arc::downgrade(desk), Arc::downgrade(desk));
    let w = WebviewWindowBuilder::new(app, "main", url)
        .title(desk.brand())
        .inner_size(1100.0, 800.0)
        .min_inner_size(380.0, 480.0)
        .visible(visible)
        .on_navigation(move |url| {
            let ok = allowed(url, server(&nav).as_deref());
            if !ok {
                open_outside(url);
            }
            ok
        })
        .on_new_window(move |url, _| {
            match (new.upgrade(), server(&new)) {
                (Some(desk), Some(s)) if same_origin(&url, &s) => {
                    async_runtime::spawn(async move { desk.navigate(url.as_str()) });
                }
                _ => open_outside(&url),
            }
            NewWindowResponse::Deny
        })
        .build()?;
    w.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Some(desk) = close.upgrade() {
                desk.hide();
            }
        }
        WindowEvent::Focused(focused) => {
            if let Some(desk) = close.upgrade() {
                let _ = desk.focus.send(*focused);
            }
        }
        _ => {}
    });
    Ok(())
}

/// The tray and its menu; returns the status and open items so their labels track status and brand.
fn tray(app: &AppHandle, desk: &Arc<Desktop>) -> tauri::Result<(MenuItem<Wry>, MenuItem<Wry>)> {
    let s = *desk.settings.lock().unwrap();
    let at_login = app.autolaunch().is_enabled().unwrap_or(false);
    let b = desk.brand();
    let state = MenuItem::with_id(app, "state", &b, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", format!("Open {b}"), true, None::<&str>)?;
    let control = CheckMenuItem::with_id(app, "control", "Allow control", true, s.control, None::<&str>)?;
    let commands = CheckMenuItem::with_id(app, "commands", "Allow commands", true, s.commands, None::<&str>)?;
    let login = CheckMenuItem::with_id(app, "login", "Start at login", true, at_login, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", "Stop the agent", true, None::<&str>)?;
    let unpair = MenuItem::with_id(app, "unpair", "Unpair", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let lines = [PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?];
    let items: [&dyn IsMenuItem<Wry>; 10] =
        [&state, &open, &lines[0], &control, &commands, &login, &lines[1], &stop, &unpair, &quit];
    let menu = Menu::with_items(app, &items)?;
    let icon =
        app.default_window_icon().cloned().ok_or(tauri::Error::InvalidIcon(std::io::ErrorKind::NotFound.into()))?;
    let desk = desk.clone();
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip(&b)
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => desk.show(),
            "control" => desk.set(|s| s.control = control.is_checked().unwrap_or(true)),
            "commands" => desk.set(|s| s.commands = commands.is_checked().unwrap_or(false)),
            "login" => {
                let on = login.is_checked().unwrap_or(false);
                let done = if on { app.autolaunch().enable() } else { app.autolaunch().disable() };
                if let Err(e) = done {
                    eprintln!("seimei: start at login: {e}");
                    let _ = login.set_checked(!on);
                }
            }
            "stop" => desk.stop(),
            "unpair" => desk.unpair(),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok((state, open))
}

/// Keeps the tray's tooltip and the menu's first line current: whether the agent used input in the last 10 s, else the link's status.
/// Linux trays show no tooltip, so the menu line is the one that shows there.
async fn indicate(desk: Arc<Desktop>, state: MenuItem<Wry>, open: MenuItem<Wry>) {
    let mut last = String::new();
    let mut last_brand = String::new();
    loop {
        let b = desk.brand();
        if b != last_brand {
            let _ = open.set_text(format!("Open {b}"));
            last_brand = b.clone();
        }
        let used = desk.used.lock().unwrap().is_some_and(|at| at.elapsed() < Duration::from_secs(10));
        let text = if desk.switches().blocked {
            format!("{b}: input is blocked for a minute")
        } else if used {
            format!("{b}: the agent is using this computer")
        } else {
            format!("{b}: {}", desk.status.lock().unwrap())
        };
        if text != last {
            let _ = state.set_text(&text);
            if let Some(tray) = desk.app.tray_by_id("main") {
                let _ = tray.set_tooltip(Some(&text));
            }
            last = text;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn setup(app: &mut tauri::App, hidden: bool) -> Result<(), Box<dyn std::error::Error>> {
    // The local folder, not the roaming one: the device key must not follow a roaming profile to other computers.
    let dir = app.path().app_local_data_dir()?;
    fs::create_dir_all(&dir)?;
    let settings = fs::read(dir.join(SETTINGS)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let paired = device::load(&dir);
    let initial_brand = device::normalize_brand(paired.as_ref().and_then(|(p, _)| p.brand.as_deref()));
    let desk = Arc::new(Desktop {
        app: app.handle().clone(),
        dir: dir.clone(),
        settings: Mutex::new(settings),
        session: Mutex::new(None),
        tasks: Mutex::new(vec![]),
        blocked: Mutex::new(None),
        stopping: Mutex::new(None),
        used: Mutex::new(None),
        status: Mutex::new(UNPAIRED.into()),
        brand: Mutex::new(initial_brand),
        note: Mutex::new(String::new()),
        link: Mutex::new(None),
        page: AtomicBool::new(false),
        opened: AtomicU64::new(0),
        focus: watch::channel(true).0,
        machine: {
            #[cfg(target_os = "macos")]
            {
                let handle = app.handle().clone();
                link::Local::with_main_thread(Arc::new(move |f| {
                    handle.run_on_main_thread(f).map_err(|e| e.to_string())
                }))
            }
            #[cfg(not(target_os = "macos"))]
            link::Local::new()
        },
    });
    app.manage(desk.clone());
    let visible = !(hidden && paired.is_some());
    let url = if paired.is_some() {
        WebviewUrl::External(Url::parse("about:blank")?)
    } else {
        WebviewUrl::App("index.html".into())
    };
    window(app.handle(), &desk, url, visible)?;
    let (state, open) = tray(app.handle(), &desk)?;
    let d = desk.clone();
    app.notification().on_action(move |a| {
        if a.action_id() == "tap" {
            d.show();
        }
    })?;
    let d = desk.clone();
    let stop_key = app.global_shortcut().on_shortcut(SHORTCUT, move |_, _, e| {
        if e.state == ShortcutState::Pressed {
            d.stop();
        }
    });
    if let Err(e) = stop_key {
        eprintln!("seimei: the stop key {SHORTCUT} is not available here: {e}");
    }
    if let Some((pairing, key)) = paired {
        desk.start(pairing, key);
        if visible {
            desk.open_page();
        }
    }
    async_runtime::spawn(indicate(desk, state, open));
    Ok(())
}

fn main() {
    let hidden = std::env::args().any(|a| a == "--hidden");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(desk) = app.try_state::<Arc<Desktop>>() {
                desk.inner().show();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![pair, status])
        .setup(move |app| setup(app, hidden))
        .build(tauri::generate_context!())
        .expect("seimei failed to start");
    app.run(|app, event| {
        if let RunEvent::Exit = event
            && let Some(desk) = app.try_state::<Arc<Desktop>>()
        {
            desk.machine.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies() {
        let c = session_cookie("https://h.example:8443/seimei", "t0k").unwrap();
        assert_eq!((c.name(), c.value(), c.domain(), c.path()), ("__Host-seimei", "t0k", Some("h.example"), Some("/")));
        assert_eq!(
            (c.secure(), c.http_only(), c.same_site()),
            (Some(true), Some(true), Some(tauri::webview::cookie::SameSite::Lax))
        );
        let c = session_cookie("http://localhost:8417", "t0k").unwrap();
        assert_eq!((c.name(), c.domain(), c.secure()), ("seimei", Some("localhost"), None));
    }

    #[test]
    fn stop_key() {
        use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
        let key: Shortcut = SHORTCUT.parse().unwrap();
        assert!(key.matches(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT, Code::Escape));
    }

    #[test]
    fn navigation() {
        let url = |s: &str| Url::parse(s).unwrap();
        let server = Some("https://h.example:8443/seimei");
        assert!(allowed(&url(LOCAL), None));
        assert!(allowed(&url("about:blank"), None));
        assert!(allowed(&url("https://h.example:8443/seimei/login.html"), server));
        assert!(allowed(&url("https://h.example:8443/other"), server));
        assert!(!allowed(&url("https://h.example/seimei/"), server));
        assert!(!allowed(&url("http://h.example:8443/seimei/"), server));
        assert!(!allowed(&url("https://evil.example/"), server));
        assert!(!allowed(&url("https://h.example:8443/seimei/"), None));
        assert!(!allowed(&url("file:///etc/passwd"), server));
    }
}
