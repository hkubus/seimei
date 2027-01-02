//! Native desktop app shell: tray icon, autostart, single-instance guard, and presence state.

use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use auto_launch::AutoLaunchBuilder;
use seimei_client::util;
use tokio::sync::{broadcast, watch};
#[cfg(not(target_os = "linux"))]
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
#[cfg(not(target_os = "linux"))]
use tray_icon::{Icon as TrayIconImage, TrayIcon, TrayIconBuilder};

pub(crate) const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../icons/32x32.png");

static GLOBAL_HOST: OnceLock<Arc<GpuiHost>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceState {
    pub view: String,
    pub focused: bool,
}

impl Default for PresenceState {
    fn default() -> Self {
        PresenceState { view: "chat".into(), focused: true }
    }
}

/// Lifecycle events broadcast to `main.rs` and `SeimeiApp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    /// Open or focus the main window (tray Open or second-instance launch).
    ShowWindow,
    /// Terminate the entire process (tray Quit).
    Quit,
    /// Server brand name changed (from `/api/hello`).
    BrandChanged { brand: String },
    /// Autostart state changed from a tray/menu action.
    AutostartChanged { enabled: bool },
}

pub struct GpuiHost {
    brand: Mutex<String>,
    presence_tx: watch::Sender<PresenceState>,
    events_tx: broadcast::Sender<HostEvent>,
    shutdown_tx: watch::Sender<bool>,
}

impl GpuiHost {
    /// Creates and registers the process-wide `GpuiHost` owned by `main.rs`.
    pub fn init_global() -> Arc<Self> {
        GLOBAL_HOST.get_or_init(Self::new_isolated).clone()
    }

    /// Returns the process-wide `GpuiHost`, if initialized by `main.rs`.
    pub fn global() -> Option<Arc<Self>> {
        GLOBAL_HOST.get().cloned()
    }

    /// Returns the process-wide `GpuiHost` when initialized, or creates a standalone instance.
    pub fn new() -> Arc<Self> {
        if let Some(existing) = GLOBAL_HOST.get() {
            return existing.clone();
        }
        Self::new_isolated()
    }

    /// Creates a fresh non-global `GpuiHost` (useful in tests).
    pub fn new_isolated() -> Arc<Self> {
        let (presence_tx, _) = watch::channel(PresenceState::default());
        let (events_tx, _) = broadcast::channel(64);
        let (shutdown_tx, _) = watch::channel(false);
        Arc::new(GpuiHost { brand: Mutex::new(util::DEFAULT_BRAND.into()), presence_tx, events_tx, shutdown_tx })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HostEvent> {
        self.events_tx.subscribe()
    }

    pub fn request_show(&self) {
        let _ = self.events_tx.send(HostEvent::ShowWindow);
    }

    pub fn request_quit(&self) {
        let _ = self.events_tx.send(HostEvent::Quit);
    }

    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    /// Wakes long-lived tray loops when the application is shutting down.
    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn brand(&self) -> String {
        self.brand.lock().unwrap().clone()
    }

    pub fn set_brand(&self, raw: &str) {
        let next = util::normalize_brand(Some(raw));
        let mut cur = self.brand.lock().unwrap();
        if *cur == next {
            return;
        }
        *cur = next.clone();
        drop(cur);
        let _ = self.events_tx.send(HostEvent::BrandChanged { brand: next });
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.presence_tx.send_if_modified(|cur| {
            if cur.focused == focused {
                false
            } else {
                cur.focused = focused;
                true
            }
        });
    }

    pub fn set_view(&self, view: impl Into<String>) {
        let view = view.into();
        self.presence_tx.send_if_modified(|cur| {
            if cur.view == view {
                false
            } else {
                cur.view = view;
                true
            }
        });
    }

    pub fn set_presence(&self, view: impl Into<String>, focused: bool) {
        let next = PresenceState { view: view.into(), focused };
        self.presence_tx.send_if_modified(|cur| {
            if *cur == next {
                false
            } else {
                *cur = next;
                true
            }
        });
    }

    pub fn current_presence(&self) -> PresenceState {
        self.presence_tx.borrow().clone()
    }

    pub fn autostart(&self) -> bool {
        autostart_enabled()
    }

    pub fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        set_autostart(enabled)?;
        let _ = self.events_tx.send(HostEvent::AutostartChanged { enabled });
        Ok(())
    }

