//! Screens and windows: native niri/Wayland capture and IPC on Linux when running under niri, with xcap elsewhere and as fallback.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::fmt::Display;
#[cfg(target_os = "linux")]
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "linux")]
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{ExtendedColorType, ImageBuffer, ImageEncoder, RgbImage, RgbaImage};
use serde_json::{Value, json};
use xcap::{Monitor, Window};

/// The long edge of a full screenshot, so the agent sees it without another scaling.
pub const MAX_EDGE: u32 = 1568;
/// Region and window shots stay PNG up to this size.
const SMALL: usize = 800 * 1024;

/// A rectangle in the input API's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The size of a full screenshot: the long edge at most MAX_EDGE, never enlarged.
pub fn fit((w, h): (u32, u32)) -> (u32, u32) {
    let long = w.max(h);
    if long <= MAX_EDGE {
        return (w, h);
    }
    let s = MAX_EDGE as f64 / long as f64;
    (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
}

/// A screen's rect for enigo and its native size: xcap reports points on macOS, pixels on Windows and X11 pixels divided by Xft.dpi/96.
/// enigo moves in points on macOS and in pixels elsewhere, so only X11 gets the scale back, and Windows pixels are already native.
pub fn place(os: &str, (x, y, w, h): (i32, i32, u32, u32), scale: f32) -> (Rect, (u32, u32)) {
    let s = if scale > 0.0 { scale as f64 } else { 1.0 };
    let (x, y, w, h) = (x as f64, y as f64, w as f64, h as f64);
    let px = |v: f64| (v * s).round() as u32;
    match os {
        "macos" => (Rect { x, y, w, h }, (px(w), px(h))),
        "windows" => (Rect { x, y, w, h }, (w as u32, h as u32)),
        _ => (Rect { x: x * s, y: y * s, w: w * s, h: h * s }, (px(w), px(h))),
    }
}

/// A point of a full screenshot of `img` pixels in the input coordinates of the screen at `os`.
pub fn to_os(os: Rect, img: (u32, u32), x: f64, y: f64) -> Result<(i32, i32), String> {
    let (w, h) = (img.0 as f64, img.1 as f64);
    if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
        return Err(format!("{x},{y} is outside the screen, which is {}x{} in its screenshots.", img.0, img.1));
    }
    let px = (os.x + x * os.w / w).floor().min(os.x + os.w - 1.0);
    let py = (os.y + y * os.h / h).floor().min(os.y + os.h - 1.0);
    Ok((px as i32, py as i32))
}

/// A rectangle in input coordinates as pixels of the full screenshot of the screen at `os`.
pub fn to_shot(os: Rect, img: (u32, u32), r: Rect) -> [i64; 4] {
    let (sx, sy) = (img.0 as f64 / os.w, img.1 as f64 / os.h);
    [(r.x - os.x) * sx, (r.y - os.y) * sy, r.w * sx, r.h * sy].map(|v| v.round() as i64)
}

