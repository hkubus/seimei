//! Screens and windows: capture with xcap, the size of a full screenshot and the mapping to input coordinates.

use std::fmt::Display;
use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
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
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn hint(e: impl Display) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "Screen capture failed: {e}. Allow seimei in System Settings > Privacy & Security > Screen Recording, then open it again."
        )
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
    Err(hint("seimei may not record the screen"))
}

pub struct Screen {
    /// 1 for the first screen xcap lists.
    pub id: usize,
    pub os: Rect,
    native: (u32, u32),
    monitor: Monitor,
}

impl Screen {
    /// The size of a full screenshot of this screen: what click coordinates refer to.
    pub fn shot_size(&self) -> (u32, u32) {
        fit(self.native)
    }
}

pub fn screens() -> Result<Vec<Screen>, String> {
    let mut out = vec![];
    for (i, monitor) in Monitor::all().map_err(hint)?.into_iter().enumerate() {
        let bounds = (
            monitor.x().map_err(hint)?,
            monitor.y().map_err(hint)?,
            monitor.width().map_err(hint)?,
            monitor.height().map_err(hint)?,
        );
        let (os, native) = place(std::env::consts::OS, bounds, monitor.scale_factor().unwrap_or(1.0));
        out.push(Screen { id: i + 1, os, native, monitor });
    }
    if out.is_empty() {
        return Err(hint("no screen found"));
    }
    Ok(out)
}

/// The screen with that id, or the primary one.
pub fn pick(screens: &[Screen], id: Option<i64>) -> Result<&Screen, String> {
    match id {
        Some(id) => screens.iter().find(|s| s.id as i64 == id).ok_or_else(|| {
            let ids: Vec<String> = screens.iter().map(|s| s.id.to_string()).collect();
            format!("No screen {id}: the screens are {}.", ids.join(", "))
        }),
        None => Ok(screens.iter().find(|s| s.monitor.is_primary().unwrap_or(false)).unwrap_or(&screens[0])),
    }
}

/// The screens for the about op.
pub fn about() -> Value {
    let Ok(screens) = self::screens() else { return json!([]) };
    let mut out = vec![];
    for s in &screens {
        let (width, height) = s.shot_size();
        let name = s.monitor.name().unwrap_or_default();
        let primary = s.monitor.is_primary().unwrap_or(false);
        out.push(json!({"id": s.id, "name": name, "primary": primary, "width": width, "height": height}));
    }
    json!(out)
}

fn jpeg(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(rgb.as_raw(), rgb.width(), rgb.height(), ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(vec![]);
    PngEncoder::new(&mut out)
        .write_image(img.as_raw(), img.width(), img.height(), ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// PNG when it is small enough, else the first JPEG quality that is.
fn compact(img: &RgbaImage, qualities: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    let data = png(img)?;
    if data.len() <= SMALL {
        return Ok((data, "image/png"));
    }
    let mut data = vec![];
    for &q in qualities {
        data = jpeg(img, q)?;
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
        let window = Window::all().map_err(hint)?.into_iter().find(|w| w.id().is_ok_and(|i| i as u64 == id));
        let window = window.ok_or_else(|| format!("No window {id}: list them with windows."))?;
        let img = window.capture_image().map_err(hint)?;
        let (data, mime) = compact(&img, &[80])?;
        let on = bounds(&window).map(|r| screen_of(&screens, r).id).unwrap_or(0);
        return Ok(result(&data, mime, img.dimensions(), on));
    }
    let screen = pick(&screens, args["screen"].as_i64())?;
    let raw = screen.monitor.capture_image().map_err(hint)?;
    let full = screen.shot_size();
    if let Some(r) = args["region"].as_array() {
        let r: Vec<f64> = r.iter().filter_map(Value::as_f64).collect();
        let [x, y, w, h] = r[..] else { return Err("region takes [x, y, width, height].".into()) };
        let (x, y, w, h) = region(full, raw.dimensions(), [x, y, w, h])?;
        let part = imageops::crop_imm(&raw, x, y, w, h).to_image();
        let (data, mime) = compact(&part, &[90, 75])?;
        return Ok(result(&data, mime, (w, h), screen.id));
    }
    let img =
        if raw.dimensions() == full { raw } else { imageops::resize(&raw, full.0, full.1, FilterType::CatmullRom) };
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
}
