//! Native Material 3 Expressive GPUI desktop app for seimei.

mod app;
mod assets;
mod components;
mod host_daemon;
mod motion;
mod runtime;
mod shapes;
mod smooth_scroll;
mod state;
mod theme;
mod views;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Entity, QuitMode, Subscription, TextRenderingMode, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use seimei_host::device::{self, Session};

use crate::app::{LaunchConfig, SeimeiApp};
use crate::assets::{EmbeddedAssets, load_fonts};
use crate::host_daemon::{GpuiHost, HostEvent, SingleInstance};
use crate::runtime::AppRuntime;
use crate::state::ChatLane;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const APP_ID: &str = "com.hisamiowo.seimei.desktop";

struct CliLaunch {
    cfg: LaunchConfig,
    hidden: bool,
}

struct WindowFocusWatcher {
    _sub: Subscription,
}

struct ActiveWindow {
    handle: WindowHandle<SeimeiApp>,
    _focus_watcher: Entity<WindowFocusWatcher>,
}

/// Normalizes a CLI `--server` URL through `seimei_host::device::normalize()`.
/// Falls back to stripping whitespace, query, fragment, and trailing slash for LAN `http://` dev overrides.
fn normalize_cli_server(raw: &str) -> String {
    if let Ok(norm) = device::normalize(raw) {
        return norm;
    }
    let trimmed = raw.trim();
    if let Ok(u) = url::Url::parse(trimmed)
        && matches!(u.scheme(), "http" | "https")
    {
        let origin = u.origin().ascii_serialization();
        if origin != "null" {
            return format!("{origin}{}", u.path().trim_end_matches('/'));
        }
    }
    trimmed.trim_end_matches('/').to_string()
}

fn parse_args() -> CliLaunch {
    let mut cfg = LaunchConfig { window_size: (1100.0, 800.0), ..Default::default() };
    let mut hidden = false;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--server" if i + 1 < args.len() => {
                i += 1;
                cfg.server = Some(normalize_cli_server(&args[i]));
            }
            "--password" if i + 1 < args.len() => {
                i += 1;
                cfg.password = Some(args[i].clone());
            }
            "--route" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_route = Some(args[i].clone());
            }
            "--lane" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_lane = match args[i].as_str() {
                    "trajectory" | "t" => Some(ChatLane::Trajectory),
                    "tasks" | "k" => Some(ChatLane::Tasks),
                    _ => Some(ChatLane::Chat),
                };
            }
            "--theme" if i + 1 < args.len() => {
                i += 1;
                if let Some((preset, mode)) = args[i].split_once(':') {
                    cfg.theme_override = Some(preset.to_string());
                    cfg.mode_override = Some(mode.to_string());
                } else {
                    cfg.theme_override = Some(args[i].clone());
                }
            }
            "--size" if i + 1 < args.len() => {
                i += 1;
                if let Some((w, h)) = args[i].split_once('x')
                    && let (Ok(wf), Ok(hf)) = (w.parse::<f32>(), h.parse::<f32>())
                {
                    cfg.window_size = (wf, hf);
                }
            }
            "--open-sheet" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_sheet = Some(args[i].clone());
            }
            "--open-first-agent" => cfg.open_first_agent = true,
            "--tasks-view" if i + 1 < args.len() => {
                i += 1;
                cfg.tasks_view_all = args[i] == "all";
            }
            "--open-drawer" => cfg.open_drawer = true,
            "--freeze-motion" => cfg.freeze_motion = true,
            "--hidden" => hidden = true,
            _ => {}
        }
        i += 1;
    }
    CliLaunch { cfg, hidden }
}

fn open_main_window(cfg: LaunchConfig, host: &Arc<GpuiHost>, slot: &Rc<RefCell<Option<ActiveWindow>>>, cx: &mut App) {
    let (win_w, win_h) = cfg.window_size;
    let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        titlebar: Some(TitlebarOptions { title: Some(host.brand().into()), ..Default::default() }),
        window_min_size: Some(size(px(380.0), px(480.0))),
        ..Default::default()
    };

    let host_close = host.clone();
    let slot_close = slot.clone();
    let host_focus = host.clone();
    let watcher_cell: Rc<RefCell<Option<Entity<WindowFocusWatcher>>>> = Rc::new(RefCell::new(None));
    let watcher_out = watcher_cell.clone();

    let opened = cx.open_window(opts, move |window, cx| {
        window.on_window_should_close(cx, move |_window, _cx| {
            host_close.set_presence("hidden", false);
            slot_close.borrow_mut().take();
            true
        });
        let watcher = cx.new(|cx| {
            let sub = cx.observe_window_activation(window, move |_, window, _| {
                host_focus.set_window_focused(window.is_window_active());
            });
            WindowFocusWatcher { _sub: sub }
        });
        *watcher_out.borrow_mut() = Some(watcher);
        cx.new(|cx| SeimeiApp::new(cfg, window, cx))
    });

    match opened {
        Ok(handle) => {
            if let Some(watcher) = watcher_cell.borrow_mut().take() {
                *slot.borrow_mut() = Some(ActiveWindow { handle, _focus_watcher: watcher });
            }
            host.set_presence("chat", true);
            cx.activate(true);
        }
        Err(e) => eprintln!("seimei: failed to open window: {e}"),
    }
}

fn show_or_open_window(
    cfg: &LaunchConfig,
    host: &Arc<GpuiHost>,
    slot: &Rc<RefCell<Option<ActiveWindow>>>,
    cx: &mut App,
) {
    let existing = slot.borrow().as_ref().map(|w| w.handle);
    if let Some(handle) = existing {
        if handle
            .update(cx, |_, window, cx| {
                window.activate();
                cx.activate(true);
            })
            .is_ok()
        {
            host.set_window_focused(true);
            return;
        }
        slot.borrow_mut().take();
    }
    open_main_window(cfg.clone(), host, slot, cx);
}