    /// Marks the process as shutting down so tray and hotkey loops stop.
    /// Idempotent so calling from both `on_app_quit` and `SeimeiApp::drop` is always safe.
    pub fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
    }
}

// ---------- autostart (XDG .desktop / macOS LaunchAgent / Windows Run key) ----------

fn build_auto_launch() -> Result<auto_launch::AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| format!("couldn't locate executable: {e}"))?;
    let exe_str = exe.to_str().ok_or_else(|| "executable path is not valid UTF-8".to_string())?;
    let mut b = AutoLaunchBuilder::new();
    b.set_app_name("seimei").set_app_path(exe_str).set_args(&["--hidden"]);
    #[cfg(target_os = "linux")]
    b.set_linux_launch_mode(auto_launch::LinuxLaunchMode::XdgAutostart);
    #[cfg(target_os = "macos")]
    b.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    #[cfg(target_os = "windows")]
    b.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    b.build().map_err(|e| e.to_string())
}

pub fn autostart_enabled() -> bool {
    build_auto_launch().and_then(|a| a.is_enabled().map_err(|e| e.to_string())).unwrap_or(false)
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let auto = build_auto_launch()?;
    if enabled { auto.enable() } else { auto.disable() }.map_err(|e| e.to_string())
}

// ---------- single-instance lock & IPC show signal ----------

pub struct SingleInstanceGuard {
    _lock_file: File,
    ipc_path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&self.ipc_path);
    }
}

pub enum SingleInstance {
    Primary(SingleInstanceGuard),
    Secondary,
}

#[cfg(unix)]
fn unix_socket_path(data_dir: &Path) -> PathBuf {
    let direct = data_dir.join("instance.sock");
    // Unix domain socket paths are capped around 104-108 bytes across macOS and Linux.
    if direct.as_os_str().len() <= 95 {
        return direct;
    }
    let mut h = DefaultHasher::new();
    data_dir.hash(&mut h);
    std::env::temp_dir().join(format!("seimei-inst-{:016x}.sock", h.finish()))
}

#[cfg(unix)]
fn signal_primary_unix(sock_path: &Path) -> bool {
    use std::os::unix::net::UnixStream;
    for _ in 0..10 {
        if let Ok(mut stream) = UnixStream::connect(sock_path) {
            let _ = stream.write_all(b"show\n");
            let _ = stream.flush();
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

#[cfg(windows)]
fn signal_primary_windows(port_path: &Path) -> bool {
    use std::net::TcpStream;
    for _ in 0..10 {
        if let Ok(text) = fs::read_to_string(port_path) {
            let mut parts = text.split_whitespace();
            if let (Some(port_str), Some(nonce)) = (parts.next(), parts.next())
                && let Ok(port) = port_str.parse::<u16>()
                && let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port))
            {
                let _ = writeln!(stream, "show {nonce}");
                let _ = stream.flush();
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

/// Acquires an exclusive per-data-dir instance lock.
/// A second launch signals the running instance to show/focus its window and returns `Secondary`.
pub fn acquire_single_instance(data_dir: &Path, on_show: Arc<dyn Fn() + Send + Sync>) -> SingleInstance {
    let _ = fs::create_dir_all(data_dir);
    let lock_path = data_dir.join("instance.lock");
    let lock_file = match OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("seimei: single-instance lock open failed: {e}");
            // Proceed rather than blocking launch on an unusual filesystem.
            return SingleInstance::Primary(SingleInstanceGuard {
                _lock_file: File::open(&lock_path).unwrap_or_else(|_| {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(std::env::temp_dir().join("seimei-fallback.lock"))
                        .expect("fallback lock")
                }),
                ipc_path: PathBuf::new(),
                stop: Arc::new(AtomicBool::new(false)),
            });
        }
    };

    if lock_file.try_lock().is_err() {
        #[cfg(unix)]
        {
            let sock_path = unix_socket_path(data_dir);
            let _ = signal_primary_unix(&sock_path);
        }
        #[cfg(windows)]
        {
            let port_path = data_dir.join("instance.port");
            let _ = signal_primary_windows(&port_path);
        }
        return SingleInstance::Secondary;
    }

    let stop = Arc::new(AtomicBool::new(false));

    #[cfg(unix)]
    let ipc_path = {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        let sock_path = unix_socket_path(data_dir);
        let _ = fs::remove_file(&sock_path);
        if let Ok(listener) = UnixListener::bind(&sock_path) {
            let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
            let stop_c = stop.clone();
            let _ = std::thread::Builder::new().name("seimei-instance".into()).spawn(move || {
                for incoming in listener.incoming() {
                    if stop_c.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let mut buf = [0u8; 32];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.trim() == "show") {
                            on_show();
                        }
                    }
                }
            });
        }
        sock_path
    };

    #[cfg(windows)]
    let ipc_path = {
        use std::net::TcpListener;
        let port_path = data_dir.join("instance.port");
        if let Ok(listener) = TcpListener::bind("127.0.0.1:0")
            && let Ok(addr) = listener.local_addr()
        {
            let mut h = DefaultHasher::new();
            std::process::id().hash(&mut h);
            std::time::Instant::now().hash(&mut h);
            let nonce = format!("{:016x}", h.finish());
            let _ = util::write(&port_path, format!("{} {nonce}\n", addr.port()).as_bytes(), true);
            let stop_c = stop.clone();
            let _ = std::thread::Builder::new().name("seimei-instance".into()).spawn(move || {
                let want = format!("show {nonce}");
                for incoming in listener.incoming() {
                    if stop_c.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let mut buf = [0u8; 64];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.trim() == want) {
                            on_show();
                        }
                    }
                }
            });
        }
        port_path
    };

    SingleInstance::Primary(SingleInstanceGuard { _lock_file: lock_file, ipc_path, stop })
}

