//! Linux Wayland mouse and keyboard input through /dev/uinput.
//! Uses an absolute tablet pointer so clicks land accurately on Wayland compositors such as niri without XWayland.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::thread::sleep;
use std::time::Duration;

use enigo::{Button, Key};

use crate::link::STOPPED;
use crate::screen::{self, Rect};

const UI_SET_EVBIT: u64 = 0x40045564;
const UI_SET_KEYBIT: u64 = 0x40045565;
const UI_SET_RELBIT: u64 = 0x40045566;
const UI_SET_ABSBIT: u64 = 0x40045567;
const UI_DEV_SETUP: u64 = 0x405C5503;
const UI_ABS_SETUP: u64 = 0x401C5504;
const UI_DEV_CREATE: u64 = 0x5501;
const UI_DEV_DESTROY: u64 = 0x5502;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const RANGE: f64 = 65535.0;
const SHIFT: u16 = 42;

const UDEV_HINT: &str = "echo 'KERNEL==\"uinput\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"' | sudo tee /etc/udev/rules.d/60-seimei-uinput.rules && sudo modprobe uinput && sudo udevadm control --reload && sudo udevadm trigger";

/// US keyboard layout: each ASCII character's evdev keycode and whether it needs Shift.
static CHARS: LazyLock<HashMap<char, (u16, bool)>> = LazyLock::new(|| {
    let mut out = HashMap::from([(' ', (57, false)), ('\n', (28, false)), ('\t', (15, false))]);
    let rows = [
        ("1234567890-=", "!@#$%^&*()_+", 2),
        ("qwertyuiop[]", "QWERTYUIOP{}", 16),
        ("asdfghjkl;'`", "ASDFGHJKL:\"~", 30),
        ("\\zxcvbnm,./", "|ZXCVBNM<>?", 43),
    ];
    for (plain, shifted, first) in rows {
        for (i, (a, b)) in plain.chars().zip(shifted.chars()).enumerate() {
            out.insert(a, (first + i as u16, false));
            out.insert(b, (first + i as u16, true));
        }
    }
    out
});

struct Devices {
    pointer: Device,
    keyboard: Device,
}

/// Persistent virtual devices so the compositor only registers them once per run.
static DEVICES: LazyLock<Mutex<Devices>> = LazyLock::new(|| {
    Mutex::new(Devices {
        pointer: Device { file: None, pointer: true },
        keyboard: Device { file: None, pointer: false },
    })
});

struct Device {
    file: Option<File>,
    pointer: bool,
}

fn ioctl(f: &File, req: u64, arg: libc::c_ulong) -> std::io::Result<()> {
    // SAFETY: each uinput ioctl takes an integer or a pointer to a struct that outlives the call.
    if unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn open_error(e: std::io::Error) -> String {
    let base = format!("Input failed: /dev/uinput: {e}.");
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("{base} Grant access with:\n{UDEV_HINT}"),
        std::io::ErrorKind::NotFound => format!("{base} Load the kernel module with: sudo modprobe uinput"),
        _ => base,
    }
}

