//! Data export (docs/security.md): the chat, side threads, shikigami, lists, notes and audit log as JSON Lines.
//! Only the files named here go in, none under a denied path or behind a link, and every known secret and private key shows as "[hidden]".

use std::borrow::Cow;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use regex::{NoExpand, Regex, RegexBuilder};
use serde_json::{Value, json};

use crate::paths::expand;
use crate::permissions::SECRETS;
use crate::util::{now, open_plain};

/// How a file of the state folder goes in.
enum Part {
    /// JSON Lines: a line for each of its lines.
    Log,
    /// The rotated copies of a log, `<name>*.jsonl`, oldest first, each as a Log.
    Rotated,
    /// A folder of JSON Lines logs, each as a Log.
    Logs,
    /// Per-thread `notes.md` files inside `threads/<id>/notes.md`.
    ThreadNotes,
    /// JSON, whole.
    Json,
    /// Text, whole.
    Text,
    /// A folder of the chat's pictures and files: each by name and size, its content left out.
    Names,
}

/// Everything an export holds, in order; seimei's secrets, the MCP configs and the rest of the state folder stay out.
const PARTS: [(&str, Part); 17] = [
    ("events.jsonl", Part::Log),
    ("threads.json", Part::Json),
    ("threads", Part::Logs),
    ("threads", Part::ThreadNotes),
    ("workers.json", Part::Json),
    ("workers", Part::Logs),
    ("tasks.json", Part::Json),
    ("tasks-archive.json", Part::Json),
    ("watches.json", Part::Json),
    ("notes.md", Part::Text),
    ("rules.md", Part::Text),
    ("state.md", Part::Text),
    ("style.md", Part::Text),
    ("audit-", Part::Rotated),
    ("audit.jsonl", Part::Log),
    ("files", Part::Names),
    ("uploads", Part::Names),
];

/// What stands in for a secret.
const HIDDEN: &str = "[hidden]";
/// Shorter values are not hidden: they would blank common words.
const MIN_SECRET: usize = 6;
/// A line of a secret file is hidden on its own from this length, so a key shown with line numbers is hidden too.
const MIN_LINE: usize = 16;
/// A key file longer than this is not a key.
const MAX_KEY_FILE: u64 = 4096;
/// seimei's own secret files are read up to this size.
const MAX_SECRET_FILE: u64 = 64 << 10;
/// A private key wherever it shows, as PEM or JSON-escaped; one cut off before its end is hidden to the end of the text.
const PRIVATE_KEY: &str = r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?s:.*?-----END [A-Z0-9 ]*PRIVATE KEY-----|.*)";