/// A region [x, y, w, h] of a full screenshot as a crop of the native capture, cut to the screen.
pub fn region(img: (u32, u32), native: (u32, u32), r: [f64; 4]) -> Result<(u32, u32, u32, u32), String> {
    if r[2] <= 0.0 || r[3] <= 0.0 {
        return Err("The region needs a width and a height.".into());
    }
    let (sx, sy) = (native.0 as f64 / img.0 as f64, native.1 as f64 / img.1 as f64);
    let x0 = (r[0] * sx).floor().clamp(0.0, native.0 as f64);
    let y0 = (r[1] * sy).floor().clamp(0.0, native.1 as f64);
    let x1 = ((r[0] + r[2]) * sx).ceil().clamp(0.0, native.0 as f64);
    let y1 = ((r[1] + r[3]) * sy).ceil().clamp(0.0, native.1 as f64);
    if x1 <= x0 || y1 <= y0 {
        return Err(format!("The region is outside the screen, which is {}x{} in its screenshots.", img.0, img.1));
    }
    Ok((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(any(target_os = "linux", test))]
fn is_niri_env(niri_socket: Option<&str>, xdg_desktop: Option<&str>) -> bool {
    if niri_socket.is_some_and(|s| !s.trim().is_empty()) {
        return true;
    }
    xdg_desktop.is_some_and(|d| d.to_ascii_lowercase().split(':').any(|p| p.trim() == "niri"))
}

pub fn niri() -> bool {
    #[cfg(target_os = "linux")]
    {
        let sock = std::env::var("NIRI_SOCKET").ok();
        let desk = std::env::var("XDG_CURRENT_DESKTOP").ok();
        is_niri_env(sock.as_deref(), desk.as_deref())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn hint(e: impl Display) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "Screen capture failed: {e}. Allow meimei in System Settings > Privacy & Security > Screen Recording, then open it again."
        )
    } else if niri() {
        format!("Screen capture failed: {e}. Under niri, install grim or check that niri msg can reach NIRI_SOCKET.")
    } else if wayland() {
        format!("Screen capture failed: {e}. On Wayland, capture depends on the compositor and its screenshot portal.")
    } else {
        format!("Screen capture failed: {e}.")
    }
}

/// Without Screen Recording, macOS still captures but leaves out the windows of other apps.
#[cfg(target_os = "macos")]
fn may_record() -> Result<(), String> {
    use core_graphics::access::ScreenCaptureAccess;
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ScreenCaptureAccess.preflight() {
        return Ok(());
    }
    if !ASKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        ScreenCaptureAccess.request();
    }
    Err(hint("meimei may not record the screen"))
}

enum ScreenSource {
    Xcap(Monitor),
    #[cfg(target_os = "linux")]
    Niri,
}

pub struct Screen {
    /// 1 for the first screen listed.
    pub id: usize,
    pub name: String,
    pub primary: bool,
    pub os: Rect,
    native: (u32, u32),
    source: ScreenSource,
}

impl Screen {
    /// The size of a full screenshot of this screen: what click coordinates refer to.
    pub fn shot_size(&self) -> (u32, u32) {
        fit(self.native)
    }
}

fn xcap_screens() -> Result<Vec<Screen>, String> {
    let mut out = vec![];
    for (i, monitor) in Monitor::all().map_err(hint)?.into_iter().enumerate() {
        let bounds = (
            monitor.x().map_err(hint)?,
            monitor.y().map_err(hint)?,
            monitor.width().map_err(hint)?,
            monitor.height().map_err(hint)?,
        );
        let (os, native) = place(std::env::consts::OS, bounds, monitor.scale_factor().unwrap_or(1.0));
        let name = monitor.name().unwrap_or_default();
        let primary = monitor.is_primary().unwrap_or(false);
        out.push(Screen { id: i + 1, name, primary, os, native, source: ScreenSource::Xcap(monitor) });
    }
    if out.is_empty() {
        return Err(hint("no screen found"));
    }
    Ok(out)
}

pub fn screens() -> Result<Vec<Screen>, String> {
    #[cfg(target_os = "linux")]
    if niri()
        && let Ok(list) = niri_screens()
    {
        return Ok(list);
    }
    xcap_screens()
}

/// The screen with that id, or the primary one.
pub fn pick(screens: &[Screen], id: Option<i64>) -> Result<&Screen, String> {
    match id {
        Some(id) => screens.iter().find(|s| s.id as i64 == id).ok_or_else(|| {
            let ids: Vec<String> = screens.iter().map(|s| s.id.to_string()).collect();
            format!("No screen {id}: the screens are {}.", ids.join(", "))
        }),
        None => Ok(screens.iter().find(|s| s.primary).unwrap_or(&screens[0])),
    }
}

/// The screens for the about op.
pub fn about() -> Value {
    let Ok(screens) = screens() else { return json!([]) };
    let mut out = vec![];
    for s in &screens {
        let (width, height) = s.shot_size();
        out.push(json!({"id": s.id, "name": s.name, "primary": s.primary, "width": width, "height": height}));
    }
    json!(out)
}

fn rgba_to_rgb(img: &RgbaImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let raw = img.as_raw();
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in raw.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    ImageBuffer::from_raw(w, h, rgb).expect("rgb dimensions match")
}