// ---------- system tray icon & menu ----------

#[cfg(not(target_os = "linux"))]
fn load_tray_icon() -> Result<TrayIconImage, String> {
    static CACHED: OnceLock<(Vec<u8>, u32, u32)> = OnceLock::new();
    let (rgba, w, h) = CACHED.get_or_init(|| {
        if let Ok(img) = image::load_from_memory(TRAY_ICON_PNG) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return (rgba.into_raw(), w, h);
        }
        let mut px = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            px.extend_from_slice(&[92, 74, 114, 255]);
        }
        (px, 16, 16)
    });
    TrayIconImage::from_rgba(rgba.clone(), *w, *h).map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
struct TrayHandles {
    tray: TrayIcon,
    state: MenuItem,
    open: MenuItem,
    login: CheckMenuItem,
    last_text: String,
}

#[cfg(not(target_os = "linux"))]
fn build_tray_handles(host: &GpuiHost) -> Result<TrayHandles, String> {
    let at_login = host.autostart();
    let b = host.brand();
    let state = MenuItem::with_id("state", b.clone(), false, None);
    let open = MenuItem::with_id("open", format!("Open {b}"), true, None);
    let sep1 = PredefinedMenuItem::separator();
    let login = CheckMenuItem::with_id("login", "Start at login", true, at_login, None);
    let sep2 = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id("quit", "Quit", true, None);

    let items: [&dyn IsMenuItem; 6] = [&state, &open, &sep1, &login, &sep2, &quit];
    let menu = Menu::with_items(&items).map_err(|e| e.to_string())?;
    let icon = load_tray_icon()?;
    let tray = TrayIconBuilder::new()
        .with_id("main")
        .with_icon(icon)
        .with_tooltip(&b)
        .with_menu(Box::new(menu))
        .build()
        .map_err(|e| e.to_string())?;

    Ok(TrayHandles { tray, state, open, login, last_text: String::new() })
}

#[cfg(not(target_os = "linux"))]
fn refresh_tray_indicator(handles: &mut TrayHandles, host: &GpuiHost) {
    let b = host.brand();
    if b != handles.last_text {
        handles.state.set_text(&b);
        handles.open.set_text(format!("Open {b}"));
        let _ = handles.tray.set_tooltip(Some(&b));
        handles.last_text = b;
    }
}