impl Device {
    fn open(&mut self) -> Result<(), String> {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")
            .map_err(open_error)?;
        let err = |e: std::io::Error| format!("Input failed: uinput: {e}");
        let name: &[u8] = if self.pointer {
            for ev in [EV_KEY, EV_REL, EV_ABS] {
                ioctl(&f, UI_SET_EVBIT, ev as _).map_err(err)?;
            }
            for code in [0x110, 0x111, 0x112] {
                ioctl(&f, UI_SET_KEYBIT, code).map_err(err)?;
            }
            for code in [REL_WHEEL, REL_HWHEEL] {
                ioctl(&f, UI_SET_RELBIT, code as _).map_err(err)?;
            }
            for code in [ABS_X, ABS_Y] {
                ioctl(&f, UI_SET_ABSBIT, code as _).map_err(err)?;
                // uinput_abs_setup: code, then input_absinfo (value, min, max, fuzz, flat, resolution).
                let mut setup = [0u8; 28];
                setup[0..2].copy_from_slice(&code.to_ne_bytes());
                setup[12..16].copy_from_slice(&(RANGE as i32).to_ne_bytes());
                ioctl(&f, UI_ABS_SETUP, setup.as_ptr() as _).map_err(err)?;
            }
            b"seimei-desktop pointer"
        } else {
            ioctl(&f, UI_SET_EVBIT, EV_KEY as _).map_err(err)?;
            for code in 1..249 {
                ioctl(&f, UI_SET_KEYBIT, code).map_err(err)?;
            }
            b"seimei-desktop keyboard"
        };
        // uinput_setup: input_id (bustype, vendor, product, version), name[80], ff_effects_max.
        let mut setup = [0u8; 92];
        for (i, v) in [0x06u16, 0x5E1, 0x5E2, 1].iter().enumerate() {
            setup[i * 2..i * 2 + 2].copy_from_slice(&v.to_ne_bytes());
        }
        setup[8..8 + name.len()].copy_from_slice(name);
        ioctl(&f, UI_DEV_SETUP, setup.as_ptr() as _).map_err(err)?;
        ioctl(&f, UI_DEV_CREATE, 0).map_err(err)?;
        // Give the compositor a moment to pick up the new input device.
        sleep(Duration::from_millis(600));
        self.file = Some(f);
        Ok(())
    }

    fn emit(&mut self, events: &[(u16, u16, i32)]) -> Result<(), String> {
        if self.file.is_none() {
            self.open()?;
        }
        let total_bytes = (events.len() + 1) * 24;
        // Avoid heap allocation for the common 1-3 event bursts.
        let mut stack_buf = [0u8; 96];
        let mut heap_buf = Vec::new();
        let slice = if total_bytes <= stack_buf.len() {
            &mut stack_buf[..total_bytes]
        } else {
            heap_buf.resize(total_bytes, 0);
            heap_buf.as_mut_slice()
        };
        for (i, &(t, c, v)) in events.iter().chain([(EV_SYN, 0, 0)].iter()).enumerate() {
            let off = i * 24;
            slice[off + 16..off + 18].copy_from_slice(&t.to_ne_bytes());
            slice[off + 18..off + 20].copy_from_slice(&c.to_ne_bytes());
            slice[off + 20..off + 24].copy_from_slice(&v.to_ne_bytes());
        }
        self.file.as_mut().unwrap().write_all(slice).map_err(|e| format!("Input failed: uinput: {e}"))
    }

    fn move_to(&mut self, fx: f64, fy: f64) -> Result<(), String> {
        let at = |f: f64| (f * RANGE).round_ties_even() as i32;
        self.emit(&[(EV_ABS, ABS_X, at(fx)), (EV_ABS, ABS_Y, at(fy))])
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(f) = &self.file {
            let _ = ioctl(f, UI_DEV_DESTROY, 0);
        }
    }
}

fn button_code(b: Button) -> Result<u16, String> {
    match b {
        Button::Left => Ok(0x110),
        Button::Right => Ok(0x111),
        Button::Middle => Ok(0x112),
        other => Err(format!("Unsupported mouse button: {other:?}")),
    }
}

/// Maps a logical compositor point onto [0.0, 1.0] across the bounding box of all screens.
pub fn normalize_point(screens: &[Rect], at: (i32, i32)) -> Result<(f64, f64), String> {
    if screens.is_empty() {
        return Err("No screen bounds available for Wayland pointer input.".into());
    }
    let min_x = screens.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
    let min_y = screens.iter().map(|r| r.y).fold(f64::INFINITY, f64::min);
    let max_x = screens.iter().map(|r| r.x + r.w).fold(f64::NEG_INFINITY, f64::max);
    let max_y = screens.iter().map(|r| r.y + r.h).fold(f64::NEG_INFINITY, f64::max);
    let (w, h) = (max_x - min_x, max_y - min_y);
    if w <= 0.0 || h <= 0.0 {
        return Err("Invalid screen bounds for Wayland pointer input.".into());
    }
    let fx = ((at.0 as f64 + 0.5) - min_x) / w;
    let fy = ((at.1 as f64 + 0.5) - min_y) / h;
    Ok((fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)))
}

fn screen_rects() -> Result<Vec<Rect>, String> {
    Ok(screen::screens()?.into_iter().map(|s| s.os).collect())
}