fn jpeg_rgb(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(rgb.as_raw(), rgb.width(), rgb.height(), ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn jpeg(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    jpeg_rgb(&rgba_to_rgb(img), quality)
}

fn png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    PngEncoder::new(&mut out)
        .write_image(img.as_raw(), img.width(), img.height(), ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// PNG when it is small enough, else the first JPEG quality that is.
fn compact(img: &RgbaImage, qualities: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    // Skip full PNG compression when raw RGB is far above the PNG size cap.
    if (img.width() as usize) * (img.height() as usize) * 3 <= SMALL * 2 {
        let data = png(img)?;
        if data.len() <= SMALL {
            return Ok((data, "image/png"));
        }
    }
    let rgb = rgba_to_rgb(img);
    let mut data = vec![];
    for &q in qualities {
        data = jpeg_rgb(&rgb, q)?;
        if data.len() <= SMALL {
            break;
        }
    }
    Ok((data, "image/jpeg"))
}

fn result(data: &[u8], mime: &str, (width, height): (u32, u32), screen: usize) -> Value {
    json!({"data": STANDARD.encode(data), "mime": mime, "width": width, "height": height, "screen": screen})
}

/// The screenshot op: a window, a region of a screen, or a whole screen.
pub fn shot(args: &Value) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    may_record()?;
    let screens = screens()?;
    if let Some(id) = args["window"].as_u64() {
        #[cfg(target_os = "linux")]
        if niri()
            && let Ok(res) = niri_shot_window(id, &screens)
        {
            return Ok(res);
        }
        let window = Window::all().map_err(hint)?.into_iter().find(|w| w.id().is_ok_and(|i| i as u64 == id));
        let window = window.ok_or_else(|| format!("No window {id}: list them with windows."))?;
        let img = window.capture_image().map_err(hint)?;
        let (data, mime) = compact(&img, &[80])?;
        let on = bounds(&window).map(|r| screen_of(&screens, r).id).unwrap_or(0);
        return Ok(result(&data, mime, img.dimensions(), on));
    }
    let screen = pick(&screens, args["screen"].as_i64())?;
    let raw = match &screen.source {
        ScreenSource::Xcap(monitor) => monitor.capture_image().map_err(hint)?,
        #[cfg(target_os = "linux")]
        ScreenSource::Niri => match niri_capture_output(&screen.name, screens.len() > 1) {
            Ok(img) => img,
            Err(niri_err) => xcap_capture_fallback(&screen.name, screen.id).map_err(|_| hint(niri_err))?,
        },
    };
    let full = screen.shot_size();
    if let Some(r) = args["region"].as_array() {
        let r: Vec<f64> = r.iter().filter_map(Value::as_f64).collect();
        let [x, y, w, h] = r[..] else { return Err("region takes [x, y, width, height].".into()) };
        let (x, y, w, h) = region(full, raw.dimensions(), [x, y, w, h])?;
        let part = imageops::crop_imm(&raw, x, y, w, h).to_image();
        let (data, mime) = compact(&part, &[90, 75])?;
        return Ok(result(&data, mime, (w, h), screen.id));
    }
    let img = if raw.dimensions() == full { raw } else { imageops::resize(&raw, full.0, full.1, FilterType::Triangle) };
    Ok(result(&jpeg(&img, 80)?, "image/jpeg", full, screen.id))
}

/// A window's bounds in input coordinates, which is what xcap reports on each OS; None when minimized.
fn bounds(w: &Window) -> Option<Rect> {
    if w.is_minimized().unwrap_or(false) {
        return None;
    }
    let (x, y) = (w.x().ok()? as f64, w.y().ok()? as f64);
    Some(Rect { x, y, w: w.width().ok()? as f64, h: w.height().ok()? as f64 })
}

/// The screen that holds a window's center, else the first one.
fn screen_of(screens: &[Screen], r: Rect) -> &Screen {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let inside = |s: &&Screen| (s.os.x..s.os.x + s.os.w).contains(&cx) && (s.os.y..s.os.y + s.os.h).contains(&cy);
    screens.iter().find(inside).unwrap_or(&screens[0])
}

/// The windows op; minimized windows have screen 0 and no bounds.
pub fn windows() -> Result<Value, String> {
    #[cfg(target_os = "linux")]
    if niri()
        && let Ok(list) = niri_windows()
    {
        return Ok(list);
    }
    let screens = screens()?;
    let mut out = vec![];
    for w in Window::all().map_err(hint)? {
        let Ok(id) = w.id() else { continue };
        let (app, title) = (w.app_name().unwrap_or_default(), w.title().unwrap_or_default());
        let focused = w.is_focused().unwrap_or(false);
        let (screen, [x, y, width, height]) = match bounds(&w) {
            Some(r) if r.w <= 0.0 || r.h <= 0.0 => continue,
            Some(r) => {
                let s = screen_of(&screens, r);
                (s.id, to_shot(s.os, s.shot_size(), r))
            }
            None => (0, [0; 4]),
        };
        out.push(json!({
            "id": id, "app": app, "title": title, "focused": focused, "minimized": screen == 0,
            "screen": screen, "x": x, "y": y, "width": width, "height": height,
        }));
    }
    Ok(json!(out))
}

#[cfg(target_os = "linux")]
static SHOT_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "linux")]
fn niri_socket() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("NIRI_SOCKET")
        && !raw.trim().is_empty()
    {
        let p = PathBuf::from(raw);
        if UnixStream::connect(&p).is_ok() {
            return Some(p);
        }
    }
    let run = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|r| !r.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(run)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("niri.") && n.ends_with(".sock")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, p)| p).find(|p| UnixStream::connect(p).is_ok())
}

