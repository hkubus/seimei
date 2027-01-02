//! Single-file SQLite FTS5 BM25 memory index (`memory.db`) over rules, state, assets, archives, research, tasks, and conversational events.
//! The database is a rebuildable derived cache; markdown files and `events.jsonl` remain the sole canonical state.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use chrono::NaiveDate;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::sqlite::{
    SQLITE, SQLITE_CORRUPT, SQLITE_DONE, SQLITE_NOTADB, SQLITE_OK, SQLITE_OPEN_CREATE, SQLITE_OPEN_READONLY,
    SQLITE_OPEN_READWRITE, SQLITE_OPEN_URI, SQLITE_ROW, SqliteApi, SqliteGuard, ro_uri,
};
use crate::util::local_time;

pub const SCOPES: [&str; 8] = ["rules", "state", "assets", "archive", "research", "memory", "tasks", "events"];
pub const DEFAULT_LIMIT: usize = 8;
pub const MAX_LIMIT: usize = 25;
/// Maximum unique query tokens forwarded to FTS5 so pasted logs cannot exceed SQLite's expression stack.
const MAX_QUERY_TOKENS: usize = 32;
const SCHEMA_VERSION: &str = "2";
const DB_BUSY_TIMEOUT_MS: i32 = 2000;
const CHUNK_MAX_CHARS: usize = 4000;
const EXCERPT_BEFORE: usize = 60;
const EXCERPT_WIDTH: usize = 220;
const EVENT_KINDS: [&str; 7] = ["user", "assistant", "voice", "worker", "system", "image", "file"];

static SYNC_LOCK: LazyLock<Mutex<()>> = LazyLock::new(Mutex::default);
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub source: String,
    pub path: String,
    pub heading: String,
    pub line: usize,
    pub date: String,
    pub excerpt: String,
    pub score: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncStats {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub events_indexed: usize,
    pub rebuilt: bool,
}

#[derive(Deserialize)]
struct EventRow {
    id: Option<Value>,
    #[serde(default)]
    t: f64,
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    caption: Option<String>,
    who: Option<Value>,
}

struct Chunk {
    heading: String,
    line: usize,
    date: String,
    body: String,
}

struct Row<'a> {
    source: &'a str,
    path: &'a str,
    heading: &'a str,
    body: &'a str,
    line: usize,
    date: &'a str,
}

type FileStates = HashMap<String, (i64, i64, String)>;

pub fn db_path(state_dir: &Path) -> PathBuf {
    state_dir.join("memory.db")
}

fn memory_files_dir() -> Option<PathBuf> {
    let home = crate::paths::home();
    let encoded: String = home.to_str()?.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let base = std::env::var("CLAUDE_CONFIG_DIR") // lint: allow scoped-name
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(crate::paths::expand(&s)))
        .unwrap_or_else(|| home.join(".claude")); // lint: allow scoped-name
    let dir = base.join("projects").join(encoded).join("memory");
    dir.is_dir().then_some(dir)
}

fn is_corrupt_err(rc: i32, msg: &str) -> bool {
    if rc == SQLITE_CORRUPT || rc == SQLITE_NOTADB {
        return true;
    }
    let low = msg.to_ascii_lowercase();
    low.contains("malformed")
        || low.contains("not a database")
        || low.contains("corrupt")
        || low.contains("disk image")
        || low.contains("no such table")
}

fn remove_db_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm"] {
        let mut s = path.as_os_str().to_os_string();
        s.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
}

fn open_db(api: &SqliteApi, path: &Path) -> Result<SqliteGuard, (i32, String)> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| (-1, "db path contains NUL".into()))?;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let rc = unsafe {
        (api.open_v2)(cpath.as_ptr(), &mut raw, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, std::ptr::null())
    };
    let guard = SqliteGuard { ptr: raw, free: api.close_v2 };
    if rc != SQLITE_OK || guard.ptr.is_null() {
        let msg = api.last_error(guard.ptr);
        return Err((rc, msg));
    }
    unsafe { (api.busy_timeout)(guard.ptr, DB_BUSY_TIMEOUT_MS) };
    api.exec_sql(guard.ptr, "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(guard)
}

fn open_db_readonly(api: &SqliteApi, path: &Path) -> Result<SqliteGuard, (i32, String)> {
    let uri = ro_uri(path).ok_or_else(|| (-1, "db path is not valid UTF-8 or contains NUL".into()))?;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let rc = unsafe { (api.open_v2)(uri.as_ptr(), &mut raw, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI, std::ptr::null()) };
    let guard = SqliteGuard { ptr: raw, free: api.close_v2 };
    if rc != SQLITE_OK || guard.ptr.is_null() {
        let msg = api.last_error(guard.ptr);
        return Err((rc, msg));
    }
    unsafe { (api.busy_timeout)(guard.ptr, DB_BUSY_TIMEOUT_MS) };
    Ok(guard)
}

fn init_schema(api: &SqliteApi, db: *mut std::ffi::c_void) -> Result<(), (i32, String)> {
    api.exec_sql(
        db,
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS file_state (
             path TEXT PRIMARY KEY,
             mtime_ns INTEGER NOT NULL,
             size INTEGER NOT NULL,
             source TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS chunks_meta (
             rowid INTEGER PRIMARY KEY,
             source TEXT NOT NULL,
             path TEXT NOT NULL,
             heading TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS chunks_meta_path ON chunks_meta(path);
         CREATE INDEX IF NOT EXISTS chunks_meta_source_heading ON chunks_meta(source, heading);
         CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
             source,
             path,
             heading,
             body,
             line UNINDEXED,
             date UNINDEXED,
             tokenize='unicode61 tokenchars ''-_#/'''
         );",
    )
}

fn prepare(api: &SqliteApi, db: *mut std::ffi::c_void, sql: &CStr) -> Result<SqliteGuard, (i32, String)> {
    let mut raw_stmt: *mut std::ffi::c_void = std::ptr::null_mut();
    let rc = unsafe { (api.prepare_v2)(db, sql.as_ptr(), -1, &mut raw_stmt, std::ptr::null_mut()) };
    let stmt = SqliteGuard { ptr: raw_stmt, free: api.finalize };
    if rc != SQLITE_OK || stmt.ptr.is_null() {
        return Err((rc, api.last_error(db)));
    }
    Ok(stmt)
}

fn get_meta(api: &SqliteApi, db: *mut std::ffi::c_void, key: &str) -> Result<Option<String>, (i32, String)> {
    let stmt = prepare(api, db, c"SELECT value FROM meta WHERE key = ?1")?;
    if api.bind_str(stmt.ptr, 1, key) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc == SQLITE_ROW {
        Ok(Some(api.read_text(stmt.ptr, 0)))
    } else if step_rc == SQLITE_DONE {
        Ok(None)
    } else {
        Err((step_rc, api.last_error(db)))
    }
}

fn set_meta(api: &SqliteApi, db: *mut std::ffi::c_void, key: &str, value: &str) -> Result<(), (i32, String)> {
    let stmt = prepare(api, db, c"INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")?;
    if api.bind_str(stmt.ptr, 1, key) != SQLITE_OK || api.bind_str(stmt.ptr, 2, value) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc == SQLITE_DONE { Ok(()) } else { Err((step_rc, api.last_error(db))) }
}

fn load_file_states(api: &SqliteApi, db: *mut std::ffi::c_void) -> Result<FileStates, (i32, String)> {
    let stmt = prepare(api, db, c"SELECT path, mtime_ns, size, source FROM file_state")?;
    let mut out = HashMap::new();
    loop {
        let step_rc = unsafe { (api.step)(stmt.ptr) };
        if step_rc == SQLITE_ROW {
            let path = api.read_text(stmt.ptr, 0);
            let mtime_ns = unsafe { (api.column_int64)(stmt.ptr, 1) };
            let size = unsafe { (api.column_int64)(stmt.ptr, 2) };
            let source = api.read_text(stmt.ptr, 3);
            out.insert(path, (mtime_ns, size, source));
        } else if step_rc == SQLITE_DONE {
            break;
        } else {
            return Err((step_rc, api.last_error(db)));
        }
    }
    Ok(out)
}

fn file_mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.mtime().saturating_mul(1_000_000_000).saturating_add(meta.mtime_nsec())
}

fn collect_md_dir(dir: &Path, source: &'static str, out: &mut Vec<(&'static str, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    paths.sort();
    for p in paths {
        out.push((source, p));
    }
}