/// Maps an enigo Key produced by input::key() to a Linux evdev keycode and whether it needs Shift.
pub fn key_to_evdev(k: Key) -> Result<(u16, bool), String> {
    let code = match k {
        Key::Control => 29,
        Key::Shift => SHIFT,
        Key::Alt => 56,
        Key::Meta => 125,
        Key::Return => 28,
        Key::Escape => 1,
        Key::Tab => 15,
        Key::Backspace => 14,
        Key::Delete => 111,
        Key::Space => 57,
        Key::UpArrow => 103,
        Key::DownArrow => 108,
        Key::LeftArrow => 105,
        Key::RightArrow => 106,
        Key::Home => 102,
        Key::End => 107,
        Key::PageUp => 104,
        Key::PageDown => 109,
        Key::CapsLock => 58,
        Key::Insert => 110,
        Key::PrintScr => 99,
        Key::LMenu => 139,
        Key::Other(0xfe03) => 100,
        Key::F1 => 59,
        Key::F2 => 60,
        Key::F3 => 61,
        Key::F4 => 62,
        Key::F5 => 63,
        Key::F6 => 64,
        Key::F7 => 65,
        Key::F8 => 66,
        Key::F9 => 67,
        Key::F10 => 68,
        Key::F11 => 87,
        Key::F12 => 88,
        Key::F13 => 183,
        Key::F14 => 184,
        Key::F15 => 185,
        Key::F16 => 186,
        Key::F17 => 187,
        Key::F18 => 188,
        Key::F19 => 189,
        Key::F20 => 190,
        Key::F21 => 191,
        Key::F22 => 192,
        Key::F23 => 193,
        Key::F24 => 194,
        Key::Unicode(c) => {
            return CHARS.get(&c).copied().ok_or_else(|| format!("Wayland uinput cannot press non-ASCII key {c:?}."));
        }
        other => return Err(format!("Unsupported key for Wayland uinput: {other:?}")),
    };
    Ok((code, false))
}

pub fn click(at: (i32, i32), button: Button, count: u32) -> Result<(), String> {
    let (fx, fy) = normalize_point(&screen_rects()?, at)?;
    let code = button_code(button)?;
    let mut dev = DEVICES.lock().unwrap();
    dev.pointer.move_to(fx, fy)?;
    sleep(Duration::from_millis(40));
    for _ in 0..count {
        dev.pointer.emit(&[(EV_KEY, code, 1)])?;
        sleep(Duration::from_millis(30));
        dev.pointer.emit(&[(EV_KEY, code, 0)])?;
        sleep(Duration::from_millis(80));
    }
    Ok(())
}

pub fn drag(from: (i32, i32), to: (i32, i32), button: Button) -> Result<(), String> {
    const STEPS: i32 = 12;
    let rects = screen_rects()?;
    let (fx0, fy0) = normalize_point(&rects, from)?;
    let (fx1, fy1) = normalize_point(&rects, to)?;
    let code = button_code(button)?;
    let mut dev = DEVICES.lock().unwrap();
    dev.pointer.move_to(fx0, fy0)?;
    sleep(Duration::from_millis(30));
    dev.pointer.emit(&[(EV_KEY, code, 1)])?;
    for i in 1..=STEPS {
        sleep(Duration::from_millis(15));
        let t = i as f64 / STEPS as f64;
        dev.pointer.move_to(fx0 + (fx1 - fx0) * t, fy0 + (fy1 - fy0) * t)?;
    }
    sleep(Duration::from_millis(30));
    dev.pointer.emit(&[(EV_KEY, code, 0)])
}