/// Writes the export of the state folder to `out`: a header line, then `{"file", "line"}` for each log line, `{"file", "data"}` or `{"file", "text"}` for a whole file, and `{"file", "bytes"}` for a picture or file.
/// Nothing under one of the `deny` paths goes in, and each of `secrets` is replaced wherever it shows.
pub fn write(state: &Path, deny: &[String], secrets: &[String], out: &mut impl Write) -> io::Result<()> {
    let x = Export::new(deny, secrets)?;
    line(out, &json!({"export": "seimei", "format": 1, "t": now()}))?;
    for (name, part) in PARTS {
        let path = state.join(name);
        match part {
            Part::Log => x.log(out, &path, name)?,
            Part::Rotated => {
                for (file, path) in x.files(state) {
                    if file.starts_with(name) && file.ends_with(".jsonl") {
                        x.log(out, &path, &file)?;
                    }
                }
            }
            Part::Json => {
                if let Some(mut data) = x.read(&path).and_then(|b| serde_json::from_slice(&b).ok()) {
                    x.hide(&mut data);
                    line(out, &json!({"file": name, "data": data}))?;
                }
            }
            Part::Text => {
                if let Some(text) = x.read(&path).and_then(|b| String::from_utf8(b).ok()) {
                    line(out, &json!({"file": name, "text": x.hidden(&text)}))?;
                }
            }
            Part::Logs => {
                for (file, path) in x.files(&path) {
                    if file.ends_with(".jsonl") {
                        x.log(out, &path, &format!("{name}/{file}"))?;
                    }
                }
            }
            Part::ThreadNotes => {
                if let Ok(entries) = std::fs::read_dir(&path) {
                    let mut dirs: Vec<(String, PathBuf)> = entries
                        .flatten()
                        .filter_map(|e| {
                            let p = e.path();
                            let meta = std::fs::symlink_metadata(&p).ok()?;
                            (meta.is_dir() && !meta.file_type().is_symlink())
                                .then(|| (e.file_name().to_string_lossy().into_owned(), p))
                        })
                        .collect();
                    dirs.sort_by(|a, b| a.0.cmp(&b.0));
                    for (sub, sub_path) in dirs {
                        let notes = sub_path.join("notes.md");
                        if let Some(text) = x.read(&notes).and_then(|b| String::from_utf8(b).ok()) {
                            line(out, &json!({"file": format!("{name}/{sub}/notes.md"), "text": x.hidden(&text)}))?;
                        }
                    }
                }
            }
            Part::Names => {
                for (file, path) in x.files(&path) {
                    let bytes = std::fs::symlink_metadata(&path).map_or(0, |m| m.len());
                    line(out, &json!({"file": format!("{name}/{}", x.hidden(&file)), "bytes": bytes}))?;
                }
            }
        }
    }
    out.flush()
}

struct Export<'a> {
    deny: &'a [String],
    /// Any private key, then each secret longest first, so a whole "Bearer <token>" goes before the token in it.
    hide: Regex,
}

impl<'a> Export<'a> {
    fn new(deny: &'a [String], secrets: &[String]) -> io::Result<Export<'a>> {
        let mut secrets: Vec<&str> =
            secrets.iter().map(String::as_str).filter(|s| s.chars().count() >= MIN_SECRET).collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let alts: Vec<String> =
            std::iter::once(PRIVATE_KEY.into()).chain(secrets.into_iter().map(regex::escape)).collect();
        let hide = RegexBuilder::new(&alts.join("|"))
            .size_limit(1 << 24)
            .dfa_size_limit(2 << 20)
            .build()
            .map_err(io::Error::other)?;
        Ok(Export { deny, hide })
    }

    /// Under a denied path, by its name or where it really is.
    fn denied(&self, path: &Path) -> bool {
        self.deny.iter().any(|d| {
            let d = Path::new(d.trim_end_matches('/'));
            path.starts_with(d) || d.canonicalize().is_ok_and(|c| path.canonicalize().is_ok_and(|p| p.starts_with(c)))
        })
    }

    /// A plain file (no link of either kind) under no denied path, opened.
    fn open(&self, path: &Path) -> Option<std::fs::File> {
        if self.denied(path) {
            return None;
        }
        open_plain(path).ok()
    }

    fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let mut bytes = vec![];
        self.open(path)?.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    /// A real folder's plain files under no denied path, by name.
    fn files(&self, dir: &Path) -> Vec<(String, PathBuf)> {
        if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) || self.denied(dir) {
            return vec![];
        }
        let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1))
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .filter(|(_, p)| !self.denied(p))
            .collect();
        files.sort();
        files
    }

    /// A JSON Lines file, a line for each of its lines; a line that does not parse (cut off by a full disk, or not UTF-8) is left out.
    fn log(&self, out: &mut impl Write, path: &Path, name: &str) -> io::Result<()> {
        let Some(f) = self.open(path) else { return Ok(()) };
        let mut reader = io::BufReader::new(f);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            let Ok(mut v) = serde_json::from_slice::<Value>(buf.trim_ascii()) else { continue };
            self.hide(&mut v);
            line(out, &json!({"file": name, "line": v}))?;
        }
        Ok(())
    }

    fn hide(&self, v: &mut Value) {
        match v {
            Value::String(s) => {
                if let Cow::Owned(t) = self.hidden(s) {
                    *s = t;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|v| self.hide(v)),
            Value::Object(o) => o.values_mut().for_each(|v| self.hide(v)),
            _ => {}
        }
    }

    fn hidden<'t>(&self, text: &'t str) -> Cow<'t, str> {
        self.hide.replace_all(text, NoExpand(HIDDEN))
    }
}