fn collect_sources(state_dir: &Path, extra_memory_dir: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let mut out = vec![];
    let mut has_split = false;
    for (source, name) in [("rules", "rules.md"), ("state", "state.md"), ("assets", "assets.md")] {
        let p = state_dir.join(name);
        if p.is_file() {
            has_split = true;
            out.push((source, p));
        }
    }
    // Index legacy notes.md under state when split files do not exist yet.
    if !has_split {
        let notes = state_dir.join("notes.md");
        if notes.is_file() {
            out.push(("state", notes));
        }
    }
    collect_md_dir(&state_dir.join("notes-archive"), "archive", &mut out);
    collect_md_dir(&state_dir.join("research"), "research", &mut out);
    if let Some(dir) = extra_memory_dir {
        collect_md_dir(dir, "memory", &mut out);
    }
    for name in ["tasks.json", "tasks-archive.json"] {
        let p = state_dir.join(name);
        if p.is_file() {
            out.push(("tasks", p));
        }
    }
    out
}

fn is_md_heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes).is_some_and(|b| b.is_ascii_whitespace()) {
        Some(trimmed[hashes..].trim())
    } else {
        None
    }
}

fn first_date(text: &str) -> String {
    DATE_RE.find(text).map(|m| m.as_str().to_string()).unwrap_or_default()
}

fn chunk_markdown(path: &Path, text: &str) -> Vec<Chunk> {
    let fallback_date = path.file_name().and_then(|n| n.to_str()).map(first_date).unwrap_or_default();
    let mut chunks = vec![];
    let mut heading = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    let mut start_line = 1usize;
    let mut body = String::new();
    let mut body_chars = 0usize;

    let flush = |chunks: &mut Vec<Chunk>, heading: &str, start_line: usize, body: &mut String, chars: &mut usize| {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            let date = {
                let d = first_date(heading);
                if !d.is_empty() {
                    d
                } else {
                    let d = first_date(trimmed);
                    if !d.is_empty() { d } else { fallback_date.clone() }
                }
            };
            chunks.push(Chunk { heading: heading.to_string(), line: start_line, date, body: trimmed.to_string() });
        }
        body.clear();
        *chars = 0;
    };

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if let Some(h) = is_md_heading(line) {
            flush(&mut chunks, &heading, start_line, &mut body, &mut body_chars);
            heading = h.to_string();
            start_line = line_no;
            body.push_str(line);
            body.push('\n');
            body_chars += line.chars().count() + 1;
            continue;
        }
        let add = line.chars().count() + 1;
        if body_chars > 0 && body_chars + add > CHUNK_MAX_CHARS {
            flush(&mut chunks, &heading, start_line, &mut body, &mut body_chars);
            start_line = line_no;
        }
        if body.is_empty() {
            start_line = line_no;
        }
        body.push_str(line);
        body.push('\n');
        body_chars += add;
    }
    flush(&mut chunks, &heading, start_line, &mut body, &mut body_chars);
    chunks
}

fn task_date(t: &Value) -> String {
    for k in ["done_at", "updated", "since", "created"] {
        if let Some(ts) = t[k].as_f64().filter(|&v| v > 0.0) {
            return local_time(ts, "%Y-%m-%d");
        }
    }
    String::new()
}

fn insert_chunk(
    api: &SqliteApi,
    db: *mut std::ffi::c_void,
    stmt: *mut std::ffi::c_void,
    meta_stmt: *mut std::ffi::c_void,
    row: Row<'_>,
) -> Result<(), (i32, String)> {
    unsafe {
        (api.reset)(stmt);
        (api.clear_bindings)(stmt);
    }
    if api.bind_str(stmt, 1, row.source) != SQLITE_OK
        || api.bind_str(stmt, 2, row.path) != SQLITE_OK
        || api.bind_str(stmt, 3, row.heading) != SQLITE_OK
        || api.bind_str(stmt, 4, row.body) != SQLITE_OK
        || unsafe { (api.bind_int64)(stmt, 5, row.line as i64) } != SQLITE_OK
        || api.bind_str(stmt, 6, row.date) != SQLITE_OK
    {
        return Err((-1, api.last_error(db)));
    }
    let rc = unsafe { (api.step)(stmt) };
    if rc != SQLITE_DONE {
        return Err((rc, api.last_error(db)));
    }
    unsafe {
        (api.reset)(meta_stmt);
        (api.clear_bindings)(meta_stmt);
    }
    if api.bind_str(meta_stmt, 1, row.source) != SQLITE_OK
        || api.bind_str(meta_stmt, 2, row.path) != SQLITE_OK
        || api.bind_str(meta_stmt, 3, row.heading) != SQLITE_OK
    {
        return Err((-1, api.last_error(db)));
    }
    let rc = unsafe { (api.step)(meta_stmt) };
    if rc == SQLITE_DONE { Ok(()) } else { Err((rc, api.last_error(db))) }
}

fn delete_by_path(api: &SqliteApi, db: *mut std::ffi::c_void, path: &str) -> Result<(), (i32, String)> {
    let stmt =
        prepare(api, db, c"DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM chunks_meta WHERE path = ?1)")?;
    if api.bind_str(stmt.ptr, 1, path) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc != SQLITE_DONE {
        return Err((step_rc, api.last_error(db)));
    }
    let meta = prepare(api, db, c"DELETE FROM chunks_meta WHERE path = ?1")?;
    if api.bind_str(meta.ptr, 1, path) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(meta.ptr) };
    if step_rc == SQLITE_DONE { Ok(()) } else { Err((step_rc, api.last_error(db))) }
}

fn delete_task_file(api: &SqliteApi, db: *mut std::ffi::c_void, heading_tag: &str) -> Result<(), (i32, String)> {
    // Task rows store their `#id` in `path`, so `heading` carries the originating filename prefix.
    let stmt = prepare(
        api,
        db,
        c"DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM chunks_meta WHERE source = 'tasks' AND heading LIKE ?1)",
    )?;
    let pattern = format!("{heading_tag}:%");
    if api.bind_str(stmt.ptr, 1, &pattern) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc != SQLITE_DONE {
        return Err((step_rc, api.last_error(db)));
    }
    let meta = prepare(api, db, c"DELETE FROM chunks_meta WHERE source = 'tasks' AND heading LIKE ?1")?;
    if api.bind_str(meta.ptr, 1, &pattern) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(meta.ptr) };
    if step_rc == SQLITE_DONE { Ok(()) } else { Err((step_rc, api.last_error(db))) }
}

