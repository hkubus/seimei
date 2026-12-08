//! Mouse and keyboard input: enigo on macOS, Windows and X11, and /dev/uinput on Linux Wayland.

use std::fmt::Display;
use std::thread::sleep;
use std::time::Duration;

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, NewConError, Settings};

use crate::link::STOPPED;

#[cfg(target_os = "linux")]
fn use_uinput() -> bool {
    crate::screen::wayland() || crate::screen::niri()
}

fn hint(e: impl Display) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "Input failed: {e}. Allow meimei in System Settings > Privacy & Security > Accessibility, then open it again."
        )
    } else if crate::screen::wayland() {
        format!(
            "Input failed: {e}. On Wayland, input depends on the compositor: it reaches only apps that run on XWayland."
        )
    } else if cfg!(windows) {
        format!("Input failed: {e}. Input does not reach windows of programs that run as administrator.")
    } else {
        format!("Input failed: {e}.")
    }
}

/// A connection per call: enigo releases what it holds when dropped, so no key stays down after an error.
fn enigo() -> Result<Enigo, String> {
    Enigo::new(&Settings::default()).map_err(|e| match e {
        NewConError::NoPermission => hint("meimei may not control this computer"),
        e => hint(e),
    })
}

pub fn button(name: &str) -> Result<Button, String> {
    match name {
        "" | "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Ok(Button::Middle),
        _ => Err(format!("Unknown button {name}: use left, right or middle.")),
    }
}

const NAMES: &str = "use names like ctrl, shift, alt, cmd, enter, esc, tab, up, pageup, f5 or one character.";

/// A key by name; any other single character is that character's key.
pub fn key(name: &str) -> Result<Key, String> {
    let low = name.to_lowercase();
    let key = match low.as_str() {
        "ctrl" | "control" => Key::Control,
        "shift" => Key::Shift,
        "alt" | "option" => Key::Alt,
        "super" | "cmd" | "command" | "win" | "meta" => Key::Meta,
        "enter" | "return" => Key::Return,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "up" => Key::UpArrow,
        "down" => Key::DownArrow,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "capslock" => Key::CapsLock,
        "plus" => Key::Unicode('+'),
        #[cfg(not(target_os = "macos"))]
        "insert" => Key::Insert,
        #[cfg(not(target_os = "macos"))]
        "print" => Key::PrintScr,
        #[cfg(windows)]
        "menu" => Key::Apps,
        #[cfg(all(unix, not(target_os = "macos")))]
        "menu" => Key::LMenu,
        #[cfg(target_os = "macos")]
        "altgr" => Key::ROption,
        #[cfg(windows)]
        "altgr" => Key::RMenu,
        // ISO_Level3_Shift: the keysym that AltGr sends on X11.
        #[cfg(all(unix, not(target_os = "macos")))]
        "altgr" => Key::Other(0xfe03),
        _ => {
            let mut chars = name.chars();
            match (function(&low), chars.next(), chars.next()) {
                (Some(key), ..) => key,
                (None, Some(c), None) => Key::Unicode(c),
                _ => return Err(format!("Unknown key {name:?}: {NAMES}")),
            }
        }
    };
    Ok(key)
}

fn function(name: &str) -> Option<Key> {
    let n: u8 = name.strip_prefix('f')?.parse().ok()?;
    let keys = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
        Key::F13,
        Key::F14,
        Key::F15,
        Key::F16,
        Key::F17,
        Key::F18,
        Key::F19,
        Key::F20,
        #[cfg(not(target_os = "macos"))]
        Key::F21,
        #[cfg(not(target_os = "macos"))]
        Key::F22,
        #[cfg(not(target_os = "macos"))]
        Key::F23,
        #[cfg(not(target_os = "macos"))]
        Key::F24,
    ];
    keys.get(usize::from(n).checked_sub(1)?).copied()
}

/// A combination like "ctrl+shift+t" or "ctrl++"; letters in a combination are lower case, shift says the case.
pub fn combo(text: &str) -> Result<Vec<Key>, String> {
    let text = text.trim();
    let (head, plus) = match text.strip_suffix("++") {
        Some(head) => (head, true),
        None if text == "+" => ("", true),
        None => (text, false),
    };
    let mut keys = vec![];
    if !head.is_empty() {
        for name in head.split('+') {
            if name.trim().is_empty() {
                return Err(format!("Unknown key combination {text:?}: write it like ctrl+shift+t."));
            }
            keys.push(key(name.trim())?);
        }
    }
    if plus {
        keys.push(Key::Unicode('+'));
    }
    if keys.is_empty() {
        return Err(format!("No key given: {NAMES}"));
    }
    if keys.len() > 1 {
        for k in &mut keys {
            if let Key::Unicode(c) = k {
                *c = c.to_ascii_lowercase();
            }
        }
    }
    Ok(keys)
}

pub fn click(at: (i32, i32), button: Button, count: u32) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if use_uinput() {
        return crate::uinput::click(at, button, count);
    }
    let mut e = enigo()?;
    e.move_mouse(at.0, at.1, Coordinate::Abs).map_err(hint)?;
    for _ in 0..count {
        e.button(button, Direction::Click).map_err(hint)?;
    }
    Ok(())
}