#[cfg(target_os = "linux")]
fn niri_wayland_display(sock: &Path) -> Option<String> {
    let name = sock.file_name()?.to_str()?;
    let rest = name.strip_prefix("niri.")?.strip_suffix(".sock")?;
    let (display, _) = rest.rsplit_once('.')?;
    display.starts_with("wayland-").then(|| display.to_string())
}

#[cfg(target_os = "linux")]
fn niri_sock() -> Result<PathBuf, String> {
    niri_socket().ok_or_else(|| "niri socket is not listening".into())
}

#[cfg(target_os = "linux")]
fn niri_env() -> Result<Vec<(String, String)>, String> {
    let sock = niri_sock()?;
    let mut env = vec![("NIRI_SOCKET".to_string(), sock.display().to_string())];
    if !wayland()
        && let Some(wl) = niri_wayland_display(&sock)
    {
        env.push(("WAYLAND_DISPLAY".into(), wl));
    }
    Ok(env)
}

#[cfg(target_os = "linux")]
fn niri_ipc(request: &str) -> Result<Value, String> {
    let sock = niri_sock()?;
    let mut s = UnixStream::connect(sock).map_err(|e| format!("niri IPC: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    s.write_all(format!("{}\n", json!(request)).as_bytes()).map_err(|e| format!("niri IPC: {e}"))?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| format!("niri IPC: {e}"))?;
    let mut reply: Value = serde_json::from_str(&line).map_err(|e| format!("niri IPC: {e}"))?;
    if let Some(e) = reply.get("Err") {
        return Err(e.as_str().map(String::from).unwrap_or_else(|| e.to_string()));
    }
    let mut ok = reply["Ok"].take();
    Ok(if ok.is_object() && ok.get(request).is_some() { ok[request].take() } else { ok })
}

#[cfg(target_os = "linux")]
fn niri_outputs_to_screens(outputs: &Value, focused_output: Option<&str>) -> Vec<Screen> {
    let Some(map) = outputs.as_object() else { return vec![] };
    let mut raw = vec![];
    for (name, info) in map {
        let Some(logical) = info.get("logical").and_then(Value::as_object) else { continue };
        let Some(w) = logical.get("width").and_then(Value::as_f64).filter(|&v| v > 0.0) else { continue };
        let Some(h) = logical.get("height").and_then(Value::as_f64).filter(|&v| v > 0.0) else { continue };
        let x = logical.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = logical.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let scale = logical.get("scale").and_then(Value::as_f64).filter(|&s| s > 0.0).unwrap_or(1.0);
        raw.push((name.clone(), x, y, w, h, scale));
    }
    raw.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)).then_with(|| a.0.cmp(&b.0)));
    let primary_name = focused_output
        .filter(|f| raw.iter().any(|r| r.0 == *f))
        .map(String::from)
        .or_else(|| raw.iter().find(|r| r.1 == 0.0 && r.2 == 0.0).map(|r| r.0.clone()))
        .or_else(|| raw.first().map(|r| r.0.clone()));
    raw.into_iter()
        .enumerate()
        .map(|(i, (name, x, y, w, h, scale))| {
            let primary = primary_name.as_deref() == Some(name.as_str());
            let native = ((w * scale).round().max(1.0) as u32, (h * scale).round().max(1.0) as u32);
            Screen { id: i + 1, name, primary, os: Rect { x, y, w, h }, native, source: ScreenSource::Niri }
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn niri_screens() -> Result<Vec<Screen>, String> {
    let outputs = niri_ipc("Outputs")?;
    let focused = niri_ipc("FocusedOutput").ok().and_then(|v| v.get("name").and_then(Value::as_str).map(String::from));
    let out = niri_outputs_to_screens(&outputs, focused.as_deref());
    if out.is_empty() {
        return Err("no niri outputs found".into());
    }
    Ok(out)
}

#[cfg(target_os = "linux")]
fn niri_windows_to_json(windows: &Value, workspaces: &Value, screens: &[Screen]) -> Value {
    let ws_output: HashMap<i64, &str> = workspaces
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ws| Some((ws.get("id")?.as_i64()?, ws.get("output")?.as_str()?)))
        .collect();
    let mut out = vec![];
    for w in windows.as_array().into_iter().flatten() {
        let Some(id) = w.get("id").and_then(Value::as_i64) else { continue };
        let app = w.get("app_id").and_then(Value::as_str).unwrap_or_default();
        let title = w.get("title").and_then(Value::as_str).unwrap_or_default();
        let focused = w.get("is_focused") == Some(&Value::Bool(true));
        let output = w.get("workspace_id").and_then(Value::as_i64).and_then(|wid| ws_output.get(&wid).copied());
        let screen = output.and_then(|name| screens.iter().find(|s| s.name == name)).or_else(|| screens.first());
        let (screen_id, [x, y, width, height]) = match screen {
            Some(s) => {
                let layout = &w["layout"];
                let pair = |v: &Value| -> Option<(f64, f64)> {
                    let a = v.as_array()?;
                    Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
                };
                let (ww, wh) =
                    pair(&layout["window_size"]).or_else(|| pair(&layout["tile_size"])).unwrap_or((0.0, 0.0));
                let (wx, wy) = pair(&layout["tile_pos_in_workspace_view"]).unwrap_or((0.0, 0.0));
                let rect = Rect { x: s.os.x + wx, y: s.os.y + wy, w: ww, h: wh };
                (s.id, to_shot(s.os, s.shot_size(), rect))
            }
            None => (0, [0; 4]),
        };
        out.push(json!({
            "id": id, "app": app, "title": title, "focused": focused, "minimized": false,
            "screen": screen_id, "x": x, "y": y, "width": width, "height": height,
        }));
    }
    json!(out)
}

#[cfg(target_os = "linux")]
fn niri_windows() -> Result<Value, String> {
    let screens = niri_screens()?;
    let windows = niri_ipc("Windows")?;
    let workspaces = niri_ipc("Workspaces")?;
    Ok(niri_windows_to_json(&windows, &workspaces, &screens))
}

#[cfg(target_os = "linux")]
fn png_complete(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return false };
    if len < 8 || f.seek(SeekFrom::End(-8)).is_err() {
        return false;
    }
    let mut tail = [0u8; 8];
    f.read_exact(&mut tail).is_ok() && &tail == b"IEND\xaeB`\x82"
}