fn line(out: &mut impl Write, v: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, v)?;
    out.write_all(b"\n")
}

/// The secret values an export hides: from the config (see `walk`), the key files it names (dictation's and voice's at their defaults too), the kitty remote-control password,
/// the files with a secret name in `config_dirs`, and seimei's own secret files in the data folder, the dev server's and the state folder.
pub fn secrets(config: &toml::Table, config_dirs: &[PathBuf], data: &Path, state: &Path) -> Vec<String> {
    let mut out = vec![];
    for (k, v) in config {
        walk(v, k, k, &mut out);
    }
    // A plugin keeps its token or password there by default, as service-token or monitor-token, when its config names no file.
    for e in config_dirs.iter().flat_map(std::fs::read_dir).flatten().flatten() {
        if secret_name(&e.file_name().to_string_lossy()) {
            out.extend(small_text(&e.path(), MAX_KEY_FILE).map(|t| t.trim().to_string()));
        }
    }
    let asr = crate::asr::Config::from_toml(config.get("asr"));
    let voice = crate::voice::Config::from_toml(config.get("voice"));
    for f in [&asr.key_file, &voice.key_file, &voice.search_key_file, &voice.heygen_key_file] {
        out.extend(small_text(f, MAX_KEY_FILE).map(|t| t.trim().to_string()));
    }
    out.extend(crate::terminal::password_in(data));
    let mut dirs = vec![data.to_path_buf(), data.join("dev"), state.to_path_buf()];
    dirs.sort();
    dirs.dedup();
    for dir in dirs {
        for name in SECRETS {
            match name.strip_suffix('/') {
                Some(sub) => {
                    let files = std::fs::read_dir(dir.join(sub)).into_iter().flatten().flatten();
                    files.for_each(|e| secret_file(&e.path(), &mut out));
                }
                None => secret_file(&dir.join(name), &mut out),
            }
        }
    }
    out.retain(|s| s.chars().count() >= MIN_SECRET);
    out.sort();
    out.dedup();
    out
}

/// `secrets` for this install, from its config file and data folder.
/// Err when config.toml is there but cannot be read or parsed; the log gets where, but not toml's quote of the line, which may hold a secret.
pub fn secrets_here(state: &Path) -> Result<Vec<String>, String> {
    let refused = "config.toml does not parse, so seimei cannot tell which values to hide. Fix it and export again.";
    let config = match std::fs::read_to_string(crate::util::config_file()) {
        Ok(text) => toml::from_str(&text).map_err(|e| {
            let at = e.span().map_or(0, |s| text[..s.start].matches('\n').count() + 1);
            eprintln!("seimei: export refused: config.toml line {at}: {}", e.message());
            refused.to_string()
        })?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(e) => {
            eprintln!("seimei: export refused: config.toml: {e}");
            return Err(refused.into());
        }
    };
    // The folder of config.toml, and ~/.config/seimei, where the plugins keep their tokens by default also when XDG_CONFIG_HOME is set.
    let mut config_dirs = vec![crate::util::config_file().parent().map(Path::to_path_buf).unwrap_or_default()];
    config_dirs.push(PathBuf::from(expand("~/.config/seimei")));
    config_dirs.dedup();
    Ok(secrets(&config, &config_dirs, &crate::util::data_dir(), state))
}