fn upsert_file_state(
    api: &SqliteApi,
    db: *mut std::ffi::c_void,
    path: &str,
    mtime_ns: i64,
    size: i64,
    source: &str,
) -> Result<(), (i32, String)> {
    let stmt =
        prepare(api, db, c"INSERT OR REPLACE INTO file_state (path, mtime_ns, size, source) VALUES (?1, ?2, ?3, ?4)")?;
    if api.bind_str(stmt.ptr, 1, path) != SQLITE_OK
        || unsafe { (api.bind_int64)(stmt.ptr, 2, mtime_ns) } != SQLITE_OK
        || unsafe { (api.bind_int64)(stmt.ptr, 3, size) } != SQLITE_OK
        || api.bind_str(stmt.ptr, 4, source) != SQLITE_OK
    {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc == SQLITE_DONE { Ok(()) } else { Err((step_rc, api.last_error(db))) }
}

fn delete_file_state(api: &SqliteApi, db: *mut std::ffi::c_void, path: &str) -> Result<(), (i32, String)> {
    let stmt = prepare(api, db, c"DELETE FROM file_state WHERE path = ?1")?;
    if api.bind_str(stmt.ptr, 1, path) != SQLITE_OK {
        return Err((-1, api.last_error(db)));
    }
    let step_rc = unsafe { (api.step)(stmt.ptr) };
    if step_rc == SQLITE_DONE { Ok(()) } else { Err((step_rc, api.last_error(db))) }
}

fn index_tasks_file(
    api: &SqliteApi,
    db: *mut std::ffi::c_void,
    insert_stmt: *mut std::ffi::c_void,
    meta_stmt: *mut std::ffi::c_void,
    path: &Path,
) -> Result<bool, (i32, String)> {
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("tasks.json");
    // Read and parse before deleting old rows so a transient write or syntax error never wipes indexed tasks.
    let Ok(bytes) = std::fs::read(path) else { return Ok(false) };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else { return Ok(false) };
    let arr = match val.as_array() {
        Some(a) => a,
        None => match val["tasks"].as_array() {
            Some(a) => a,
            None => return Ok(false),
        },
    };
    delete_task_file(api, db, fname)?;
    for (idx, t) in arr.iter().enumerate() {
        let id = t["id"].as_str().unwrap_or("");
        let title = t["title"].as_str().unwrap_or("");
        let project = t["project"].as_str().unwrap_or("");
        let state = t["state"].as_str().unwrap_or("");
        let owner = t["owner"].as_str().unwrap_or("");
        let note = t["note"].as_str().unwrap_or("");
        let heading = format!("{fname}: {project} / {state} / {owner}");
        let mut body = title.to_string();
        if !note.is_empty() {
            body.push('\n');
            body.push_str(note);
        }
        let date = task_date(t);
        insert_chunk(
            api,
            db,
            insert_stmt,
            meta_stmt,
            Row { source: "tasks", path: id, heading: &heading, body: &body, line: idx + 1, date: &date },
        )?;
    }
    Ok(true)
}

fn is_fast_skip_tool_line(trimmed: &[u8]) -> bool {
    trimmed.starts_with(b"{\"type\":\"tool\"")
        || trimmed.starts_with(b"{\"type\":\"tool_result\"")
        || trimmed.starts_with(b"{\"type\": \"tool\"")
        || trimmed.starts_with(b"{\"type\": \"tool_result\"")
}

fn index_events(
    api: &SqliteApi,
    db: *mut std::ffi::c_void,
    insert_stmt: *mut std::ffi::c_void,
    meta_stmt: *mut std::ffi::c_void,
    state_dir: &Path,
) -> Result<usize, (i32, String)> {
    let events_path = state_dir.join("events.jsonl");
    let mut file = match File::open(&events_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            api.exec_sql(
                db,
                "DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM chunks_meta WHERE source = 'events'); \
                 DELETE FROM chunks_meta WHERE source = 'events'",
            )?;
            set_meta(api, db, "events_offset", "0")?;
            set_meta(api, db, "events_ino", "0")?;
            set_meta(api, db, "events_line", "0")?;
            return Ok(0);
        }
        Err(_) => return Ok(0),
    };
    // fstat the opened handle so inode and size match the file being read.
    let Ok(meta) = file.metadata() else { return Ok(0) };
    let size = meta.len();
    let ino = meta.ino();
    let saved_offset = get_meta(api, db, "events_offset")?.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let saved_ino = get_meta(api, db, "events_ino")?.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let saved_line = get_meta(api, db, "events_line")?.and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);

    let (mut offset, mut line_no) = if saved_ino != ino || size < saved_offset {
        api.exec_sql(
            db,
            "DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM chunks_meta WHERE source = 'events'); \
             DELETE FROM chunks_meta WHERE source = 'events'",
        )?;
        (0u64, 0usize)
    } else if size == saved_offset {
        return Ok(0);
    } else {
        (saved_offset, saved_line)
    };

    if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
        api.exec_sql(
            db,
            "DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM chunks_meta WHERE source = 'events'); \
             DELETE FROM chunks_meta WHERE source = 'events'",
        )?;
        offset = 0;
        line_no = 0;
        let _ = file.seek(SeekFrom::Start(0));
    }
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut buf = Vec::with_capacity(4096);
    let mut indexed = 0usize;
    loop {
        buf.clear();
        let n = match reader.read_until(b'\n', &mut buf) {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        // Only advance past complete lines so a concurrent append is indexed cleanly on the next sync.
        if !buf.ends_with(b"\n") {
            break;
        }
        offset += n as u64;
        line_no += 1;
        let trimmed = buf.trim_ascii();
        if trimmed.is_empty() || is_fast_skip_tool_line(trimmed) {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<EventRow>(trimmed) else { continue };
        let Some(kind) = row.kind.as_deref() else { continue };
        if !EVENT_KINDS.contains(&kind) {
            continue;
        }
        let mut body = String::new();
        if let Some(t) = row.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            body.push_str(t);
        }
        if let Some(c) = row.caption.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(c);
        }
        if body.is_empty() {
            continue;
        }
        let eid = match row.id.as_ref() {
            Some(Value::Number(n)) => format!("event#{n}"),
            Some(Value::String(s)) if !s.is_empty() => format!("event#{s}"),
            _ => format!("events.jsonl:{line_no}"),
        };
        let who = row.who.as_ref().and_then(|v| v.as_str()).unwrap_or("");
        let heading = if who.is_empty() { kind.to_string() } else { format!("{kind} ({who})") };
        let date = if row.t > 0.0 { local_time(row.t, "%Y-%m-%d") } else { String::new() };
        insert_chunk(
            api,
            db,
            insert_stmt,
            meta_stmt,
            Row { source: "events", path: &eid, heading: &heading, body: &body, line: line_no, date: &date },
        )?;
        indexed += 1;
    }
    set_meta(api, db, "events_offset", &offset.to_string())?;
    set_meta(api, db, "events_ino", &ino.to_string())?;
    set_meta(api, db, "events_line", &line_no.to_string())?;
    Ok(indexed)
}

/// True when `events.jsonl` has new, rotated or reset lines since the last sync.
fn events_need_sync(api: &SqliteApi, db: *mut std::ffi::c_void, state_dir: &Path) -> Result<bool, (i32, String)> {
    let offset = get_meta(api, db, "events_offset")?.and_then(|s| s.parse::<u64>().ok());
    let ino = get_meta(api, db, "events_ino")?.and_then(|s| s.parse::<u64>().ok());
    let line = get_meta(api, db, "events_line")?.and_then(|s| s.parse::<u64>().ok());
    match std::fs::metadata(state_dir.join("events.jsonl")) {
        Ok(meta) => {
            let (Some(offset), Some(ino), Some(_)) = (offset, ino, line) else { return Ok(true) };
            Ok(meta.ino() != ino || meta.len() != offset)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(!matches!((offset, ino, line), (Some(0), Some(0), Some(0))))
        }
        Err(_) => Ok(false),
    }
}

fn sync_inner(
    api: &SqliteApi,
    path: &Path,
    state_dir: &Path,
    extra_memory_dir: Option<&Path>,
) -> Result<SyncStats, (i32, String)> {
    let conn = open_db(api, path)?;
    init_schema(api, conn.ptr)?;
    let ver = get_meta(api, conn.ptr, "schema_version")?;
    let mut stats = SyncStats::default();
    if ver.as_deref() != Some(SCHEMA_VERSION) {
        api.exec_sql(
            conn.ptr,
            "DELETE FROM chunks_fts; DELETE FROM chunks_meta; DELETE FROM file_state; DELETE FROM meta;",
        )?;
        set_meta(api, conn.ptr, "schema_version", SCHEMA_VERSION)?;
        stats.rebuilt = true;
    }

    let existing = load_file_states(api, conn.ptr)?;
    let sources = collect_sources(state_dir, extra_memory_dir);
    let mut seen = HashSet::new();
    let mut work = Vec::new();
    let mut needs = stats.rebuilt;
    for (source, fpath) in sources {
        let key = fpath.to_string_lossy().into_owned();
        seen.insert(key.clone());
        let Ok(meta) = std::fs::metadata(&fpath) else { continue };
        let mtime_ns = file_mtime_ns(&meta);
        let size = meta.len() as i64;
        if existing.get(&key).is_some_and(|&(m, s, _)| m == mtime_ns && s == size) {
            continue;
        }
        work.push((source, fpath));
        needs = true;
    }
    if existing.keys().any(|k| !seen.contains(k)) {
        needs = true;
    }
    if !needs && !events_need_sync(api, conn.ptr, state_dir)? {
        return Ok(stats);
    }

    api.exec_sql(conn.ptr, "BEGIN IMMEDIATE")?;
    let res = (|| -> Result<(), (i32, String)> {
        let insert_stmt = prepare(
            api,
            conn.ptr,
            c"INSERT INTO chunks_fts (source, path, heading, body, line, date) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let meta_stmt = prepare(
            api,
            conn.ptr,
            c"INSERT INTO chunks_meta (rowid, source, path, heading) VALUES (last_insert_rowid(), ?1, ?2, ?3)",
        )?;

        for (source, fpath) in work {
            let key = fpath.to_string_lossy().into_owned();
            let Ok(meta) = std::fs::metadata(&fpath) else { continue };
            let mtime_ns = file_mtime_ns(&meta);
            let size = meta.len() as i64;
            if existing.get(&key).is_some_and(|&(m, s, _)| m == mtime_ns && s == size) {
                continue;
            }
            if source == "tasks" {
                if !index_tasks_file(api, conn.ptr, insert_stmt.ptr, meta_stmt.ptr, &fpath)? {
                    continue;
                }
            } else {
                let Ok(bytes) = std::fs::read(&fpath) else { continue };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                delete_by_path(api, conn.ptr, &key)?;
                for chunk in chunk_markdown(&fpath, &text) {
                    insert_chunk(
                        api,
                        conn.ptr,
                        insert_stmt.ptr,
                        meta_stmt.ptr,
                        Row {
                            source,
                            path: &key,
                            heading: &chunk.heading,
                            body: &chunk.body,
                            line: chunk.line,
                            date: &chunk.date,
                        },
                    )?;
                }
            }
            upsert_file_state(api, conn.ptr, &key, mtime_ns, size, source)?;
            stats.files_indexed += 1;
        }

        for (old_path, (_, _, old_source)) in existing {
            if !seen.contains(&old_path) {
                if old_source == "tasks" {
                    let fname = Path::new(&old_path).file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if !fname.is_empty() {
                        delete_task_file(api, conn.ptr, fname)?;
                    }
                } else {
                    delete_by_path(api, conn.ptr, &old_path)?;
                }
                delete_file_state(api, conn.ptr, &old_path)?;
                stats.files_removed += 1;
            }
        }

        stats.events_indexed = index_events(api, conn.ptr, insert_stmt.ptr, meta_stmt.ptr, state_dir)?;
        Ok(())
    })();

    match res {
        Ok(()) => {
            api.exec_sql(conn.ptr, "COMMIT")?;
            Ok(stats)
        }
        Err(e) => {
            let _ = api.exec_sql(conn.ptr, "ROLLBACK");
            Err(e)
        }
    }
}