/// Starts the OS system tray icon and menu.
/// Degrades gracefully without crashing in headless or trayless desktop sessions.
pub fn start_tray(host: Arc<GpuiHost>, rt: Arc<crate::runtime::AppRuntime>, cx: &gpui::App) {
    #[cfg(target_os = "linux")]
    {
        let _ = cx;
        crate::tray_linux::start(host, rt);
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = rt;
        let (menu_tx, mut menu_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let _ = menu_tx.send(event.id().as_ref().to_string());
        })));
        cx.spawn(async move |_cx| {
            let mut handles = match build_tray_handles(&host) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("seimei: tray unavailable: {e}");
                    return;
                }
            };
            refresh_tray_indicator(&mut handles, &host);
            let mut host_events = host.subscribe();
            let mut shutdown = host.shutdown_signal();
            loop {
                if host.is_shutting_down() || *shutdown.borrow() {
                    break;
                }
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                    Some(id) = menu_rx.recv() => match id.as_str() {
                        "open" => host.request_show(),
                        "login" => {
                            let on = !host.autostart();
                            if let Err(e) = host.set_autostart(on) {
                                eprintln!("seimei: start at login: {e}");
                                handles.login.set_checked(!on);
                            } else {
                                handles.login.set_checked(on);
                            }
                        }
                        "quit" => host.request_quit(),
                        _ => {}
                    },
                    ev = host_events.recv() => match ev {
                        Ok(HostEvent::BrandChanged { .. }) => refresh_tray_indicator(&mut handles, &host),
                        Ok(HostEvent::AutostartChanged { enabled }) => handles.login.set_checked(enabled),
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            refresh_tray_indicator(&mut handles, &host);
                            handles.login.set_checked(host.autostart());
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-gpui-host-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn single_instance_signals_primary_and_releases_on_drop() {
        let dir = temp_dir("single-inst");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        let first = acquire_single_instance(
            &dir,
            Arc::new(move || {
                hits_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let guard = match first {
            SingleInstance::Primary(g) => g,
            SingleInstance::Secondary => panic!("first instance must be primary"),
        };

        let second = acquire_single_instance(&dir, Arc::new(|| {}));
        assert!(matches!(second, SingleInstance::Secondary));

        for _ in 0..40 {
            if hits.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        drop(guard);
        let third = acquire_single_instance(&dir, Arc::new(|| {}));
        assert!(matches!(third, SingleInstance::Primary(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_icon_decodes() {
        #[cfg(target_os = "linux")]
        {
            let (w, h, bytes) = crate::tray_linux::load_icon_pixmap();
            assert!(w > 0 && h > 0 && bytes.len() == (w as usize) * (h as usize) * 4);
        }
        #[cfg(not(target_os = "linux"))]
        {
            assert!(load_tray_icon().is_ok());
        }
    }

    #[test]
    fn presence_updates_view_and_focus() {
        let host = GpuiHost::new_isolated();
        assert_eq!(host.current_presence(), PresenceState { view: "chat".into(), focused: true });

        host.set_view("agents");
        assert_eq!(host.current_presence(), PresenceState { view: "agents".into(), focused: true });

        host.set_window_focused(false);
        assert_eq!(host.current_presence(), PresenceState { view: "agents".into(), focused: false });

        host.set_presence("hidden", false);
        assert_eq!(host.current_presence(), PresenceState { view: "hidden".into(), focused: false });
    }

    #[test]
    fn brand_changes_broadcast() {
        let host = GpuiHost::new_isolated();
        assert_eq!(host.brand(), util::DEFAULT_BRAND);
        let mut rx = host.subscribe();
        host.set_brand("kuro");
        assert_eq!(host.brand(), "kuro");
        assert!(matches!(rx.try_recv(), Ok(HostEvent::BrandChanged { brand }) if brand == "kuro"));
        // The same name again sends nothing.
        host.set_brand("kuro");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn shutdown_is_idempotent() {
        let host = GpuiHost::new_isolated();
        host.shutdown();
        host.shutdown();
        assert!(host.is_shutting_down());
    }

    #[tokio::test]
    async fn shutdown_signal_does_not_lose_wakeup_before_wait() {
        let host = GpuiHost::new_isolated();
        let mut signal = host.shutdown_signal();
        host.shutdown();
        assert!(*signal.borrow());
        let changed = tokio::time::timeout(Duration::from_millis(200), signal.changed()).await;
        assert!(changed.is_ok(), "shutdown before wait must not lose the wakeup");
        assert!(*signal.borrow());
    }
}
