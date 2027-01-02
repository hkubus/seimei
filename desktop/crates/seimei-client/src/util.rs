//! Small shared utilities: the user agent, server address normalization, atomic file writes, and opening links.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

pub const AGENT: &str = concat!("seimei-desktop/", env!("CARGO_PKG_VERSION"));
pub const DEFAULT_BRAND: &str = "meimei";

pub fn normalize_brand(raw: Option<&str>) -> String {
    let clean: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let trimmed: String = clean.trim().chars().take(60).collect();
    if trimmed.is_empty() { DEFAULT_BRAND.into() } else { trimmed }
}

/// The server's address as typed: https, or http on this computer only; a path prefix stays.
pub fn normalize(input: &str) -> Result<String, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Type the server's address.".into());
    }
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let bad = || "That isn't a server address.".to_string();
    let url = url::Url::parse(&full).map_err(|_| bad())?;
    let host = url.host_str().ok_or_else(bad)?;
    match url.scheme() {
        "https" => {}
        "http" if matches!(host, "localhost" | "127.0.0.1" | "[::1]") => {}
        "http" => return Err("Needs an https address: http works only for localhost.".into()),
        _ => return Err(bad()),
    }
    Ok(format!("{}{}", url.origin().ascii_serialization(), url.path().trim_end_matches('/')))
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes a file atomically via a freshly created same-dir temp file; a private file is 0600 from creation.
pub fn write(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    write_atomic(path, bytes, private, true)
}

/// Writes a file atomically; `durable` fsyncs the temp file before rename for secrets and session state.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool, durable: bool) -> Result<(), String> {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.{}.{seq}.tmp", std::process::id());
    let tmp = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let done = options.open(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(bytes)?;
        if durable { f.sync_all() } else { Ok(()) }
    });
    match done.and_then(|_| fs::rename(&tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(format!("{}: {e}", path.display()))
        }
    }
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