#[cfg(target_os = "linux")]
fn niri_action(args: &[&str], env: &[(String, String)]) -> Result<(), String> {
    let mut cmd = Command::new("niri");
    cmd.arg("msg").arg("action").args(args).envs(env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null());
    let out = cmd.output().map_err(|e| format!("niri msg: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("niri action {} failed", args[0]) } else { err });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn niri_shot_file(args: &[&str], env: &[(String, String)]) -> Result<RgbaImage, String> {
    let seq = SHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("seimei-desktop-shot-{}-{seq}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let p = path.display().to_string();
    let mut argv: Vec<&str> = args.to_vec();
    argv.extend(["--write-to-disk", "true", "--path", &p]);
    let res = (|| {
        niri_action(&argv, env)?;
        for _ in 0..60 {
            if path.metadata().is_ok_and(|m| m.len() > 0) && png_complete(&path) {
                return image::open(&path).map(|img| img.to_rgba8()).map_err(|e| format!("read screenshot: {e}"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("niri did not write the screenshot in time".into())
    })();
    let _ = std::fs::remove_file(&path);
    res
}

#[cfg(target_os = "linux")]
fn niri_capture_output(output_name: &str, multi_output: bool) -> Result<RgbaImage, String> {
    let env = niri_env()?;
    let grim = Command::new("grim")
        .args(["-o", output_name, "-t", "png", "-"])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .output();
    if let Ok(out) = grim
        && out.status.success()
        && !out.stdout.is_empty()
        && let Ok(img) = image::load_from_memory(&out.stdout)
    {
        return Ok(img.to_rgba8());
    }
    if multi_output {
        let _ = niri_action(&["focus-monitor", output_name], &env);
    }
    niri_shot_file(&["screenshot-screen"], &env)
}

#[cfg(target_os = "linux")]
fn niri_shot_window(wid: u64, screens: &[Screen]) -> Result<Value, String> {
    let env = niri_env()?;
    let id_str = wid.to_string();
    let img = niri_shot_file(&["screenshot-window", "--id", &id_str], &env)?;
    let (data, mime) = compact(&img, &[80])?;
    let on = (|| -> Option<usize> {
        let wins = niri_ipc("Windows").ok()?;
        let ws = niri_ipc("Workspaces").ok()?;
        let w = wins.as_array()?.iter().find(|w| w["id"].as_u64() == Some(wid))?;
        let wsid = w["workspace_id"].as_i64()?;
        let output = ws.as_array()?.iter().find(|s| s["id"].as_i64() == Some(wsid))?["output"].as_str()?;
        screens.iter().find(|s| s.name == output).map(|s| s.id)
    })()
    .unwrap_or(0);
    Ok(result(&data, mime, img.dimensions(), on))
}

#[cfg(target_os = "linux")]
fn xcap_capture_fallback(name: &str, id: usize) -> Result<RgbaImage, String> {
    let mons = Monitor::all().map_err(|e| e.to_string())?;
    let mon = mons
        .iter()
        .find(|m| m.name().ok().as_deref() == Some(name))
        .or_else(|| mons.get(id.saturating_sub(1)))
        .or_else(|| mons.first())
        .ok_or("no xcap monitor")?;
    mon.capture_image().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screenshot_sizes() {
        assert_eq!(fit((2880, 1800)), (1568, 980));
        assert_eq!(fit((1800, 2880)), (980, 1568));
        assert_eq!(fit((1280, 800)), (1280, 800));
        assert_eq!(fit((1568, 1000)), (1568, 1000));
        assert_eq!(fit((3840, 2160)), (1568, 882));
    }

    #[test]
    fn places_per_os() {
        // A Retina screen of 1440x900 points left of the main one.
        let (os, native) = place("macos", (-1440, 0, 1440, 900), 2.0);
        assert_eq!(os, Rect { x: -1440.0, y: 0.0, w: 1440.0, h: 900.0 });
        assert_eq!(native, (2880, 1800));
        // Windows reports pixels already, whatever the scale.
        let (os, native) = place("windows", (1920, 0, 2560, 1440), 1.5);
        assert_eq!(os, Rect { x: 1920.0, y: 0.0, w: 2560.0, h: 1440.0 });
        assert_eq!(native, (2560, 1440));
        // X11 with Xft.dpi 192: xcap halves the pixels, input wants them whole.
        let (os, native) = place("linux", (960, 0, 1280, 720), 2.0);
        assert_eq!(os, Rect { x: 1920.0, y: 0.0, w: 2560.0, h: 1440.0 });
        assert_eq!(native, (2560, 1440));
    }

    #[test]
    fn points_to_input() {
        let os = Rect { x: -1440.0, y: 0.0, w: 1440.0, h: 900.0 };
        let img = fit((2880, 1800));
        assert_eq!(to_os(os, img, 0.0, 0.0), Ok((-1440, 0)));
        assert_eq!(to_os(os, img, 784.0, 490.0), Ok((-720, 450)));
        assert_eq!(to_os(os, img, 1567.9, 979.9), Ok((-1, 899)));
        assert!(to_os(os, img, 1568.0, 10.0).is_err());
        assert!(to_os(os, img, -1.0, 10.0).is_err());
        let os = Rect { x: 1920.0, y: 0.0, w: 3840.0, h: 2160.0 };
        assert_eq!(to_os(os, fit((3840, 2160)), 100.0, 100.0), Ok((2164, 244)));
    }

    #[test]
    fn windows_to_shots() {
        let os = Rect { x: 1920.0, y: 0.0, w: 3840.0, h: 2160.0 };
        let r = Rect { x: 2920.0, y: 100.0, w: 1920.0, h: 1080.0 };
        assert_eq!(to_shot(os, fit((3840, 2160)), r), [408, 41, 784, 441]);
    }

    #[test]
    fn regions() {
        let img = (1568, 980);
        assert_eq!(region(img, (2880, 1800), [0.0, 0.0, 784.0, 490.0]), Ok((0, 0, 1440, 900)));
        assert_eq!(region(img, (2880, 1800), [1500.0, 900.0, 200.0, 200.0]), Ok((2755, 1653, 125, 147)));
        assert_eq!(region(img, img, [10.0, 20.0, 30.0, 40.0]), Ok((10, 20, 30, 40)));
        assert!(region(img, (2880, 1800), [2000.0, 0.0, 10.0, 10.0]).is_err());
        assert!(region(img, (2880, 1800), [10.0, 10.0, 0.0, 10.0]).is_err());
    }

    #[test]
    fn encodings() {
        let img = RgbaImage::from_pixel(64, 48, image::Rgba([30, 30, 46, 255]));
        let (data, mime) = compact(&img, &[90, 75]).unwrap();
        assert_eq!((mime, &data[1..4]), ("image/png", &b"PNG"[..]));
        assert_eq!(&jpeg(&img, 80).unwrap()[..2], &[0xff, 0xd8]);
    }

    #[test]
    fn detects_niri_env() {
        assert!(is_niri_env(Some("/run/user/1000/niri.wayland-1.42.sock"), None));
        assert!(is_niri_env(None, Some("niri")));
        assert!(is_niri_env(None, Some("GNOME:Niri")));
        assert!(!is_niri_env(Some("  "), Some("sway")));
        assert!(!is_niri_env(None, None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_niri_outputs_and_windows() {
        let outputs = json!({
            "DP-1": {"logical": {"x": 1600, "y": 0, "width": 2560, "height": 1440, "scale": 1.0}},
            "eDP-1": {"logical": {"x": 0, "y": 0, "width": 1600, "height": 1000, "scale": 1.5}},
            "HDMI-1": {"logical": null}
        });
        let list = niri_outputs_to_screens(&outputs, Some("DP-1"));
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].id, list[0].name.as_str(), list[0].primary), (1, "eDP-1", false));
        assert_eq!(list[0].os, Rect { x: 0.0, y: 0.0, w: 1600.0, h: 1000.0 });
        assert_eq!(list[0].shot_size(), (1568, 980));
        assert_eq!((list[1].id, list[1].name.as_str(), list[1].primary), (2, "DP-1", true));
        assert_eq!(list[1].shot_size(), (1568, 882));

        let workspaces = json!([
            {"id": 10, "output": "eDP-1", "is_active": true},
            {"id": 20, "output": "DP-1", "is_active": true}
        ]);
        let wins = json!([
            {
                "id": 7,
                "app_id": "firefox",
                "title": "Docs",
                "workspace_id": 10,
                "is_focused": true,
                "layout": {"window_size": [800, 1000], "tile_pos_in_workspace_view": [100, 0]}
            }
        ]);
        let mapped = niri_windows_to_json(&wins, &workspaces, &list);
        assert_eq!(
            mapped,
            json!([{
                "id": 7, "app": "firefox", "title": "Docs", "focused": true, "minimized": false,
                "screen": 1, "x": 98, "y": 0, "width": 784, "height": 980
            }])
        );
        assert_eq!(
            niri_wayland_display(Path::new("/run/user/1000/niri.wayland-1.999.sock")).as_deref(),
            Some("wayland-1")
        );
    }
}