pub fn scroll(at: (i32, i32), amount: i32, horizontal: bool) -> Result<(), String> {
    let (fx, fy) = normalize_point(&screen_rects()?, at)?;
    let mut dev = DEVICES.lock().unwrap();
    dev.pointer.move_to(fx, fy)?;
    sleep(Duration::from_millis(30));
    let (axis, step) = if horizontal {
        (REL_HWHEEL, if amount > 0 { 1 } else { -1 })
    } else {
        // evdev REL_WHEEL uses negative for down and positive for up.
        (REL_WHEEL, if amount > 0 { -1 } else { 1 })
    };
    for _ in 0..amount.unsigned_abs() {
        dev.pointer.emit(&[(EV_REL, axis, step)])?;
        sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn type_with_wtype(text: &str, live: &dyn Fn() -> bool) -> Result<(), String> {
    let chars: Vec<char> = text.chars().collect();
    for piece in chars.chunks(20) {
        if !live() {
            return Err(STOPPED.into());
        }
        let chunk = String::from_iter(piece);
        let out = Command::new("wtype")
            .args(["--", &chunk])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                format!(
                    "Wayland uinput only supports ASCII text and wtype failed ({e}). Install wtype or use clipboard_write + ctrl+v."
                )
            })?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("wtype failed: {err}"));
        }
    }
    Ok(())
}

pub fn type_text(text: &str, live: &dyn Fn() -> bool) -> Result<(), String> {
    if text.chars().any(|c| !CHARS.contains_key(&c)) {
        return type_with_wtype(text, live);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut dev = DEVICES.lock().unwrap();
    for piece in chars.chunks(20) {
        if !live() {
            return Err(STOPPED.into());
        }
        for &ch in piece {
            let (code, shift) = CHARS[&ch];
            if shift {
                dev.keyboard.emit(&[(EV_KEY, SHIFT, 1)])?;
            }
            dev.keyboard.emit(&[(EV_KEY, code, 1)])?;
            dev.keyboard.emit(&[(EV_KEY, code, 0)])?;
            if shift {
                dev.keyboard.emit(&[(EV_KEY, SHIFT, 0)])?;
            }
            sleep(Duration::from_millis(8));
        }
    }
    Ok(())
}

pub fn press(keys: &[Key]) -> Result<(), String> {
    let mut codes = Vec::with_capacity(keys.len() + 1);
    for &k in keys {
        let (code, shift) = key_to_evdev(k)?;
        if shift && !codes.contains(&SHIFT) {
            codes.push(SHIFT);
        }
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    let mut dev = DEVICES.lock().unwrap();
    for &c in &codes {
        dev.keyboard.emit(&[(EV_KEY, c, 1)])?;
        sleep(Duration::from_millis(10));
    }
    for &c in codes.iter().rev() {
        dev.keyboard.emit(&[(EV_KEY, c, 0)])?;
        sleep(Duration::from_millis(10));
    }
    sleep(Duration::from_millis(20));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input;

    #[test]
    fn normalizes_single_and_multi_monitor_points() {
        let single = [Rect { x: 0.0, y: 0.0, w: 1600.0, h: 1000.0 }];
        let (fx, fy) = normalize_point(&single, (800, 500)).unwrap();
        assert!((fx - 0.5003125).abs() < 1e-6);
        assert!((fy - 0.5005).abs() < 1e-6);

        let dual = [Rect { x: -1920.0, y: 0.0, w: 1920.0, h: 1080.0 }, Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }];
        let (fx, fy) = normalize_point(&dual, (0, 540)).unwrap();
        assert!((fx - (1920.5 / 3840.0)).abs() < 1e-6);
        assert!((fy - (540.5 / 1080.0)).abs() < 1e-6);

        assert!(normalize_point(&[], (0, 0)).is_err());
    }

    #[test]
    fn maps_all_input_keys_to_evdev() {
        for name in [
            "ctrl",
            "shift",
            "alt",
            "super",
            "enter",
            "esc",
            "tab",
            "backspace",
            "delete",
            "space",
            "up",
            "down",
            "left",
            "right",
            "home",
            "end",
            "pageup",
            "pagedown",
            "capslock",
            "insert",
            "print",
            "menu",
            "altgr",
            "plus",
            "a",
            "Z",
            "5",
            "/",
        ] {
            let k = input::key(name).unwrap();
            assert!(key_to_evdev(k).is_ok(), "{name}");
        }
        for n in 1..=24 {
            let k = input::key(&format!("f{n}")).unwrap();
            assert!(key_to_evdev(k).is_ok(), "f{n}");
        }
    }

    #[test]
    fn permission_error_includes_udev_hint() {
        let msg = open_error(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied"));
        assert!(msg.contains("60-seimei-uinput.rules"), "{msg}");
        assert!(msg.contains("udevadm"), "{msg}");
    }
}