/// A config value under `key`, in the top table `top`: a value with a secret name or an auth scheme ("Bearer <token>"), the login of any URL, and a plugin's whole URL.
fn walk(v: &toml::Value, key: &str, top: &str, out: &mut Vec<String>) {
    match v {
        // key_file, token_file, password_file: what is in the file is the secret.
        toml::Value::String(s) if key.ends_with("_file") && secret_name(key) => {
            out.extend(small_text(Path::new(&expand(s)), MAX_KEY_FILE).map(|t| t.trim().to_string()));
        }
        toml::Value::String(s) => {
            let token = scheme(s);
            if secret_name(key) || token.is_some() {
                out.push(s.clone());
            }
            out.extend(token);
            userinfo(s, out);
            if top == "plugins" && key == "url" {
                plugin_url(s, out);
            }
        }
        toml::Value::Table(t) => {
            for (k, v) in t {
                walk(v, k, top, out);
            }
        }
        toml::Value::Array(a) => a.iter().for_each(|v| walk(v, key, top, out)),
        _ => {}
    }
}

/// A name that says its value is a secret, in any case or spelling: OPENAI_API_KEY, PGPASSWORD, MYSQL_PWD, GITHUB_PAT, accessToken, X-Api-Key.
/// A word of it (split at "_", "-", "." and camelCase) holds one of the stems, ends in "key", or is "pat".
fn secret_name(key: &str) -> bool {
    const STEMS: [&str; 9] = ["token", "secret", "pass", "pwd", "auth", "credential", "cookie", "session", "private"];
    let is = |w: &str| {
        STEMS.iter().any(|s| w.contains(s)) || w.ends_with("key") || w.ends_with("keys") || w == "pat" || w == "pats"
    };
    words(key).iter().any(|w| is(w))
}

/// A name's words, lowercase: "clientSecret" and "CLIENT_SECRET" both give client, secret.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || (lower && c.is_uppercase()) {
            words.push(String::new());
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
        if c.is_alphanumeric() {
            words.last_mut().unwrap().extend(c.to_lowercase());
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

/// The credentials in "Bearer <token>", "Basic <...>" or "Token <...>".
fn scheme(s: &str) -> Option<String> {
    let (scheme, rest) = s.trim().split_once(' ')?;
    ["bearer", "basic", "token"].contains(&scheme.to_lowercase().as_str()).then(|| rest.trim().to_string())
}

/// The login in each URL: "user:password" of postgres://user:password@host, and the password alone.
fn userinfo(s: &str, out: &mut Vec<String>) {
    for (at, _) in s.match_indices("://") {
        let rest = &s[at + 3..];
        let host = &rest[..rest.find(|c: char| "/?#".contains(c) || c.is_whitespace()).unwrap_or(rest.len())];
        if let Some((login, _)) = host.rsplit_once('@') {
            out.push(login.into());
            out.extend(login.split_once(':').map(|(_, pw)| pw.to_string()));
        }
    }
}

/// An MCP server's URL may hold its key in the path or the query: the URL whole, its path and query, and each long part of them.
fn plugin_url(s: &str, out: &mut Vec<String>) {
    out.push(s.into());
    let rest = s.split_once("://").map_or(s, |(_, r)| r);
    if let Some(at) = rest.find(['/', '?']) {
        let tail = &rest[at..];
        out.push(tail.into());
        out.extend(
            tail.split(['/', '?', '&', '=', '#', ';']).filter(|p| p.chars().count() >= MIN_LINE).map(String::from),
        );
    }
}

/// One of seimei's own secret files: its text whole, each long line (a key shown with line numbers is no one match), and in JSON each value with a secret name.
fn secret_file(path: &Path, out: &mut Vec<String>) {
    let Some(text) = small_text(path, MAX_SECRET_FILE) else { return };
    out.push(text.trim().into());
    long_lines(&text, out);
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        json_secrets(&v, "", out);
    }
}

/// Each string under a secret name, whole and by its long lines (a PEM key in a JSON string is many lines once read).
fn json_secrets(v: &Value, key: &str, out: &mut Vec<String>) {
    match v {
        Value::String(s) if secret_name(key) => {
            out.push(s.clone());
            long_lines(s, out);
        }
        Value::Array(a) => a.iter().for_each(|v| json_secrets(v, key, out)),
        Value::Object(o) => o.iter().for_each(|(k, v)| json_secrets(v, k, out)),
        _ => {}
    }
}