fn sync_with(state_dir: &Path, extra_memory_dir: Option<&Path>) -> Result<SyncStats, String> {
    let api = SQLITE.as_ref().ok_or_else(|| "libsqlite3.so.0 is not available".to_string())?;
    let _guard = SYNC_LOCK.lock().unwrap();
    let path = db_path(state_dir);
    match sync_inner(api, &path, state_dir, extra_memory_dir) {
        Ok(stats) => Ok(stats),
        Err((rc, msg)) if is_corrupt_err(rc, &msg) => {
            remove_db_files(&path);
            let mut rebuilt = sync_inner(api, &path, state_dir, extra_memory_dir)
                .map_err(|(r, m)| format!("memory index rebuild failed ({r}): {m}"))?;
            rebuilt.rebuilt = true;
            Ok(rebuilt)
        }
        Err((rc, msg)) => Err(format!("memory index sync failed ({rc}): {msg}")),
    }
}

/// Incrementally update `<state_dir>/memory.db`, rebuilding automatically if missing or corrupt.
pub fn sync(state_dir: &Path) -> Result<SyncStats, String> {
    let mem_dir = memory_files_dir();
    sync_with(state_dir, mem_dir.as_deref())
}

/// Like `sync`, with an explicit external memory dir for deterministic tests.
pub fn sync_with_memory_dir(state_dir: &Path, extra_memory_dir: Option<&Path>) -> Result<SyncStats, String> {
    sync_with(state_dir, extra_memory_dir)
}

fn query_tokens(query: &str) -> Vec<String> {
    let mut tokens = vec![];
    let mut seen = HashSet::new();
    let mut cur = String::new();
    for ch in query.chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '#' | '/') {
            cur.push(ch);
        } else if !cur.is_empty() {
            let tok = std::mem::take(&mut cur);
            if seen.insert(tok.to_ascii_lowercase()) {
                tokens.push(tok);
                if tokens.len() >= MAX_QUERY_TOKENS {
                    return tokens;
                }
            }
        }
    }
    if !cur.is_empty() && tokens.len() < MAX_QUERY_TOKENS && seen.insert(cur.to_ascii_lowercase()) {
        tokens.push(cur);
    }
    tokens
}

fn fts_match_expr(tokens: &[String], use_or: bool) -> String {
    let quoted: Vec<String> = tokens.iter().map(|t| format!("\"{}\"", t.replace('"', "\"\""))).collect();
    if use_or { quoted.join(" OR ") } else { quoted.join(" ") }
}

fn parse_scopes(scope: Option<&str>) -> Result<Vec<&'static str>, String> {
    let raw = scope.unwrap_or("").trim().to_ascii_lowercase();
    if raw.is_empty() || raw == "all" {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(&known) = SCOPES.iter().find(|&&s| s == part) {
            if !out.contains(&known) {
                out.push(known);
            }
        } else {
            return Err(format!("unknown scope '{part}'; expected all or one of: {}", SCOPES.join(", ")));
        }
    }
    Ok(out)
}

fn excerpt_around(body: &str, tokens: &[String]) -> String {
    let collapsed: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let total = collapsed.chars().count();
    if total <= EXCERPT_WIDTH {
        return collapsed;
    }
    let low = collapsed.to_ascii_lowercase();
    let match_byte = tokens.iter().filter_map(|t| low.find(&t.to_ascii_lowercase())).min().unwrap_or(0);
    let match_char = collapsed[..match_byte.min(collapsed.len())].chars().count();
    let start = match_char.saturating_sub(EXCERPT_BEFORE);
    let end = (start + EXCERPT_WIDTH).min(total);
    let mut s: String = collapsed.chars().skip(start).take(end - start).collect();
    if start > 0 {
        s.insert_str(0, "...");
    }
    if end < total {
        s.push_str("...");
    }
    s
}

