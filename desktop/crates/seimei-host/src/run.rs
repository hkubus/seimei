//! The run op: a shell command with a timeout, and opening links in the browser.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::link::STOPPED;

/// stdout and stderr each keep this many bytes.
const CAP: usize = 50_000;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The user's login shell when there is one, so the command finds what their terminal finds.
#[cfg(unix)]
fn shell(command: &str) -> Command {
    match std::env::var("SHELL").ok().filter(|s| !s.is_empty()) {
        Some(sh) => {
            let mut c = Command::new(sh);
            c.arg("-lc").arg(command);
            c
        }
        None => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(command);
            c
        }
    }
}

/// With /S, cmd drops the outer quotes and runs the rest as typed.
#[cfg(windows)]
fn shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("cmd");
    c.raw_arg(format!("/S /C \"{command}\"")).creation_flags(CREATE_NO_WINDOW);
    c
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn run(args: &Value, live: &dyn Fn() -> bool) -> Result<Value, String> {
    let command = args["command"].as_str().filter(|c| !c.trim().is_empty()).ok_or("command is missing")?;
    let timeout = args["timeout"].as_u64().unwrap_or(60).clamp(1, 600);
    let cwd = match args["cwd"].as_str().map(str::trim).filter(|c| !c.is_empty()) {
        Some("~") => home(),
        Some(c) => match c.strip_prefix("~/").or_else(|| c.strip_prefix("~\\")) {
            Some(rest) => home().join(rest),
            None => PathBuf::from(c),
        },
        None => home(),
    };
    if !cwd.is_dir() {
        return Err(format!("There is no folder {} on this computer.", cwd.display()));
    }
    exec(shell(command), &cwd, Duration::from_secs(timeout), live)
}

/// Reads a pipe to its end, keeping one byte more than CAP so a cut shows.
fn drain(mut from: impl Read + Send + 'static, done: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let out = Arc::new(Mutex::new(vec![]));
    let into = out.clone();
    let _ = thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            let mut d = into.lock().unwrap();
            let room = (CAP + 1).saturating_sub(d.len());
            d.extend_from_slice(&buf[..n.min(room)]);
        }
        let _ = done.send(());
    });
    out
}

fn text(pipe: &Mutex<Vec<u8>>) -> String {
    let d = pipe.lock().unwrap();
    let mut out = String::from_utf8_lossy(&d[..d.len().min(CAP)]).into_owned();
    if d.len() > CAP {
        out += &format!("\n[Cut at {CAP} bytes.]");
    }
    out
}

/// Ends the command and everything it started.
fn kill(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pid = child.id().to_string();
        let mut c = Command::new("taskkill");
        let _ = c.args(["/T", "/F", "/PID", &pid]).creation_flags(CREATE_NO_WINDOW).status();
    }
    let _ = child.kill();
}

/// Runs the command until it ends, the timeout passes or `live` turns false.
pub fn exec(
    mut cmd: Command,
    cwd: &std::path::Path,
    timeout: Duration,
    live: &dyn Fn() -> bool,
) -> Result<Value, String> {
    cmd.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| format!("The command didn't start: {e}"))?;
    let (tx, rx) = mpsc::channel();
    let stdout = drain(child.stdout.take().expect("piped"), tx.clone());
    let stderr = drain(child.stderr.take().expect("piped"), tx);
    let end = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if !live() {
            kill(&mut child);
            let _ = child.wait();
            return Err(STOPPED.into());
        }
        if Instant::now() >= end {
            timed_out = true;
            kill(&mut child);
            break child.wait().map_err(|e| e.to_string())?;
        }
        thread::sleep(Duration::from_millis(150));
    };
    // Something the command left running may hold the pipes open: take what came within 2 s.
    let grace = Instant::now() + Duration::from_secs(2);
    for _ in 0..2 {
        if rx.recv_timeout(grace.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    let code = if timed_out { None } else { status.code() };
    Ok(json!({"code": code, "stdout": text(&stdout), "stderr": text(&stderr), "timed_out": timed_out}))
}

/// Opens a link in the default browser.
pub fn open(url: &str) -> Result<(), String> {
    let mut c = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let mut child = c
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("The browser didn't open: {e}"))?;
    let _ = thread::Builder::new().stack_size(64 * 1024).spawn(move || child.wait());
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(command: &str) -> Command {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c
    }

    #[test]
    fn output_and_code() {
        let r = exec(sh("echo out; echo err >&2; exit 3"), &home(), Duration::from_secs(10), &|| true).unwrap();
        assert_eq!(r, json!({"code": 3, "stdout": "out\n", "stderr": "err\n", "timed_out": false}));
    }

    #[test]
    fn timeout_kills_the_group() {
        let start = Instant::now();
        let r = exec(sh("sleep 30 & sleep 30; echo late"), &home(), Duration::from_secs(1), &|| true).unwrap();
        assert_eq!(
            (r["timed_out"].clone(), r["code"].clone(), r["stdout"].clone()),
            (json!(true), json!(null), json!(""))
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_stop_ends_it() {
        let start = Instant::now();
        let live = || start.elapsed() < Duration::from_millis(300);
        let r = exec(sh("sleep 30 & sleep 30; echo late"), &home(), Duration::from_secs(60), &live);
        assert_eq!(r, Err(STOPPED.into()));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn long_output_is_cut() {
        let r = exec(sh("head -c 60000 /dev/zero | tr '\\0' a"), &home(), Duration::from_secs(10), &|| true).unwrap();
        let out = r["stdout"].as_str().unwrap();
        assert!(out.starts_with("aaa") && out.ends_with("\n[Cut at 50000 bytes.]"));
        assert_eq!(out.len(), CAP + "\n[Cut at 50000 bytes.]".len());
    }

    #[test]
    fn checks_args() {
        assert_eq!(run(&json!({"command": " "}), &|| true), Err("command is missing".into()));
        let r = run(&json!({"command": "true", "cwd": "/no/such/folder"}), &|| true);
        assert_eq!(r, Err("There is no folder /no/such/folder on this computer.".into()));
    }
}