fn long_lines(text: &str, out: &mut Vec<String>) {
    out.extend(text.lines().map(str::trim).filter(|l| l.chars().count() >= MIN_LINE).map(String::from));
}

/// A small text file, links followed: the user may keep a key elsewhere and link it in. A FIFO does not block the read.
fn small_text(path: &Path, max: u64) -> Option<String> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    if !f.metadata().is_ok_and(|m| m.is_file() && m.len() <= max) {
        return None;
    }
    let mut text = String::new();
    f.take(max).read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export(state: &Path, deny: &[String], secrets: &[&str]) -> Vec<Value> {
        let secrets: Vec<String> = secrets.iter().map(|s| s.to_string()).collect();
        let mut out = vec![];
        write(state, deny, &secrets, &mut out).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["workers", "threads", "files", "mcp", "signing", "firebase"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        dir
    }

    #[test]
    fn only_the_listed_files_go_in() {
        let dir = state("listed");
        let mut events =
            b"{\"id\":1,\"type\":\"user\",\"text\":\"hi\"}\n{cut off\n{\"id\":2,\"text\":\"\xff\"}\n".to_vec();
        events.extend(b"{\"id\":3,\"type\":\"user\",\"text\":\"after\"}\n");
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        std::fs::write(dir.join("workers/w1.jsonl"), "{\"id\":1,\"type\":\"assistant\",\"text\":\"done\"}\n").unwrap();
        std::fs::write(dir.join("tasks.json"), "{\"tasks\":[]}").unwrap();
        std::fs::write(dir.join("notes.md"), "- likes tea\n").unwrap();
        std::fs::write(dir.join("audit.jsonl"), "{\"n\":3}\n").unwrap();
        std::fs::write(dir.join("audit-20260102-000000.jsonl"), "{\"n\":2}\n").unwrap();
        std::fs::write(dir.join("audit-20260101-000000.jsonl"), "{\"n\":1}\n").unwrap();
        std::fs::write(dir.join("files/cat.png"), "12345").unwrap();
        for secret in ["auth.json", "unlock", "push-vapid.pem", "kitty-rc.conf", "mcp/w1.json", "signing/key"] {
            std::fs::write(dir.join(secret), "{\"secret\": true}").unwrap();
        }
        let lines = export(&dir, &[], &[]);
        assert_eq!(lines[0]["export"], "seimei");
        let files: Vec<&str> = lines[1..].iter().map(|l| l["file"].as_str().unwrap()).collect();
        let audit = ["audit-20260101-000000.jsonl", "audit-20260102-000000.jsonl", "audit.jsonl"];
        let before = ["events.jsonl", "events.jsonl", "workers/w1.jsonl", "tasks.json", "notes.md"];
        assert_eq!(files, [&before[..], &audit, &["files/cat.png"]].concat());
        assert_eq!((lines[1]["line"]["text"].as_str(), lines[2]["line"]["text"].as_str()), (Some("hi"), Some("after")));
        assert_eq!(lines[4]["data"], json!({"tasks": []}));
        assert_eq!(lines[5]["text"], "- likes tea\n");
        let n: Vec<&Value> = lines[6..9].iter().map(|l| &l["line"]["n"]).collect();
        assert_eq!(n, [1, 2, 3], "the rotated audit logs, oldest first");
        assert_eq!(lines[9], json!({"file": "files/cat.png", "bytes": 5}), "a picture by name and size only");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn denied_paths_and_links_stay_out() {
        let dir = state("denied");
        std::fs::write(dir.join("notes.md"), "notes").unwrap();
        std::fs::write(dir.join("style.md"), "style").unwrap();
        std::fs::write(dir.join("workers/w1.jsonl"), "{\"id\":1}\n").unwrap();
        std::fs::write(dir.join("auth.json"), "{\"password\": 1}").unwrap();
        std::os::unix::fs::symlink(dir.join("auth.json"), dir.join("tasks.json")).unwrap();
        std::fs::hard_link(dir.join("auth.json"), dir.join("watches.json")).unwrap();
        std::fs::hard_link(dir.join("auth.json"), dir.join("threads/t1.jsonl")).unwrap();
        let deny = [format!("{}/notes.md", dir.display()), format!("{}/workers/", dir.display())];
        let files: Vec<String> =
            export(&dir, &deny, &[]).iter().skip(1).map(|l| l["file"].as_str().unwrap().into()).collect();
        assert_eq!(files, ["style.md"], "no denied path, symlink or hard link");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_and_private_keys_are_hidden_everywhere() {
        let dir = state("hidden");
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        let cut = "{\"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqhkiG9w0B";
        let line = json!({"id": 1, "type": "tool_result", "text": "Authorization: Bearer scout_app_123456",
            "deep": [{"x": "pw hunter22!"}], "key": format!("before\n{pem}\nafter"), "cut": cut});
        std::fs::write(dir.join("audit.jsonl"), format!("{line}\n")).unwrap();
        std::fs::write(dir.join("notes.md"), "the token is scout_app_123456").unwrap();
        let lines = export(&dir, &[], &["scout_app_123456", "Bearer scout_app_123456", "hunter22!", "abc"]);
        assert_eq!(lines[1]["text"], "the token is [hidden]");
        let audit = &lines[2]["line"];
        assert_eq!(audit["text"], "Authorization: [hidden]");
        assert_eq!(audit["deep"][0]["x"], "pw [hidden]");
        assert_eq!(audit["key"], "before\n[hidden]\nafter");
        assert_eq!(audit["cut"], "{\"private_key\": \"[hidden]", "a key cut off is hidden to the end");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_secrets_by_name_scheme_and_url() {
        let dir = state("config");
        std::fs::write(dir.join("unlock"), "screen-pass\n").unwrap();
        std::fs::write(dir.join("kitty-rc.conf"), "remote_control_password \"kitty-pass\" ls\n").unwrap();
        let key = dir.join("openrouter-key");
        std::fs::write(&key, "sk-or-v1-secretvalue\n").unwrap();
        std::fs::write(dir.join("monitor.tok"), "uk1_monitor-api-key\n").unwrap();
        std::fs::write(dir.join("monitor.pw"), "monitor-admin-pw\n").unwrap();
        std::fs::write(dir.join("ca.pem"), "not-a-secret-certificate\n").unwrap();
        // The plugins' tokens at their default paths: beside config.toml, or in ~/.config/seimei when XDG_CONFIG_HOME moves config.toml.
        std::fs::write(dir.join("service-token"), "svc-long-lived-token\n").unwrap();
        let home = dir.join("home-config");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("cluster-token"), "seimei@cluster!seimei=0f1e2d3c-cluster-secret\n").unwrap();
        std::fs::write(home.join("backup-token"), "seimei@backup!seimei:0a1b2c3d-backup-secret\n").unwrap();
        std::fs::write(home.join("backup.pem"), "not-a-secret-either\n").unwrap();
        // Every key file in the temp folder: the test reads none of the user's.
        let cfg: toml::Table = toml::from_str(&format!(
            r#"
            [asr]
            key_file = "{key}"
            keyterms = ["seimei", "shikigami"]
            [voice]
            key_file = "{none}/a"
            search_key_file = "{none}/b"
            heygen_key_file = "{none}/c"
            [plugins.scout]
            url = "https://scout.example/mcp"
            headers = {{ Authorization = "Bearer scout_app_abcdef", Accept = "application/json", X-Trace = "Token tr4ce-value" }}
            [plugins.deals]
            url = "https://deals.example/k3y-in-the-path-0123456789/mcp?x=1"
            [plugins.monitor]
            token_file = "{none}/monitor.tok"
            password_file = "{none}/monitor.pw"
            ca_file = "{none}/ca.pem"
            [agents.gem]
            command = "gemini"
            env = {{ GEMINI_API_KEY = "gem-key-123456", HOME_DIR = "/home/someone", PGPASSWORD = "pg-pass-123", accessToken = "acc-tok-123", DATABASE_URL = "postgres://app:db-pw-123@db.local/x" }}
            "#,
            key = key.display(),
            none = dir.display()
        ))
        .unwrap();
        let got = secrets(&cfg, &[dir.clone(), home], &dir, &dir);
        let want = [
            "Bearer scout_app_abcdef",
            "scout_app_abcdef",
            "tr4ce-value",
            "gem-key-123456",
            "pg-pass-123",
            "acc-tok-123",
            "app:db-pw-123",
            "db-pw-123",
            "https://scout.example/mcp",
            "/k3y-in-the-path-0123456789/mcp?x=1",
            "k3y-in-the-path-0123456789",
            "sk-or-v1-secretvalue",
            "screen-pass",
            "kitty-pass",
            "uk1_monitor-api-key",
            "monitor-admin-pw",
            "svc-long-lived-token",
            "seimei@cluster!seimei=0f1e2d3c-cluster-secret",
            "seimei@backup!seimei:0a1b2c3d-backup-secret",
        ];
        for want in want {
            assert!(got.contains(&want.to_string()), "{want} in {got:?}");
        }
        for no in [
            "application/json",
            "/home/someone",
            "gemini",
            "seimei",
            "shikigami",
            "/mcp",
            "not-a-secret-certificate",
            "not-a-secret-either",
        ] {
            assert!(!got.contains(&no.to_string()), "{no} in {got:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seimei_secret_files_are_hidden_in_tool_output() {
        let dir = state("files");
        let body = ["MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7", "AoIBAQC7aBcDeFgHiJkLmNoPq"];
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{}\n{}\n-----END PRIVATE KEY-----\n", body[0], body[1]);
        let fcm = json!({"type": "service_account", "project_id": "my-app", "private_key_id": "0123456789abcdef0123", "private_key": pem});
        std::fs::write(dir.join("firebase/service-account.json"), serde_json::to_string_pretty(&fcm).unwrap()).unwrap();
        std::fs::create_dir_all(dir.join("dev")).unwrap();
        let vapid = "MHcCAQEEIBxYzVapidKeyBody0123456789";
        std::fs::write(
            dir.join("dev/push-vapid.pem"),
            format!("-----BEGIN EC PRIVATE KEY-----\n{vapid}\n-----END EC PRIVATE KEY-----\n"),
        )
        .unwrap();
        // As an agent's `cat`, `sed -n 2,3p | cat -n` and `jq` would show them.
        let numbered: String = body.iter().enumerate().map(|(i, l)| format!("{:6}\t{l}\n", i + 2)).collect();
        let shown = [numbered, format!("key: {vapid}"), "\"0123456789abcdef0123\"".into(), fcm.to_string()];
        let events: String = shown.iter().map(|t| format!("{}\n", json!({"type": "tool_result", "text": t}))).collect();
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        let secrets = secrets(&toml::Table::new(), std::slice::from_ref(&dir), &dir, &dir.join("dev"));
        let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let text: String = export(&dir, &[], &secrets).iter().map(|l| l.to_string()).collect();
        for leak in [body[0], body[1], vapid, "0123456789abcdef0123"] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
        assert!(text.contains("my-app"), "what is no secret stays: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_names() {
        let yes = ["OPENAI_API_KEY", "token", "Authorization", "X-Api-Key", "GH_TOKENS", "db.password", "PGPASSWORD"];
        let yes2 = ["MYSQL_PWD", "GITHUB_PAT", "accessToken", "clientSecret", "sessionId", "privateKey", "Cookie"];
        for k in yes.into_iter().chain(yes2) {
            assert!(secret_name(k), "{k}");
        }
        for k in ["keyterms", "keywords", "url", "PATH", "deny_paths", "dispatcher", "Accept", "HOME_DIR"] {
            assert!(!secret_name(k), "{k}");
        }
    }
}