/// Press, move in steps so apps see a drag and not a jump, release.
pub fn drag(from: (i32, i32), to: (i32, i32), button: Button) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if use_uinput() {
        return crate::uinput::drag(from, to, button);
    }
    const STEPS: i32 = 12;
    let mut e = enigo()?;
    e.move_mouse(from.0, from.1, Coordinate::Abs).map_err(hint)?;
    e.button(button, Direction::Press).map_err(hint)?;
    for i in 1..=STEPS {
        sleep(Duration::from_millis(15));
        let (x, y) = (from.0 + (to.0 - from.0) * i / STEPS, from.1 + (to.1 - from.1) * i / STEPS);
        e.move_mouse(x, y, Coordinate::Abs).map_err(hint)?;
    }
    sleep(Duration::from_millis(30));
    e.button(button, Direction::Release).map_err(hint)
}

/// Positive amounts scroll down or right, like enigo's.
pub fn scroll(at: (i32, i32), amount: i32, horizontal: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if use_uinput() {
        return crate::uinput::scroll(at, amount, horizontal);
    }
    let mut e = enigo()?;
    e.move_mouse(at.0, at.1, Coordinate::Abs).map_err(hint)?;
    e.scroll(amount, if horizontal { Axis::Horizontal } else { Axis::Vertical }).map_err(hint)
}

/// Types in short pieces and stops between two once `live` turns false.
pub fn type_text(text: &str, live: &dyn Fn() -> bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if use_uinput() {
        return crate::uinput::type_text(text, live);
    }
    let mut e = enigo()?;
    let chars: Vec<char> = text.chars().collect();
    for piece in chars.chunks(20) {
        if !live() {
            return Err(STOPPED.into());
        }
        e.text(&String::from_iter(piece)).map_err(hint)?;
    }
    Ok(())
}

/// One combination: its keys down in order, then up in reverse.
pub fn press(keys: &[Key]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if use_uinput() {
        return crate::uinput::press(keys);
    }
    let mut e = enigo()?;
    for k in keys {
        e.key(*k, Direction::Press).map_err(hint)?;
    }
    for k in keys.iter().rev() {
        e.key(*k, Direction::Release).map_err(hint)?;
    }
    sleep(Duration::from_millis(20));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(combo("ctrl+shift+t"), Ok(vec![Key::Control, Key::Shift, Key::Unicode('t')]));
        assert_eq!(combo("Ctrl+L"), Ok(vec![Key::Control, Key::Unicode('l')]));
        assert_eq!(combo("A"), Ok(vec![Key::Unicode('A')]));
        assert_eq!(combo("enter"), Ok(vec![Key::Return]));
        assert_eq!(combo(" esc "), Ok(vec![Key::Escape]));
        assert_eq!(combo("cmd+option+i"), Ok(vec![Key::Meta, Key::Alt, Key::Unicode('i')]));
        assert_eq!(combo("win+up"), Ok(vec![Key::Meta, Key::UpArrow]));
        assert_eq!(combo("super+pagedown"), Ok(vec![Key::Meta, Key::PageDown]));
        assert_eq!(combo("alt+f4"), Ok(vec![Key::Alt, Key::F4]));
        assert_eq!(combo("f12"), Ok(vec![Key::F12]));
        assert_eq!(combo("ctrl++"), Ok(vec![Key::Control, Key::Unicode('+')]));
        assert_eq!(combo("+"), Ok(vec![Key::Unicode('+')]));
        assert_eq!(combo("ctrl+plus"), Ok(vec![Key::Control, Key::Unicode('+')]));
        assert_eq!(combo("shift+/"), Ok(vec![Key::Shift, Key::Unicode('/')]));
        assert_eq!(combo("space"), Ok(vec![Key::Space]));
        assert_eq!(combo("e"), Ok(vec![Key::Unicode('e')]));
        assert_eq!(combo("ctrl+pgdn"), Ok(vec![Key::Control, Key::PageDown]));
        assert_eq!(combo("PgUp"), Ok(vec![Key::PageUp]));
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert_eq!(combo("print"), Ok(vec![Key::PrintScr]));
            assert_eq!(combo("shift+menu"), Ok(vec![Key::Shift, Key::LMenu]));
            assert_eq!(combo("altgr+e"), Ok(vec![Key::Other(0xfe03), Key::Unicode('e')]));
            assert_eq!(combo("f24"), Ok(vec![Key::F24]));
        }
    }

    /// Every name the desktop plugin's press_keys takes works here too.
    #[test]
    fn desktop_plugin_names() {
        let mut names = vec![
            "esc",
            "escape",
            "backspace",
            "tab",
            "enter",
            "return",
            "ctrl",
            "control",
            "shift",
            "alt",
            "space",
            "capslock",
            "super",
            "meta",
            "win",
            "altgr",
            "home",
            "up",
            "pageup",
            "pgup",
            "left",
            "right",
            "end",
            "down",
            "pagedown",
            "pgdn",
            "delete",
            "del",
        ];
        if cfg!(not(target_os = "macos")) {
            names.extend(["insert", "menu", "print"]);
        }
        for name in names.into_iter().map(String::from).chain((1..=12).map(|n| format!("f{n}"))) {
            assert!(key(&name).is_ok(), "{name}");
        }
    }

    #[test]
    fn unknown_keys() {
        assert!(combo("ctrl+hyper").unwrap_err().contains("\"hyper\""));
        assert!(combo("f0").unwrap_err().contains("\"f0\""));
        assert!(combo("f36").is_err());
        assert!(combo("ctrl+").is_err());
        assert!(combo("").is_err());
        assert!(combo("ctrl++shift").is_err());
    }

    #[test]
    fn buttons() {
        assert_eq!(button("right"), Ok(Button::Right));
        assert_eq!(button(""), Ok(Button::Left));
        assert!(button("back").is_err());
    }
}