/// Tunes gpui_ce_wgpu's glyph shader to match Linux browser (Skia) text weight instead of Zed's heavy defaults.
/// Must run single-threaded at process startup before spawning background runtimes or opening windows.
fn configure_font_rasterization_env() {
    for (key, val) in [
        ("ZED_FONTS_GAMMA", "1.2"),
        ("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST", "0.0"),
        ("ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST", "0.0"),
    ] {
        if std::env::var_os(key).is_none() {
            // SAFETY: called at the start of main() before any worker threads are spawned.
            unsafe { std::env::set_var(key, val) };
        }
    }
}

fn main() {
    configure_font_rasterization_env();
    let CliLaunch { cfg, hidden } = parse_args();
    let data_dir = seimei_client::cache::default_data_dir();

    // Enforce single-instance per data dir before booting GPUI so a second launch exits immediately.
    let instance_guard = if std::env::var_os("SEIMEI_ALLOW_MULTI").is_some() {
        None
    } else {
        match host_daemon::acquire_single_instance(
            &data_dir,
            Arc::new(|| {
                if let Some(host) = GpuiHost::global() {
                    host.request_show();
                }
            }),
        ) {
            SingleInstance::Primary(guard) => Some(guard),
            SingleInstance::Secondary => return,
        }
    };

    // Overlap device login and initial history fetch with GPUI/Vulkan/font initialization.
    if !hidden && cfg.server.is_none() {
        app::prewarm_paired_session(&data_dir);
    }

    let app = gpui_platform::application().with_assets(EmbeddedAssets).with_quit_mode(QuitMode::Explicit);
    app.on_reopen(|_cx| {
        if let Some(host) = GpuiHost::global() {
            host.request_show();
        }
    });

    app.run(move |cx| {
        load_fonts(cx);
        // Match web/Wayland grayscale text antialiasing instead of RGB subpixel fringes on dark surfaces.
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);

        // Install macOS main-thread trampoline before building GpuiHost so enigo keys ops run on main thread.
        host_daemon::install_main_thread_dispatcher(cx);

        let rt = AppRuntime::shared(data_dir.join("media"));
        let host = GpuiHost::init_global(data_dir.clone(), cfg.freeze_motion);
        let paired = device::load(&data_dir);
        let open_initially = !(hidden && paired.is_some());

        if let Some((pairing, key)) = paired
            && !open_initially
        {
            let session = Arc::new(Session::new(pairing, key, Box::new(|_, _| {})));
            host.set_presence("hidden", false);
            host.start(&rt, session);
        }

        let host_quit = host.clone();
        let rt_quit = rt.clone();
        cx.on_app_quit(move |_| {
            rt_quit.flush_chat_cache();
            host_quit.shutdown();
            async {}
        })
        .detach();

        let active_window: Rc<RefCell<Option<ActiveWindow>>> = Rc::new(RefCell::new(None));
        if open_initially {
            open_main_window(cfg.clone(), &host, &active_window, cx);
        }

        // Start tray and global hotkey after the initial window opens so GTK/X11 grabs do not delay first paint.
        let mut hotkey_guard =
            if !open_initially && !cfg.freeze_motion { host_daemon::start_global_hotkey(host.clone()) } else { None };
        if !open_initially && !cfg.freeze_motion {
            host_daemon::start_tray(host.clone(), rt.clone(), cx);
        }

        let mut rx = host.subscribe();
        let cfg_loop = cfg.clone();
        let host_loop = host.clone();
        let rt_loop = rt.clone();
        let slot_loop = active_window.clone();
        cx.spawn(async move |cx| {
            // Keep process-lifetime OS guards alive until quit.
            let _instance_guard = instance_guard;
            if open_initially && !cfg_loop.freeze_motion {
                cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                cx.update(|cx| {
                    hotkey_guard = host_daemon::start_global_hotkey(host_loop.clone());
                    host_daemon::start_tray(host_loop.clone(), rt_loop.clone(), cx);
                });
            }
            let _hotkey_guard = hotkey_guard;
            loop {
                match rx.recv().await {
                    Ok(HostEvent::ShowWindow | HostEvent::Forgotten { .. }) => {
                        cx.update(|cx| show_or_open_window(&cfg_loop, &host_loop, &slot_loop, cx));
                    }
                    Ok(HostEvent::BrandChanged { brand }) => {
                        cx.update(|cx| {
                            if let Some(handle) = slot_loop.borrow().as_ref().map(|w| w.handle) {
                                let _ = handle.update(cx, |_, window, _| window.set_window_title(&brand));
                            }
                        });
                    }
                    Ok(HostEvent::Quit) => {
                        cx.update(|cx| {
                            slot_loop.borrow_mut().take();
                            cx.quit();
                        });
                        break;
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::normalize_cli_server;

    #[test]
    fn normalizes_cli_server_urls() {
        assert_eq!(normalize_cli_server("seimei.example.com"), "https://seimei.example.com");
        assert_eq!(
            normalize_cli_server("  https://seimei.example.com:8443/seimei/#chat  "),
            "https://seimei.example.com:8443/seimei"
        );
        assert_eq!(normalize_cli_server("http://127.0.0.1:8431/"), "http://127.0.0.1:8431");
        assert_eq!(normalize_cli_server("http://192.168.1.10:8431/app/?foo=1#chat"), "http://192.168.1.10:8431/app");
    }
}