fn run_query(
    api: &SqliteApi,
    path: &Path,
    match_expr: &str,
    scopes: &[&'static str],
    limit: usize,
    tokens: &[String],
) -> Result<Vec<Hit>, (i32, String)> {
    let conn = open_db_readonly(api, path)?;
    let scope_clause = if scopes.is_empty() {
        String::new()
    } else {
        let placeholders = (0..scopes.len()).map(|i| format!("?{}", i + 2)).collect::<Vec<_>>().join(", ");
        format!(" AND source IN ({placeholders})")
    };
    let limit_param = scopes.len() + 2;
    let sql = format!(
        "SELECT source, path, heading, body, line, date, bm25(chunks_fts) AS score \
         FROM chunks_fts WHERE chunks_fts MATCH ?1{scope_clause} \
         ORDER BY score LIMIT ?{limit_param}"
    );
    let csql = CString::new(sql).map_err(|_| (-1, "sql contains NUL".into()))?;
    let stmt = prepare(api, conn.ptr, &csql)?;
    if api.bind_str(stmt.ptr, 1, match_expr) != SQLITE_OK {
        return Err((-1, api.last_error(conn.ptr)));
    }
    for (i, &sc) in scopes.iter().enumerate() {
        if api.bind_str(stmt.ptr, (i + 2) as i32, sc) != SQLITE_OK {
            return Err((-1, api.last_error(conn.ptr)));
        }
    }
    if unsafe { (api.bind_int64)(stmt.ptr, limit_param as i32, limit as i64) } != SQLITE_OK {
        return Err((-1, api.last_error(conn.ptr)));
    }
    let mut hits = vec![];
    loop {
        let step_rc = unsafe { (api.step)(stmt.ptr) };
        if step_rc == SQLITE_ROW {
            let source = api.read_text(stmt.ptr, 0);
            let path = api.read_text(stmt.ptr, 1);
            let heading = api.read_text(stmt.ptr, 2);
            let body = api.read_text(stmt.ptr, 3);
            let line = unsafe { (api.column_int64)(stmt.ptr, 4) }.max(1) as usize;
            let date = api.read_text(stmt.ptr, 5);
            let score = unsafe { (api.column_double)(stmt.ptr, 6) };
            let excerpt = excerpt_around(&body, tokens);
            hits.push(Hit { source, path, heading, line, date, excerpt, score });
        } else if step_rc == SQLITE_DONE {
            break;
        } else {
            return Err((step_rc, api.last_error(conn.ptr)));
        }
    }
    Ok(hits)
}

fn search_with(
    state_dir: &Path,
    extra_memory_dir: Option<&Path>,
    query: &str,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let tokens = query_tokens(query);
    if tokens.is_empty() {
        return Ok(vec![]);
    }
    let scopes = parse_scopes(scope)?;
    let lim = limit.clamp(1, MAX_LIMIT);
    sync_with(state_dir, extra_memory_dir)?;
    let api = SQLITE.as_ref().ok_or_else(|| "libsqlite3.so.0 is not available".to_string())?;
    let path = db_path(state_dir);
    let and_expr = fts_match_expr(&tokens, false);
    let mut hits = run_query(api, &path, &and_expr, &scopes, lim, &tokens).or_else(|(rc, msg)| {
        if is_corrupt_err(rc, &msg) {
            let _guard = SYNC_LOCK.lock().unwrap();
            remove_db_files(&path);
            sync_inner(api, &path, state_dir, extra_memory_dir)
                .map_err(|(r, m)| format!("memory index rebuild failed ({r}): {m}"))?;
            drop(_guard);
            run_query(api, &path, &and_expr, &scopes, lim, &tokens)
                .map_err(|(r, m)| format!("memory query failed ({r}): {m}"))
        } else {
            Err(format!("memory query failed ({rc}): {msg}"))
        }
    })?;
    if hits.is_empty() && tokens.len() > 1 {
        let or_expr = fts_match_expr(&tokens, true);
        hits = run_query(api, &path, &or_expr, &scopes, lim, &tokens)
            .map_err(|(r, m)| format!("memory query failed ({r}): {m}"))?;
    }
    Ok(hits)
}

/// Sync `<state_dir>/memory.db` incrementally and return BM25-ranked snippets.
pub fn search(state_dir: &Path, query: &str, scope: Option<&str>, limit: usize) -> Result<Vec<Hit>, String> {
    let mem_dir = memory_files_dir();
    search_with(state_dir, mem_dir.as_deref(), query, scope, limit)
}

/// Like `search`, with an explicit external memory dir for deterministic tests.
pub fn search_with_memory_dir(
    state_dir: &Path,
    extra_memory_dir: Option<&Path>,
    query: &str,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    search_with(state_dir, extra_memory_dir, query, scope, limit)
}

/// Formats BM25 hits into compact text lines for `mcp__seimei__recall`.
pub fn format_hits(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "No matches.".into();
    }
    let today_opt = NaiveDate::parse_from_str(&local_time(crate::util::now(), "%Y-%m-%d"), "%Y-%m-%d").ok();
    let lines: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let loc = if h.source == "tasks" || h.source == "events" {
                h.path.clone()
            } else {
                format!("{}:{}", h.path, h.line)
            };
            let date_part = if h.date.is_empty() {
                String::new()
            } else {
                let stale = if h.source == "state"
                    && let Some(today) = today_opt
                    && let Ok(d) = NaiveDate::parse_from_str(&h.date, "%Y-%m-%d")
                    && (today - d).num_days() > crate::recall::STATE_STALE_DAYS
                {
                    " stale"
                } else {
                    ""
                };
                format!(" ({}{stale})", h.date)
            };
            format!("{}. [{}] {loc}{date_part} | {}", i + 1, h.source, h.excerpt)
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-memory-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fts5_indexes_all_corpora_and_preserves_special_tokens() {
        let dir = temp_dir("index");
        let mem = temp_dir("extmem");
        std::fs::create_dir_all(dir.join("research")).unwrap();
        std::fs::create_dir_all(dir.join("notes-archive")).unwrap();
        std::fs::write(dir.join("rules.md"), "# Rules\n- Keep replies concise.\n").unwrap();
        std::fs::write(dir.join("state.md"), "# alpha (2026-12-24)\nWorking on suite-alpha-v2.\n").unwrap();
        std::fs::write(
            dir.join("assets.md"),
            "eval-suite-x | /srv/eval-suite-x | real eval suite | rotating OIDC token rule | 2026-12-24\n",
        )
        .unwrap();
        std::fs::write(dir.join("research/notes.md"), "# Hardware\nTarget chip devnode-42 runs fast.\n").unwrap();
        std::fs::write(dir.join("notes-archive/2026-11.md"), "# Old\nArchived widget note.\n").unwrap();
        std::fs::write(mem.join("index-gpu.md"), "# GPU\nCheck driver flags for devnode-42.\n").unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#101","title":"Verify eval-suite-x","project":"proj","owner":"seimei","state":"done","note":"passed 10/10"}]}"##,
        )
        .unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            concat!(
                "{\"id\":1,\"t\":1766500000,\"type\":\"tool\",\"text\":\"ignored tool noise devnode-42\"}\n",
                "{\"id\":2,\"t\":1766500001,\"type\":\"tool_result\",\"text\":\"ignored result devnode-42\"}\n",
                "{\"id\":3,\"t\":1766500002,\"type\":\"user\",\"text\":\"remember eval-suite-x and #101\"}\n"
            ),
        )
        .unwrap();

        let first = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert!(first.rebuilt);
        assert_eq!(first.events_indexed, 1, "tool/tool_result rows must be skipped");

        let hits = search_with_memory_dir(&dir, Some(&mem), "eval-suite-x", None, 8).unwrap();
        assert!(hits.iter().any(|h| h.source == "assets"), "{hits:?}");
        assert!(hits.iter().any(|h| h.source == "tasks" && h.path == "#101"), "{hits:?}");
        assert!(hits.iter().any(|h| h.source == "events" && h.path == "event#3"), "{hits:?}");

        let id_hits = search_with_memory_dir(&dir, Some(&mem), "#101", Some("tasks"), 5).unwrap();
        assert_eq!(id_hits.len(), 1, "{id_hits:?}");
        assert_eq!(id_hits[0].path, "#101");

        let oidc_hits = search_with_memory_dir(&dir, Some(&mem), "OIDC", Some("assets"), 5).unwrap();
        assert_eq!(oidc_hits.len(), 1, "{oidc_hits:?}");

        let hw_hits = search_with_memory_dir(&dir, Some(&mem), "devnode-42", None, 10).unwrap();
        assert!(hw_hits.iter().all(|h| h.source != "events"), "tool noise must not index: {hw_hits:?}");
        assert!(hw_hits.iter().any(|h| h.source == "research"));
        assert!(hw_hits.iter().any(|h| h.source == "memory"));

        // Incremental no-op sync skips unchanged files and events.
        let second = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert!(!second.rebuilt);
        assert_eq!(second.files_indexed, 0);
        assert_eq!(second.events_indexed, 0);

        // Appending a conversational event indexes only the new row.
        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("events.jsonl")).unwrap();
        writeln!(f, "{{\"id\":4,\"t\":1766500010,\"type\":\"assistant\",\"text\":\"fresh append token xyz99\"}}")
            .unwrap();
        let third = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert_eq!(third.events_indexed, 1);
        let app_hits = search_with_memory_dir(&dir, Some(&mem), "xyz99", Some("events"), 5).unwrap();
        assert_eq!(app_hits.len(), 1);
        assert_eq!(app_hits[0].path, "event#4");

        // Deleting a file removes it from the index on next sync.
        std::fs::remove_file(dir.join("notes-archive/2026-11.md")).unwrap();
        let fourth = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert_eq!(fourth.files_removed, 1);
        assert!(search_with_memory_dir(&dir, Some(&mem), "widget", Some("archive"), 5).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&mem);
    }

    #[test]
    fn corrupt_db_rebuilds_cleanly() {
        let dir = temp_dir("corrupt");
        std::fs::write(dir.join("assets.md"), "alpha-asset | /tmp | test | ok | 2026-12-24\n").unwrap();
        let first = sync_with_memory_dir(&dir, None).unwrap();
        assert!(first.rebuilt);

        std::fs::write(db_path(&dir), b"not a valid sqlite database file at all!").unwrap();
        let hits = search_with_memory_dir(&dir, None, "alpha-asset", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "assets");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserved_fts_words_and_invalid_scope_are_safe() {
        let dir = temp_dir("syntax");
        std::fs::write(dir.join("rules.md"), "# Rules\nUse OR and NOT carefully.\n").unwrap();
        let hits = search_with_memory_dir(&dir, None, "OR \"NOT\" NEAR:*", None, 5).unwrap();
        assert!(!hits.is_empty());
        assert!(search_with_memory_dir(&dir, None, "rules", Some("bogus"), 5).is_err());

        // Huge queries and punctuation-heavy queries stay bounded and never error in FTS5.
        let huge = (0..500).map(|i| format!("tok{i}")).collect::<Vec<_>>().join(" ") + " OR rules";
        assert_eq!(query_tokens(&huge).len(), MAX_QUERY_TOKENS);
        assert!(search_with_memory_dir(&dir, None, &huge, None, 5).is_ok());
        assert!(search_with_memory_dir(&dir, None, "\"\" () * : ^ ' --- ### ///", None, 5).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_notes_indexed_and_bad_tasks_json_preserves_index() {
        let dir = temp_dir("legacy-and-tasks");
        std::fs::write(dir.join("notes.md"), "# Legacy\nUnique legacy token zephyr77.\n").unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#55","title":"Keep tasks safe","project":"demo","owner":"seimei","state":"open"}]}"##,
        )
        .unwrap();
        let hits = search_with_memory_dir(&dir, None, "zephyr77", Some("state"), 5).unwrap();
        assert_eq!(hits.len(), 1);
        let thits = search_with_memory_dir(&dir, None, "#55", Some("tasks"), 5).unwrap();
        assert_eq!(thits.len(), 1);

        // Corrupting tasks.json mid-write must not wipe already indexed tasks.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(dir.join("tasks.json"), b"{not valid json").unwrap();
        let still = search_with_memory_dir(&dir, None, "#55", Some("tasks"), 5).unwrap();
        assert_eq!(still.len(), 1, "transient parse failure must preserve indexed tasks");

        // Recovering tasks.json re-indexes normally on the next sync.
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#56","title":"Recovered task","project":"demo","owner":"seimei","state":"open"}]}"##,
        )
        .unwrap();
        let rec = search_with_memory_dir(&dir, None, "#56", Some("tasks"), 5).unwrap();
        assert_eq!(rec.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "reads SEIMEI_RECALL_DIR for live index verification"]
    fn live_recall_smoke() {
        let dir = PathBuf::from(std::env::var("SEIMEI_RECALL_DIR").expect("SEIMEI_RECALL_DIR"));
        let queries = std::env::var("SEIMEI_RECALL_Q").unwrap_or_default();
        let t0 = std::time::Instant::now();
        let stats = sync(&dir).unwrap();
        let sync_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let db_size = std::fs::metadata(db_path(&dir)).map(|m| m.len()).unwrap_or(0);
        println!(
            "sync: {sync_ms:.1} ms | db={db_size} B ({:.2} MiB) | files={} removed={} events={} rebuilt={}",
            db_size as f64 / (1024.0 * 1024.0),
            stats.files_indexed,
            stats.files_removed,
            stats.events_indexed,
            stats.rebuilt
        );
        let t1 = std::time::Instant::now();
        let noop = sync(&dir).unwrap();
        println!(
            "noop sync: {:.1} ms | files={} events={}",
            t1.elapsed().as_secs_f64() * 1000.0,
            noop.files_indexed,
            noop.events_indexed
        );
        for q in queries.split('|').map(str::trim).filter(|s| !s.is_empty()) {
            let qt = std::time::Instant::now();
            let hits = search(&dir, q, None, 5).unwrap();
            let q_ms = qt.elapsed().as_secs_f64() * 1000.0;
            println!("\nquery={q:?} ({q_ms:.2} ms, {} hits):\n{}", hits.len(), format_hits(&hits));
        }
    }
}

pub use markdown_index::{Config, DocHit, MemoryIndex};

mod markdown_index {
    use super::{DEFAULT_LIMIT, MAX_LIMIT};

    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::UNIX_EPOCH;

    use serde::Serialize;

    /// Maximum markdown file size indexed (2 MiB).
    const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
    /// Maximum characters in a returned snippet.
    const SNIPPET_CHARS: usize = 300;
    /// BM25 tuning constants.
    const BM25_K1: f64 = 1.2;
    const BM25_B: f64 = 0.75;
    /// Heading and path token boosts relative to body term frequency.
    const HEADING_BOOST: f64 = 3.0;
    const PATH_BOOST: f64 = 1.5;
    /// Small additive recency tiebreaker (never outweighs a meaningful BM25 gap).
    const RECENCY_MAX: f64 = 0.05;

    /// Configuration from `[memory]` in `config.toml`.
    #[derive(Clone, Debug)]
    pub struct Config {
        pub dir: PathBuf,
    }

    impl Default for Config {
        fn default() -> Self {
            Self { dir: crate::paths::home().join("memory") }
        }
    }

    impl Config {
        pub fn from_toml(v: Option<&toml::Value>) -> Self {
            let dir = v
                .and_then(|t| t.get("dir"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| PathBuf::from(crate::paths::expand(s)))
                .unwrap_or_else(|| crate::paths::home().join("memory"));
            Self { dir }
        }
    }

    /// One ranked markdown section returned by `MemoryIndex::search`.
    #[derive(Debug, Clone, Serialize)]
    pub struct DocHit {
        pub path: String,
        pub heading: String,
        pub start_line: usize,
        pub end_line: usize,
        pub score: f64,
        pub snippet: String,
    }

    #[derive(Clone)]
    struct Section {
        path: String,
        heading: String,
        start_line: usize,
        end_line: usize,
        mtime: f64,
        lines: Vec<String>,
        body_tf: HashMap<String, u32>,
        heading_tf: HashMap<String, u32>,
        path_tf: HashMap<String, u32>,
        doc_len: f64,
        body_lower: String,
        heading_lower: String,
    }

    struct CachedFile {
        mtime_nanos: u128,
        len: u64,
        sections: Vec<Arc<Section>>,
    }

    type ExtraFiles = Box<dyn Fn() -> Vec<(PathBuf, String)> + Send + Sync>;

    /// Incremental in-memory markdown index backed by `[memory] dir`, `notes.md`, standing rules, and per-thread notes.
    pub struct MemoryIndex {
        dir: PathBuf,
        notes: PathBuf,
        extra_files: OnceLock<ExtraFiles>,
        cache: Mutex<HashMap<PathBuf, CachedFile>>,
    }

    impl MemoryIndex {
        pub fn new(dir: PathBuf, notes: PathBuf) -> Self {
            Self { dir, notes, extra_files: OnceLock::new(), cache: Mutex::default() }
        }

        /// Registers a provider returning extra `(path, label)` markdown files to index (such as per-thread notes).
        pub fn set_extra_files(&self, f: impl Fn() -> Vec<(PathBuf, String)> + Send + Sync + 'static) {
            let _ = self.extra_files.set(Box::new(f));
        }

        pub fn dir(&self) -> &Path {
            &self.dir
        }

        pub fn notes(&self) -> &Path {
            &self.notes
        }

        /// Searches indexed markdown sections and returns up to `limit` (clamped to `1..=20`) ranked hits.
        pub fn search(
            &self,
            query: &str,
            limit: Option<usize>,
            path_prefix: Option<&str>,
            denied: &[String],
        ) -> Vec<DocHit> {
            let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
            let q_trimmed = query.trim();
            let q_tokens = tokenize(q_trimmed);
            if q_tokens.is_empty() {
                return vec![];
            }
            let unique_terms: Vec<String> = {
                let mut seen = HashSet::new();
                q_tokens.into_iter().filter(|t| seen.insert(t.clone())).collect()
            };
            let q_lower = q_trimmed.to_lowercase();
            let prefix = normalize_prefix(path_prefix);

            let files = self.discover_files(denied);
            let sections = self.load_sections(&files);
            if sections.is_empty() {
                return vec![];
            }

            let n_docs = sections.len() as f64;
            let avgdl = (sections.iter().map(|s| s.doc_len).sum::<f64>() / n_docs).max(1.0);

            // Compute document frequency per query term across the full corpus so scores stay stable under path_prefix.
            let mut df: HashMap<&str, usize> = HashMap::with_capacity(unique_terms.len());
            for term in &unique_terms {
                let count = sections.iter().filter(|s| section_matches_term(s, term) > 0.0).count();
                df.insert(term.as_str(), count);
            }

            let now_secs = crate::util::now();
            let mut scored: Vec<(f64, f64, &Section)> = Vec::new();
            for s in &sections {
                let s = s.as_ref();
                if let Some(ref pfx) = prefix
                    && !s.path.to_lowercase().starts_with(pfx)
                {
                    continue;
                }
                let mut bm25 = 0.0;
                let mut matched_terms = 0usize;
                for term in &unique_terms {
                    let tf = section_matches_term(s, term);
                    if tf <= 0.0 {
                        continue;
                    }
                    matched_terms += 1;
                    let doc_freq = *df.get(term.as_str()).unwrap_or(&0) as f64;
                    let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
                    let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * (s.doc_len / avgdl));
                    bm25 += idf * (tf * (BM25_K1 + 1.0)) / denom;
                }
                if matched_terms == 0 {
                    continue;
                }
                // Phrase and full-query coverage bonus when multiple terms match together.
                if unique_terms.len() > 1 {
                    if matched_terms == unique_terms.len() {
                        bm25 += 0.35;
                    }
                    if s.heading_lower.contains(&q_lower) {
                        bm25 += 0.5;
                    } else if s.body_lower.contains(&q_lower) {
                        bm25 += 0.25;
                    }
                }
                let age_days = ((now_secs - s.mtime).max(0.0)) / 86400.0;
                let recency = RECENCY_MAX / (1.0 + age_days / 30.0);
                scored.push((bm25 + recency, s.mtime, s));
            }

            scored.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then_with(|| b.1.total_cmp(&a.1))
                    .then_with(|| a.2.path.cmp(&b.2.path))
                    .then_with(|| a.2.start_line.cmp(&b.2.start_line))
            });

            scored
                .into_iter()
                .take(limit)
                .map(|(score, _, s)| DocHit {
                    path: s.path.clone(),
                    heading: s.heading.clone(),
                    start_line: s.start_line,
                    end_line: s.end_line,
                    score: (score * 1000.0).round() / 1000.0,
                    snippet: make_snippet(&s.lines, &unique_terms),
                })
                .collect()
        }

        fn discover_files(&self, denied: &[String]) -> Vec<(PathBuf, String)> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();

            if self.dir.is_dir() {
                let mut stack = vec![self.dir.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                    paths.sort();
                    for p in paths {
                        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
                        if name.starts_with('.') {
                            continue;
                        }
                        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
                        if meta.file_type().is_symlink() {
                            continue;
                        }
                        if meta.is_dir() {
                            stack.push(p);
                        } else if meta.is_file() && is_markdown(&p) {
                            if crate::permissions::path_denied(&p, denied) {
                                continue;
                            }
                            if let Ok(canon) = std::fs::canonicalize(&p)
                                && (crate::permissions::path_denied(&canon, denied) || !seen.insert(canon))
                            {
                                continue;
                            }
                            let rel = p.strip_prefix(&self.dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                            out.push((p, rel));
                        }
                    }
                }
            }

            let mut add_file = |path: PathBuf, label: String| {
                let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
                if meta.file_type().is_symlink() || !meta.is_file() || crate::permissions::path_denied(&path, denied) {
                    return;
                }
                let ok = match std::fs::canonicalize(&path) {
                    Ok(canon) => !crate::permissions::path_denied(&canon, denied) && seen.insert(canon),
                    Err(_) => true,
                };
                if ok {
                    out.push((path, label));
                }
            };

            add_file(self.notes.clone(), "notes.md".into());
            if let Some(state_dir) = self.notes.parent() {
                add_file(state_dir.join("rules.md"), "rules.md".into());
                add_file(state_dir.join("state.md"), "state.md".into());
            }
            if let Some(extra) = self.extra_files.get() {
                for (path, label) in extra() {
                    add_file(path, label);
                }
            }

            out
        }

        fn load_sections(&self, files: &[(PathBuf, String)]) -> Vec<Arc<Section>> {
            let live: HashSet<&PathBuf> = files.iter().map(|(p, _)| p).collect();
            let mut cache = self.cache.lock().unwrap();
            cache.retain(|p, _| live.contains(p));

            let mut all = Vec::new();
            for (path, rel) in files {
                let Ok(meta) = std::fs::metadata(path) else { continue };
                let len = meta.len();
                if len > MAX_FILE_BYTES {
                    continue;
                }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                let mtime_nanos = modified.map_or(0, |d| d.as_nanos());
                let mtime_secs = modified.map_or(0.0, |d| d.as_secs_f64());

                let cached = cache.get(path).filter(|c| c.mtime_nanos == mtime_nanos && c.len == len);
                if let Some(hit) = cached {
                    all.extend(hit.sections.iter().cloned());
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(path) else { continue };
                let sections: Vec<Arc<Section>> =
                    split_markdown(rel, &text, mtime_secs).into_iter().map(Arc::new).collect();
                all.extend(sections.iter().cloned());
                cache.insert(path.clone(), CachedFile { mtime_nanos, len, sections });
            }
            all
        }
    }

    fn is_markdown(path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"))
    }

    fn normalize_prefix(raw: Option<&str>) -> Option<String> {
        let p = raw?.trim().replace('\\', "/");
        let p = p.trim_start_matches("./").trim_start_matches('/').to_lowercase();
        (!p.is_empty()).then_some(p)
    }

    /// Splits text into lowercase alphanumeric tokens.
    fn tokenize(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        for ch in text.chars() {
            if ch.is_alphanumeric() {
                for lc in ch.to_lowercase() {
                    cur.push(lc);
                }
            } else if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    fn count_terms(text: &str) -> (HashMap<String, u32>, usize) {
        let mut map = HashMap::new();
        let mut total = 0usize;
        for tok in tokenize(text) {
            *map.entry(tok).or_insert(0) += 1;
            total += 1;
        }
        (map, total)
    }

    /// Effective term frequency combining body, heading boost, path boost, and prefix fallback for longer terms.
    fn section_matches_term(s: &Section, term: &str) -> f64 {
        let exact_body = *s.body_tf.get(term).unwrap_or(&0) as f64;
        let exact_head = *s.heading_tf.get(term).unwrap_or(&0) as f64;
        let exact_path = *s.path_tf.get(term).unwrap_or(&0) as f64;
        let exact = exact_body + HEADING_BOOST * exact_head + PATH_BOOST * exact_path;
        if exact > 0.0 || term.chars().count() < 3 {
            return exact;
        }
        let pfx_body: u32 = s.body_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
        let pfx_head: u32 = s.heading_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
        let pfx_path: u32 = s.path_tf.iter().filter(|(k, _)| k.starts_with(term)).map(|(_, v)| *v).sum();
        0.5 * (pfx_body as f64 + HEADING_BOOST * pfx_head as f64 + PATH_BOOST * pfx_path as f64)
    }

    /// Parses an ATX markdown heading (`#`..`######` followed by whitespace), returning `(level, text)`.
    fn parse_heading(line: &str) -> Option<(usize, String)> {
        let trimmed = line.trim_start();
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if hashes == 0 || hashes > 6 {
            return None;
        }
        let rest = &trimmed[hashes..];
        if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
            return None;
        }
        let title = rest.trim().trim_end_matches('#').trim();
        if title.is_empty() {
            return None;
        }
        Some((hashes, title.to_string()))
    }

    /// Splits a markdown file into heading sections while ignoring `#` comments inside fenced code blocks.
    fn split_markdown(rel_path: &str, text: &str, mtime: f64) -> Vec<Section> {
        let lines: Vec<&str> = text.lines().collect();
        if lines.is_empty() {
            return vec![];
        }

        let (path_tf, _) = count_terms(rel_path);
        let mut out = Vec::new();
        let mut heading_stack: Vec<(usize, String)> = Vec::new();
        let mut cur_heading = String::new();
        let mut cur_start = 1usize;
        let mut cur_lines: Vec<String> = Vec::new();
        let mut fence: Option<u8> = None;

        let flush = |out: &mut Vec<Section>, heading: &str, start: usize, end: usize, sec_lines: &[String]| {
            let body = sec_lines.join("\n");
            if heading.is_empty() && body.trim().is_empty() {
                return;
            }
            let (body_tf, body_len) = count_terms(&body);
            let (heading_tf, head_len) = count_terms(heading);
            if body_len == 0 && head_len == 0 {
                return;
            }
            let doc_len = (body_len as f64 + HEADING_BOOST * head_len as f64).max(1.0);
            out.push(Section {
                path: rel_path.to_string(),
                heading: heading.to_string(),
                start_line: start,
                end_line: end.max(start),
                mtime,
                lines: sec_lines.to_vec(),
                body_tf,
                heading_tf,
                path_tf: path_tf.clone(),
                doc_len,
                body_lower: body.to_lowercase(),
                heading_lower: heading.to_lowercase(),
            });
        };

        for (idx, &raw) in lines.iter().enumerate() {
            let line_no = idx + 1;
            let trimmed = raw.trim_start();
            if let Some(f) = fence {
                if trimmed.bytes().take_while(|&b| b == f).count() >= 3
                    && trimmed.trim_matches(f as char).trim().is_empty()
                {
                    fence = None;
                }
                cur_lines.push(raw.to_string());
                continue;
            }
            if trimmed.starts_with("```") {
                fence = Some(b'`');
                cur_lines.push(raw.to_string());
                continue;
            }
            if trimmed.starts_with("~~~") {
                fence = Some(b'~');
                cur_lines.push(raw.to_string());
                continue;
            }

            if let Some((level, title)) = parse_heading(raw) {
                if !cur_lines.is_empty() {
                    flush(&mut out, &cur_heading, cur_start, line_no.saturating_sub(1), &cur_lines);
                    cur_lines.clear();
                }
                while heading_stack.last().is_some_and(|(lvl, _)| *lvl >= level) {
                    heading_stack.pop();
                }
                heading_stack.push((level, title));
                cur_heading = heading_stack.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" > ");
                cur_start = line_no;
                cur_lines.push(raw.to_string());
            } else {
                cur_lines.push(raw.to_string());
            }
        }

        if !cur_lines.is_empty() {
            flush(&mut out, &cur_heading, cur_start, lines.len(), &cur_lines);
        }
        out
    }

    /// Builds a compact snippet centered around the best-matching line in the section.
    fn make_snippet(lines: &[String], terms: &[String]) -> String {
        let body_start =
            if lines.first().is_some_and(|l| parse_heading(l).is_some()) && lines.len() > 1 { 1 } else { 0 };
        let mut best_idx = body_start;
        let mut best_hits = 0usize;
        for (i, line) in lines.iter().enumerate().skip(body_start) {
            if line.trim().is_empty() {
                continue;
            }
            let low = line.to_lowercase();
            let hits = terms.iter().filter(|t| low.contains(t.as_str())).count();
            if hits > best_hits {
                best_hits = hits;
                best_idx = i;
            }
        }
        if best_hits == 0 {
            // Fall back to the first non-empty body line (or the heading line if the section has no body).
            best_idx = (body_start..lines.len()).find(|&i| !lines[i].trim().is_empty()).unwrap_or(0);
        }

        let mut chosen = Vec::new();
        let mut chars_used = 0usize;
        let start = best_idx.saturating_sub(1).max(body_start);
        for line in &lines[start..] {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if !chosen.is_empty() && chars_used + t.chars().count() + 1 > SNIPPET_CHARS {
                break;
            }
            chosen.push(t);
            chars_used += t.chars().count() + 1;
            if chars_used >= SNIPPET_CHARS {
                break;
            }
        }
        if chosen.is_empty()
            && let Some(first) = lines.first()
        {
            chosen.push(first.trim());
        }
        let joined = chosen.join(" | ");
        let count = joined.chars().count();
        if count <= SNIPPET_CHARS {
            joined
        } else {
            let cut: String = joined.chars().take(SNIPPET_CHARS.saturating_sub(3)).collect();
            format!("{}...", cut.trim_end())
        }
    }

    #[cfg(test)]
    mod tests {
        use std::fs::FileTimes;
        use std::time::{Duration, SystemTime};

        use super::*;

        fn temp_dir(name: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!("seimei-mem-{name}-{}", crate::util::uuid4()));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[test]
        fn splits_headings_ignores_code_fences_and_tracks_line_ranges() {
            let md = "\
Intro line
# Server
Main server info
```bash
# not a heading
echo ok
```
## Backups
Nightly borg backup runs at 03:00.
### Offsite
Synced to object storage.
";
            let secs = split_markdown("infra.md", md, 1000.0);
            assert_eq!(secs.len(), 4);
            assert_eq!((secs[0].heading.as_str(), secs[0].start_line, secs[0].end_line), ("", 1, 1));
            assert_eq!((secs[1].heading.as_str(), secs[1].start_line, secs[1].end_line), ("Server", 2, 7));
            assert_eq!((secs[2].heading.as_str(), secs[2].start_line, secs[2].end_line), ("Server > Backups", 8, 9));
            assert_eq!(
                (secs[3].heading.as_str(), secs[3].start_line, secs[3].end_line),
                ("Server > Backups > Offsite", 10, 11)
            );
        }

        #[test]
        fn ranks_heading_matches_above_body_and_breaks_ties_by_recency() {
            let dir = temp_dir("rank");
            let mem = dir.join("memory");
            std::fs::create_dir_all(mem.join("projects")).unwrap();

            let body_only = mem.join("projects/body.md");
            std::fs::write(&body_only, "# Misc\nMentions deployment once in the body.\n").unwrap();

            let heading_hit = mem.join("projects/heading.md");
            std::fs::write(&heading_hit, "# Deployment Guide\nSteps for release.\n").unwrap();

            // Two identical docs with different mtimes: newer file should win the tiebreaker.
            let older = mem.join("old.md");
            let newer = mem.join("new.md");
            std::fs::write(&older, "# Alerts\nPager rotation checklist.\n").unwrap();
            std::fs::write(&newer, "# Alerts\nPager rotation checklist.\n").unwrap();
            let old_t = SystemTime::now() - Duration::from_secs(86400 * 60);
            std::fs::OpenOptions::new()
                .write(true)
                .open(&older)
                .unwrap()
                .set_times(FileTimes::new().set_modified(old_t))
                .unwrap();

            let notes = dir.join("notes.md");
            std::fs::write(&notes, "# Ongoing\nRemember to test deployment rollback.\n").unwrap();

            let idx = MemoryIndex::new(mem, notes);

            let hits = idx.search("deployment", None, None, &[]);
            assert!(hits.len() >= 2, "{hits:?}");
            assert_eq!(hits[0].path, "projects/heading.md");
            assert_eq!(hits[0].heading, "Deployment Guide");
            assert!(hits.iter().any(|h| h.path == "notes.md"), "{hits:?}");

            // path_prefix filters strictly by normalized relative path.
            let notes_only = idx.search("deployment", None, Some("notes"), &[]);
            assert_eq!(notes_only.len(), 1);
            assert_eq!(notes_only[0].path, "notes.md");

            let proj_only = idx.search("deployment", None, Some("projects/"), &[]);
            assert!(proj_only.iter().all(|h| h.path.starts_with("projects/")), "{proj_only:?}");

            // Recency tiebreaker puts newer identical section first.
            let tie = idx.search("pager rotation", None, None, &[]);
            assert_eq!(tie.len(), 2);
            assert_eq!(tie[0].path, "new.md");
            assert_eq!(tie[1].path, "old.md");
            assert!(tie[0].score > tie[1].score);

            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn enforces_limit_bounds_cache_invalidation_and_denied_paths() {
            let dir = temp_dir("bounds");
            let mem = dir.join("memory");
            let secret = mem.join("private");
            std::fs::create_dir_all(&secret).unwrap();

            let mut big = String::new();
            for i in 1..=30 {
                big.push_str(&format!("# Topic {i}\nShared needle term entry {i}.\n\n"));
            }
            let target = mem.join("many.md");
            std::fs::write(&target, &big).unwrap();
            std::fs::write(secret.join("keys.md"), "# Keys\nShared needle secret token.\n").unwrap();

            let idx = MemoryIndex::new(mem.clone(), dir.join("notes.md"));
            let denied = vec![format!("{}/", secret.display())];

            assert_eq!(idx.search("needle", None, None, &denied).len(), DEFAULT_LIMIT);
            assert_eq!(idx.search("needle", Some(50), None, &denied).len(), MAX_LIMIT);
            assert_eq!(idx.search("needle", Some(0), None, &denied).len(), 1);
            assert!(idx.search("secret token", None, None, &denied).is_empty());

            // Modifying a file invalidates its cache entry on the next search.
            std::fs::write(&target, "# Updated\nBrand new xylophone keyword.\n").unwrap();
            let updated = idx.search("xylophone", None, None, &denied);
            assert_eq!(updated.len(), 1);
            assert_eq!(updated[0].heading, "Updated");
            assert_eq!(updated[0].start_line, 1);

            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
