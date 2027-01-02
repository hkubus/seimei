//! The dispatcher's own tools, served in-process as the `seimei` MCP server: the harness sends each JSON-RPC message as an `mcp_message` control request.
//! data/tools.json is the server the harness sees (initialize and tools/list, the descriptions being prompt text).

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

use seimei_proto::Permission;
use serde_json::{Value, json};

use crate::adopt::{Adopter, Wish};
use crate::archive::ENDED;
use crate::artifacts::Artifacts;
use crate::cost::Cost;
use crate::events::EventLog;
use crate::files::{Files, MAX_BYTES};
use crate::metrics::WorkerEvents;
use crate::paths::home;
use crate::push::Push;
use crate::sessions;
use crate::tasks::Board;
use crate::threads::{CreateThread, MAX_WORKER_BUDGET};
use crate::transcripts::project_of;
use crate::uploads::Uploads;
use crate::usage::Usage;
use crate::util::{as_text, chars, flag, now, truthy};
use crate::watches::{self, DEFAULT_HOURS, NOTE_TRIGGERS, NewRule, TRIGGERS, WAKES, Watches, mins};
use crate::workers::harness::transcript;
use crate::workers::{ACTIVE, EFFORTS, MODELS, Pool, Summon, Worker, slug};

/// data/tools.json: the dispatcher's server, "shikigami" (ask, board, show_image, send_file, show_artifact, after_reboot, message_peer, broadcast_channel), and "session" (`seimei mcp`).
pub(crate) static SERVER: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../data/tools.json")).expect("tools.json"));

/// More running shikigami than this need the user's OK when no thread budget applies.
pub(crate) const MAX_RUNNING: usize = 5;
/// Global daemon ceiling across Main and all project threads before asking the user.
pub(crate) const GLOBAL_WORKER_CAP: usize = MAX_WORKER_BUDGET as usize;
/// A peek's text, at most: it lands in the dispatcher's context and stays there until a compaction.
const PEEK_MAX: usize = 4000;
/// A full peek's last message, at most: a whole report, still bounded.
pub const PEEK_FULL_MAX: usize = 12_000;
/// Soft warning threshold for `summon` task briefs; longer briefs raise resume rate and turn count.
const BRIEF_SOFT_MAX: usize = 4_500;
/// Context size above which switching a worker to a new board task emits a freshness rotation notice.
const FRESHNESS_CTX_THRESHOLD: i64 = 200_000;
/// Maximum characters kept for a handoff_from worker's final summary.
pub const HANDOFF_SUMMARY_MAX: usize = 1500;
/// Maximum unique edited/written file paths included in a handoff_from block.
pub const HANDOFF_FILES_MAX: usize = 20;
/// Required summon fields: sizing choices live in the tool schema.
const SUMMON_PICKS: [&str; 4] = ["cwd", "model", "effort", "context"];

fn is_upstream_not_found(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 400 {
        return false;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.contains("NOT_FOUND") && upper.contains("404")
}

pub(crate) fn safe_worker_log(state: &Path, key: &str) -> Option<std::path::PathBuf> {
    let id = key.trim();
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let path = state.join("workers").join(format!("{id}.jsonl"));
    path.is_file().then_some(path)
}

fn is_edit_tool(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "edit"
            | "write"
            | "write_file"
            | "edit_file"
            | "multiedit"
            | "notebookedit"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "write_to_file"
            | "create_file"
            | "apply_patch"
            | "patch"
    )
}

/// Parses a worker `.jsonl` log for deduplicated file paths touched by edit/write tools, capped at `limit`.
/// Returns `(kept_paths, overflow_count)`.
pub fn edited_files_from_log(path: &Path, limit: usize) -> (Vec<String>, usize) {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else { return (vec![], 0) };
    let mut reader = BufReader::with_capacity(32 * 1024, file);
    let mut line = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut kept = vec![];
    let mut overflow = 0usize;
    loop {
        line.clear();
        let Ok(n) = reader.read_until(b'\n', &mut line) else { break };
        if n == 0 {
            break;
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() || !crate::util::has_bytes(trimmed, b"\"tool\"") {
            continue;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(trimmed) else { continue };
        if ev["type"] != "tool" {
            continue;
        }
        let name = ev["name"].as_str().unwrap_or("");
        if !is_edit_tool(name) {
            continue;
        }
        let summary = ev["summary"].as_str().unwrap_or("").trim();
        if summary.is_empty() || !seen.insert(summary.to_string()) {
            continue;
        }
        if kept.len() < limit {
            kept.push(summary.to_string());
        } else {
            overflow += 1;
        }
    }
    (kept, overflow)
}

/// Builds a compact `## Handoff from <name> (<id>)` prefix from a prior worker's summary and edited file list.
pub fn format_handoff(name: &str, id: &str, summary: Option<&str>, files: &[String], extra_files: usize) -> String {
    let mut out = format!("## Handoff from {name} ({id})\nFinal summary:\n");
    match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() > HANDOFF_SUMMARY_MAX => {
            out.push_str(&format!("{}...", chars(s, HANDOFF_SUMMARY_MAX).trim_end()));
        }
        Some(s) => out.push_str(s),
        None => out.push_str("(no summary recorded)"),
    }
    if !files.is_empty() {
        out.push_str("\n\nFiles edited/written:\n");
        for f in files {
            out.push_str(&format!("- {f}\n"));
        }
        if extra_files > 0 {
            out.push_str(&format!("- (+{extra_files} more)\n"));
        }
    }
    out.trim_end().to_string()
}

fn format_peek_event(ev: &Value) -> Option<String> {
    let t = |k: &str, n| chars(ev[k].as_str().unwrap_or(""), n);
    match ev["type"].as_str().unwrap_or("") {
        kind @ ("user" | "assistant") => Some(format!("[{kind}] {}", t("text", 1500))),
        "tool" => {
            Some(format!("[tool] {}: {}", ev["name"].as_str().unwrap_or(""), ev["summary"].as_str().unwrap_or("")))
        }
        "tool_result" if ev["error"] == true => Some(format!("[tool error] {}", t("text", 300))),
        _ => None,
    }
}

/// Scans a worker `.jsonl` log backwards from EOF for the last full assistant message.
/// Skips short upstream `NOT_FOUND` 404 stubs when an earlier assistant message exists in the local log.
pub fn peek_log_last_assistant(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let mut fallback_err: Option<String> = None;
    let mut found: Option<String> = None;
    let _ = crate::events::visit_lines_rev(&mut file, 0, len, |line| {
        if !crate::util::has_bytes(line, b"\"assistant\"") {
            return true;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
        if ev["type"] != "assistant" {
            return true;
        }
        let text = as_text(&ev["text"]);
        if text.trim().is_empty() {
            return true;
        }
        if is_upstream_not_found(&text) {
            if fallback_err.is_none() {
                fallback_err = Some(text);
            }
            return true;
        }
        found = Some(text);
        false
    });
    found.or(fallback_err)
}

/// Reads up to `count` recent events directly from a worker `.jsonl` log, formatted oldest first.
pub fn peek_log_recent(path: &Path, count: usize) -> Vec<String> {
    if count == 0 {
        return vec![];
    }
    let Ok(mut file) = std::fs::File::open(path) else { return vec![] };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return vec![] };
    if len == 0 {
        return vec![];
    }
    let mut raw = vec![];
    let _ = crate::events::visit_lines_rev(&mut file, 0, len, |line| {
        if let Ok(ev) = serde_json::from_slice::<Value>(line) {
            raw.push(ev);
            if raw.len() >= count {
                return false;
            }
        }
        true
    });
    raw.reverse();
    raw.iter().filter_map(format_peek_event).collect()
}

fn effort_guide(quick: Option<&str>) -> String {
    let lookups = match quick {
        Some(q) if !q.is_empty() => format!("low (or the {q} model) for lookups"),
        _ => "low for lookups".into(),
    };
    format!(
        "reasoning effort, picked per task: {lookups}; medium for mockups, CSS and config; high for research, kernels \
         and risky or delicate work; xhigh or max only for escalations or tasks seimei judges very important, never \
         for long iterative work"
    )
}

pub struct Tools {
    pub events: Arc<EventLog>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub board: Arc<Mutex<Board>>,
    pub usage: Arc<Usage>,
    pub cost: Arc<Cost>,
    pub push: Arc<Push>,
    pub pool: Arc<Pool>,
    pub worker_events: Arc<WorkerEvents>,
    pub adopter: Arc<Adopter>,
    pub watches: Arc<Watches>,
    /// The dispatcher's harness has no question cards of its own: the ask tool stands in.
    pub ask: bool,
    /// The direct voice calls that are on, for end_call.
    pub line: Arc<crate::voice::Line>,
    /// The secrets the user gave on a card, for the secret tool.
    pub secrets: Arc<crate::secrets::Secrets>,
    /// Fast local markdown memory index for `memory_search`.
    pub memory: Arc<crate::memory::MemoryIndex>,
}

pub fn text(t: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": error})
}

/// One JSON-RPC message to an in-process MCP server (`spec`: its initialize and tools); None for a notification.
pub async fn serve<F, Fut>(spec: &Value, message: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let id = message.get("id").cloned()?;
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let mut r = spec["initialize"].clone();
            if let Some(v) = message["params"]["protocolVersion"].as_str() {
                r["protocolVersion"] = json!(v);
            }
            r
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": spec["tools"]}),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or("").to_string();
            call(name, message["params"]["arguments"].clone()).await
        }
        _ => {
            let error = json!({"code": -32601, "message": "Method not found"});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// An argument as text: strings as they are, other values as JSON, missing as "".
fn arg(a: &Value, k: &str) -> String {
    as_text(&a[k])
}

/// Why a summon call cannot go ahead (a pick missing or not one of the choices), or "".
pub fn summon_problem(a: &Value) -> String {
    summon_problem_for(a, None)
}

/// Why a summon call cannot go ahead, with `agent_models` when the target ACP agent defines its own model choices.
fn summon_problem_for(a: &Value, agent_models: Option<&[String]>) -> String {
    let plan = crate::plan::get();
    let given = |k: &str| match &a[k] {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    };
    let picks: &[&str] = if agent_models.is_some() { &["cwd", "model"] } else { &SUMMON_PICKS };
    let missing: Vec<&str> = picks.iter().copied().filter(|k| !given(k)).collect();
    if !missing.is_empty() {
        let each = if missing.len() == 1 { "it" } else { "each" };
        let models = match agent_models {
            Some(ms) => ms.join(", "),
            None => plan.model_guide(),
        };
        let effort = effort_guide(agent_models.is_none().then_some(plan.quick.as_str()));
        return format!(
            "summon needs {}: pick {each} for this task, there are no defaults. cwd: the project folder (~ only for \
             home tasks). model: {models}. effort: {effort}. context: {}.",
            missing.join(", "),
            plan.context_guide()
        );
    }
    let contexts = plan.contexts();
    if let Some(ms) = agent_models {
        if !a["model"].as_str().is_some_and(|v| ms.iter().any(|m| m == v)) {
            let shown = match &a["model"] {
                Value::String(s) => format!("'{s}'"),
                v => v.to_string(),
            };
            return format!("summon: model must be one of {}, not {shown}.", ms.join(", "));
        }
        if given("effort") && !a["effort"].as_str().is_some_and(|v| EFFORTS.contains(&v)) {
            return format!("summon: effort must be one of {}.", EFFORTS.join(", "));
        }
        if given("context") && !a["context"].as_str().is_some_and(|v| contexts.contains(&v)) {
            return format!("summon: context must be one of {}.", contexts.join(", "));
        }
        return String::new();
    }
    for (k, choices) in [("model", &MODELS[..]), ("effort", &EFFORTS[..]), ("context", &contexts[..])] {
        if !a[k].as_str().is_some_and(|v| choices.contains(&v)) {
            let shown = match &a[k] {
                Value::String(s) => format!("'{s}'"),
                v => v.to_string(),
            };
            return format!("summon: {k} must be one of {}, not {shown}.", choices.join(", "));
        }
    }
    String::new()
}

/// show_image and send_file for whoever calls them: the result for the caller, or an error result.
/// `from` goes into the event: a shikigami's or session's picture names it and stays in the chat lane, so it never moves the dispatcher's turn.
pub fn share(
    events: &EventLog,
    files: &Files,
    uploads: &Uploads,
    denied: &[String],
    tool: &str,
    a: &Value,
    from: Value,
) -> Value {
    share_with(|ev| events.add(ev).map(|_| ()), files, uploads, denied, tool, a, from)
}

fn share_with(
    emit: impl FnOnce(Value) -> Result<(), String>,
    files: &Files,
    uploads: &Uploads,
    denied: &[String],
    tool: &str,
    a: &Value,
    from: Value,
) -> Value {
    let caption = chars(&arg(a, "caption"), 300);
    let expanded = std::path::PathBuf::from(crate::paths::expand(&arg(a, "path")));
    if crate::permissions::path_denied(&expanded, denied) {
        return text("Refused: that path is denied.", true);
    }
    let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
    if crate::permissions::path_denied(&canon, denied) {
        return text("Refused: that path is denied.", true);
    }
    let path = canon.as_path();
    let mut ev = match tool {
        "show_image" => {
            if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES as u64) {
                return text("That image is larger than 20 MB.", true);
            }
            match std::fs::read(path).map_err(|e| e.to_string()).and_then(|data| files.save(&data)) {
                Ok((file, _)) => json!({"type": "image", "file": file, "caption": caption}),
                Err(e) => return text(&format!("Could not show it: {e}"), true),
            }
        }
        _ => match uploads.add(path, None) {
            // "file", not "id": the event log numbers every event with its own id.
            Ok(info) => json!({"type": "file", "file": info["id"], "name": info["name"], "size": info["size"],
                "kind": info["kind"], "caption": caption}),
            Err(e) => return text(&format!("Could not send it: {e}"), true),
        },
    };
    for (k, v) in from.as_object().into_iter().flatten() {
        ev[k] = v.clone();
    }
    let said = if tool == "show_image" {
        "Shown to the user.".into()
    } else {
        format!("Sent {} to the user.", as_text(&ev["name"]))
    };
    // The user saw it only if the event persisted and fanned out: a failed append says so instead of claiming success.
    match emit(ev) {
        Ok(()) => text(&said, false),
        Err(e) => text(&format!("Could not show it: the event log is not writable ({e})"), true),
    }
}

/// show_artifact for whoever calls it: validates kind, size, UTF-8, and denied paths, stores mode 0600, and emits an artifact event.
pub fn share_artifact(events: &EventLog, artifacts: &Artifacts, denied: &[String], a: &Value, from: Value) -> Value {
    share_artifact_with(|ev| events.add(ev).map(|_| ()), artifacts, denied, a, from)
}

fn share_artifact_with(
    emit: impl FnOnce(Value) -> Result<(), String>,
    artifacts: &Artifacts,
    denied: &[String],
    a: &Value,
    from: Value,
) -> Value {
    let title = chars(arg(a, "title").trim(), 200);
    if title.is_empty() {
        return text("show_artifact needs a title.", true);
    }
    let kind_raw = arg(a, "kind");
    let Some(kind) = Artifacts::valid_kind(&kind_raw) else {
        return text("show_artifact: kind must be 'html' or 'svg'.", true);
    };
    let content = a.get("content").and_then(Value::as_str);
    let raw_path = arg(a, "path");
    let has_content = content.is_some_and(|s| !s.is_empty());
    let has_path = !raw_path.trim().is_empty();
    if has_content && has_path {
        return text("show_artifact: pass either content or path, not both.", true);
    }
    if !has_content && !has_path {
        return text("show_artifact: pass either content or path.", true);
    }
    let saved = if let Some(body) = content.filter(|s| !s.is_empty()) {
        artifacts.save(kind, body.as_bytes())
    } else {
        let expanded = std::path::PathBuf::from(crate::paths::expand(raw_path.trim()));
        if !expanded.is_absolute() {
            return text("Refused: path must be absolute.", true);
        }
        if crate::permissions::path_denied(&expanded, denied) {
            return text("Refused: that path is denied.", true);
        }
        let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if crate::permissions::path_denied(&canon, denied) {
            return text("Refused: that path is denied.", true);
        }
        artifacts.save_file(kind, &canon)
    };
    let (aid, kind, size) = match saved {
        Ok(res) => res,
        Err(e) => return text(&format!("Could not show artifact: {e}"), true),
    };
    // "artifact", not "id": the event log numbers every event with its own id.
    let mut ev = json!({
        "type": "artifact",
        "artifact": aid,
        "title": title,
        "kind": kind,
        "size": size,
        "url": format!("/api/artifacts/{aid}"),
    });
    for (k, v) in from.as_object().into_iter().flatten() {
        ev[k] = v.clone();
    }
    match emit(ev) {
        Ok(()) => text(&format!("Shown artifact \"{title}\" to the user."), false),
        Err(e) => text(&format!("Could not show the artifact: the event log is not writable ({e})"), true),
    }
}

/// head, then as many of the newest lines as fit in PEEK_MAX, saying where the rest is when some are left out.
pub fn capped(head: &str, lines: &[String], full: &str) -> String {
    let len = |s: &str| s.chars().count();
    let (mut out, mut size, mut cut) = (vec![], len(head), false);
    for ln in lines.iter().rev() {
        if size + len(ln) + 1 > PEEK_MAX {
            cut = true;
            let room = PEEK_MAX as i64 - size as i64 - 5;
            if out.is_empty() && room > 200 {
                let tail: String = ln.chars().skip(len(ln).saturating_sub(room as usize)).collect();
                out.push(format!("... {tail}"));
            }
            break;
        }
        out.push(ln.clone());
        size += len(ln) + 1;
    }
    let mut all = vec![head.to_string()];
    if cut {
        all.push(format!("[... older lines left out; all of it is in {full}]"));
    }
    all.extend(out.into_iter().rev());
    all.join("\n")
}

/// head, then a shikigami's last message whole up to PEEK_FULL_MAX, saying where the rest is when it is longer.
pub fn whole(head: &str, last: Option<&str>, full: &str) -> String {
    let Some(last) = last else { return format!("{head}\nIt has sent no message yet.") };
    let n = last.chars().count();
    let mut out = format!("{head}\nIts last message, in full:\n{}", chars(last, PEEK_FULL_MAX));
    if n > PEEK_FULL_MAX {
        out += &format!("\n[... {} more characters left out; all of it is in {full}]", n - PEEK_FULL_MAX);
    }
    out
}

/// "12 min ago", "3 h ago", "2 d ago".
fn since(t: f64) -> String {
    let s = (now() - t) as i64;
    if s < 3600 {
        format!("{} min ago", s.div_euclid(60))
    } else if s < 86400 {
        format!("{} h ago", s / 3600)
    } else {
        format!("{} d ago", s / 86400)
    }
}

/// The checkout a folder belongs to (a git worktree counts as its own), else the folder itself.
fn repo_of(path: &str) -> String {
    let out = std::process::Command::new("git").args(["-C", path, "rev-parse", "--show-toplevel"]).output();
    match out {
        Ok(o) if o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty() => {
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        }
        _ => path.into(),
    }
}

/// A heads-up when someone else already works in the new worker's checkout: an active shikigami there, or a busy session of the user's in that project.
/// Home is no checkout, so a worker in ~ gets none.
fn writers(pool: &Pool, w: &Worker) -> Option<String> {
    let home = home().display().to_string();
    let cwd = w.rec().cwd;
    if cwd == home {
        return None;
    }
    let root = repo_of(&cwd);
    let mut busy: Vec<String> = (pool.all().iter())
        .filter(|x| x.id != w.id)
        .map(|x| x.rec())
        .filter(|x| {
            let xc = x.cwd.as_str();
            ACTIVE.contains(&x.state.as_str()) && xc != home && (xc == cwd || repo_of(xc) == root)
        })
        .map(|x| format!("{} (shikigami, {})", x.name, x.state))
        .collect();
    let project = project_of(&format!("{root}/x"));
    busy.extend(
        pool.user_sessions()
            .iter()
            .filter(|s| {
                let sc = s["cwd"].as_str().unwrap_or("");
                let same = project.is_some() && s["project"].as_str() == project.as_deref();
                s["status"] == "busy" && (sc == root || sc.starts_with(&format!("{root}/")) || same)
            })
            .map(|s| format!("{} (the user's session, busy)", s["name"].as_str().unwrap_or(""))),
    );
    if busy.is_empty() {
        return None;
    }
    let short = root.replacen(&home, "~", 1);
    let base = Path::new(&root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Some(format!(
        "Heads-up: {} also {} in {short}. Two writers in one checkout can overwrite each other's changes. If both edit \
         files there, stop this one and summon it again with a worktree (a branch name, like {base}-{}): it then \
         works in a checkout of its own.",
        busy.join(", "),
        if busy.len() == 1 { "works" } else { "work" },
        w.name()
    ))
}

/// Freshness notice emitted on `message` when switching tasks on a stale worker or past 3 compactions.
fn freshness_notice(name: &str, id: &str, switching_task: bool, ctx_used: i64, compactions: u64) -> Option<String> {
    let ctx_k = ctx_used / 1000;
    if switching_task && (ctx_used > FRESHNESS_CTX_THRESHOLD || compactions >= 1) {
        Some(format!(
            "Freshness notice: {name} ({id}) is switching tasks at {ctx_k}k context ({compactions} compaction(s)); \
             rotate to a fresh shikigami via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else if compactions >= 3 {
        Some(format!(
            "Freshness notice: {name} ({id}) has {compactions} compactions ({ctx_k}k context); quality degrades past \
             3 compactions - rotate via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else {
        None
    }
}

/// The first letter upper case, the rest as it is.
fn upper_first(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|c| c.to_uppercase().chain(it).collect()).unwrap_or_default()
}

/// The shikigami MCP server spec for one worker: `message_peer` is listed when it has allowed peers or channels,
/// `broadcast_channel` only when it has channels, and the swarm tools only when it belongs to a swarm.
/// A swarm member never gets the user-direct tools (ask, show_image, send_file, show_artifact): it talks to the coordinator on the swarm board instead.
pub fn shikigami_spec(has_peers: bool, has_channels: bool, in_swarm: bool) -> Value {
    let mut spec = SERVER["shikigami"].clone();
    if let Some(tools) = spec["tools"].as_array_mut() {
        if !has_peers && !has_channels {
            tools.retain(|t| t["name"] != "message_peer");
        }
        if !has_channels {
            tools.retain(|t| t["name"] != "broadcast_channel");
        }
        if !in_swarm {
            tools.retain(|t| t["name"] != "swarm_post" && t["name"] != "swarm_read");
        } else {
            tools.retain(|t| !matches!(t["name"].as_str(), Some("ask" | "show_image" | "send_file" | "show_artifact")));
        }
    }
    spec
}

/// Parses optional `channels` (array) and/or `channel` (single string shorthand) tool arguments.
fn parse_channels_arg(a: &Value) -> Result<Option<Vec<String>>, String> {
    let mut provided = false;
    let mut out = vec![];
    match a.get("channels") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            provided = true;
            for item in items {
                let s = as_text(item);
                if !s.trim().is_empty() {
                    out.push(s);
                }
            }
        }
        Some(_) => return Err("channels must be a list of channel names.".into()),
    }
    match a.get("channel") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            provided = true;
            if !s.trim().is_empty() {
                out.push(s.clone());
            }
        }
        Some(_) => return Err("channel must be a channel name string.".into()),
    }
    Ok(provided.then_some(out))
}

/// Parses optional `max_channel_messages` within `[1, HARD_MAX_CHANNEL_MESSAGES]`.
fn parse_max_channel_messages(a: &Value) -> Result<Option<u32>, String> {
    match a.get("max_channel_messages") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
            let cap = crate::workers::HARD_MAX_CHANNEL_MESSAGES;
            parsed
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| (1..=cap).contains(&n))
                .map(Some)
                .ok_or_else(|| format!("max_channel_messages must be an integer between 1 and {cap}."))
        }
    }
}

/// The summon tool as listed: tools.json's with the plan's models and contexts, plus a tools option when plugins can be granted and a harness option when config has ACP agents.
pub fn summon_spec(groups: &[String], agents: &[String]) -> Value {
    let map: std::collections::BTreeMap<String, crate::workers::Agent> =
        agents.iter().map(|a| (a.clone(), crate::workers::Agent::default())).collect();
    summon_spec_with(groups, &map, None)
}

fn summon_spec_with(
    groups: &[String],
    agents: &std::collections::BTreeMap<String, crate::workers::Agent>,
    default_harness: Option<&str>,
) -> Value {
    let mut t = (SERVER["tools"].as_array().into_iter().flatten()).find(|t| t["name"] == "summon").cloned().unwrap();
    let props = &mut t["inputSchema"]["properties"];
    let plan = crate::plan::get();
    let mut model_choices: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
    let mut model_notes: Vec<String> = vec![];
    for (name, a) in agents {
        if !a.models.is_empty() {
            for m in &a.models {
                if !model_choices.contains(m) {
                    model_choices.push(m.clone());
                }
            }
            model_notes.push(format!("acp:{name}: {}", a.models.join(", ")));
        }
    }
    let default_agent = default_harness.and_then(|h| h.strip_prefix("acp:")).and_then(|n| agents.get(n));
    let drop_effort_context = default_agent.is_some_and(|a| !a.models.is_empty());
    let is_agy_default = default_agent.is_some_and(|a| crate::agy::is_binary(Path::new(&a.command)));
    if drop_effort_context {
        props["model"]["enum"] = json!(model_choices);
        let guide = if is_agy_default {
            "model for this task: high for ML/kernel/forensics/adversarial gates, medium for routine \
             fixes/docs/config/scouts, low for quick lookups; never xhigh on visual or iterative work"
        } else {
            "model for this task"
        };
        props["model"]["description"] = json!(format!("{guide} ({})", model_notes.join("; ")));
    } else if !model_notes.is_empty() {
        props["model"]["enum"] = json!(model_choices);
        props["model"]["description"] = json!(format!("{}; {}", plan.model_guide(), model_notes.join("; ")));
    } else {
        props["model"]["description"] = json!(plan.model_guide());
    }
    props["effort"]["description"] = json!(effort_guide((!drop_effort_context).then_some(plan.quick.as_str())));
    props["context"]["enum"] = json!(plan.contexts());
    props["context"]["description"] = json!(plan.context_guide());
    if drop_effort_context {
        if let Some(sub) = props["subagent_model"].as_object_mut() {
            sub.remove("default");
            sub.remove("enum");
            sub.insert(
                "description".into(),
                json!("optional subagent model override; omit on ACP agents so subagents inherit the harness model"),
            );
        }
    } else {
        props["subagent_model"]["default"] = json!(plan.quick);
    }
    if !groups.is_empty() {
        props["tools"] = json!({"type": "array", "items": {"type": "string", "enum": groups},
                "description": "plugin tool groups to grant it, with the same cards and rules as yours (their \
                                prompt sections come along); default none. Grant only what the task needs."});
    }
    if !agents.is_empty() {
        let def_kind = crate::workers::harness::KIND;
        let def_name = crate::workers::harness::NAME;
        let harness: Vec<String> =
            std::iter::once(def_kind.into()).chain(agents.keys().map(|a| format!("acp:{a}"))).collect();
        let desc = match default_harness {
            Some(def) => format!(
                "what it runs on: {def} (the default) or another configured harness ({}). An agent with models in \
                 config uses the model you pick; one without picks its own.",
                harness.join(", ")
            ),
            None => format!(
                "what it runs on: {def_kind} ({def_name}, the default) or another configured harness. An agent with \
                 models in config uses the model you pick; otherwise it keeps its own model, and effort and context \
                 are ignored. Terminal resume and hand-off work only on harnesses that support them ({def_name} and \
                 Antigravity CLI). Only when the user asks for that agent."
            ),
        };
        props["harness"] = json!({"type": "string", "enum": harness, "description": desc});
    }
    if agents.values().any(|a| a.account_command.is_some()) {
        props["account"] = json!({"type": "string",
            "description": "login account for an agent whose config sets account_command: auto (the least-used \
                           pool account) or an enrolled account name; default auto"});
    }
    if drop_effort_context && let Some(req) = t["inputSchema"]["required"].as_array_mut() {
        req.retain(|v| v != "effort" && v != "context");
    }
    t
}

impl Tools {
    /// One JSON-RPC message; None for a notification.
    pub async fn handle(self: Arc<Self>, message: Value) -> Option<Value> {
        self.handle_for(message, None).await
    }

    /// One JSON-RPC message, optionally scoped to a project thread id.
    pub async fn handle_for(self: Arc<Self>, message: Value, thread_id: Option<String>) -> Option<Value> {
        let needs_spec = matches!(message["method"].as_str(), Some("initialize" | "tools/list"));
        let spec = if needs_spec { self.spec_for(thread_id.as_deref()) } else { Value::Null };
        serve(&spec, message, |name, args| {
            let me = self.clone();
            let tid = thread_id.clone();
            async move { me.call_for(&name, &args, tid).await }
        })
        .await
    }

    /// The server as the harness sees it: summon offers plugins and agents, watch includes plugin triggers, and thread callers omit Main-only voice tools.
    fn spec_for(&self, thread_id: Option<&str>) -> Value {
        let mut spec = SERVER.clone();
        if let Some(tools) = spec["tools"].as_array_mut() {
            if !self.ask {
                tools.retain(|t| t["name"] != "ask");
            }
            if thread_id.is_some() {
                tools.retain(|t| {
                    !matches!(t["name"].as_str(), Some("voice_summary" | "end_call" | "mute_call" | "unmute_call"))
                });
            }
        }
        let empty = std::collections::BTreeMap::new();
        let agents = self.pool.agents.get().unwrap_or(&empty);
        let default_harness = self.pool.default_harness();
        let mut tune_models: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
        for a in agents.values() {
            for m in &a.models {
                if !tune_models.contains(m) {
                    tune_models.push(m.clone());
                }
            }
        }
        for t in spec["tools"].as_array_mut().into_iter().flatten() {
            match t["name"].as_str() {
                Some("summon") => *t = summon_spec_with(&self.pool.plugins.names(), agents, default_harness),
                Some("tune") if tune_models.len() > MODELS.len() => {
                    t["inputSchema"]["properties"]["model"]["enum"] = json!(tune_models);
                }
                Some("adopt") => {
                    t["inputSchema"]["properties"]["context"]["enum"] = json!(crate::plan::get().contexts())
                }
                _ => {}
            }
        }
        let extra = self.watches.triggers().split_off(TRIGGERS.len());
        if extra.is_empty() {
            return spec;
        }
        let all = self.watches.triggers();
        for t in spec["tools"].as_array_mut().into_iter().flatten().filter(|t| t["name"] == "watch") {
            let listed: Vec<String> = TRIGGERS.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let more: Vec<String> = all.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let desc = t["description"].as_str().unwrap_or("").replace(&listed.join("; "), &more.join("; "));
            t["description"] = json!(desc);
            t["inputSchema"]["properties"]["trigger"]["enum"] = json!(all.iter().map(|(k, _)| *k).collect::<Vec<_>>());
            if extra.iter().any(|(k, _)| *k == "queue_wait") {
                let target = &mut t["inputSchema"]["properties"]["target"]["description"];
                *target = json!(format!("{}; minutes for queue_wait", target.as_str().unwrap_or("")));
            }
        }
        spec
    }

    async fn call_for(self: Arc<Self>, name: &str, a: &Value, thread_id: Option<String>) -> Value {
        match name {
            "summon" => self.summon(a, thread_id).await,
            "ask" => self.ask(a, thread_id.as_deref()).await,
            "secret" => match thread_id.as_deref() {
                Some(tid) => {
                    let who = self.pool.thread_name(tid).unwrap_or_else(|| "seimei".into());
                    self.secrets.tool_for(a, &who, Some(tid)).await
                }
                None => self.secrets.tool(a).await,
            },
            "threads" => self.threads(a, thread_id.as_deref()).await,
            "swarm" => self.swarm(a, thread_id).await,
            "message" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let tid = arg(a, "task_id");
                let msg_text = arg(a, "text");
                if flag(&a["rotate"]) {
                    let prev_name = w.name();
                    let prev_id = w.id.clone();
                    return match self
                        .pool
                        .rotate(&w, msg_text, (!tid.is_empty()).then_some(tid), MAX_RUNNING, flag(&a["confirmed"]))
                        .await
                    {
                        Ok(fresh) => {
                            let r = fresh.rec();
                            text(
                                &format!(
                                    "Rotated {} ({}) -> fresh {} ({}) in {} with handoff.",
                                    prev_name, prev_id, r.name, fresh.id, r.cwd
                                ),
                                false,
                            )
                        }
                        Err(e) => text(&format!("Could not rotate {prev_name}: {e}"), true),
                    };
                }
                let prev_task = self.pool.current(&w.id).map(|(id, _)| id);
                let switching_task = !tid.is_empty() && prev_task.as_deref() != Some(tid.as_str());
                // The board moves before the message goes, so the turn it starts follows the new item.
                let mut on = String::new();
                if !tid.is_empty() {
                    match self.board.lock().unwrap().give(&w.id, &w.name(), &tid) {
                        Ok(t) => on = format!(" {} {} runs on it.", t.id, t.title),
                        Err(e) => return text(&format!("Not sent: {e}"), true),
                    }
                }
                let w_stats = w.clone();
                let stats = tokio::task::spawn_blocking(move || w_stats.freshness_stats());
                let asked = w.state() == "asking";
                let owner_thread = w.rec().owner_thread;
                match w.send(&msg_text, None, vec![]).await {
                    Ok(()) => {
                        let (ctx_used, compactions) = stats.await.unwrap_or((0, 0));
                        // A message to a shikigami that asks answers it: its open card settles in its owning thread.
                        if asked {
                            let _ = self.pool.events_for(owner_thread.as_deref()).add(json!({
                                "type": "worker",
                                "event": "settled",
                                "worker": w.id,
                                "name": w.name(),
                                "by": "seimei"
                            }));
                        }
                        let mut said = format!("Sent to {}.{on}", w.name());
                        if let Some(notice) = freshness_notice(&w.name(), &w.id, switching_task, ctx_used, compactions)
                        {
                            said += &format!("\n\n{notice}");
                        }
                        text(&said, false)
                    }
                    Err(e) => {
                        let _ = stats.await;
                        text(&e, true)
                    }
                }
            }
            "stop" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let state = w.state();
                if !crate::workers::stoppable(&state) {
                    return text(&format!("{} is not running ({state}).", w.name()), false);
                }
                w.stop().await;
                text(&format!("Stopping {}.", w.name()), false)
            }
            "adopt" => {
                let contexts = crate::plan::get().contexts();
                if !arg(a, "context").is_empty() && !contexts.contains(&arg(a, "context").as_str()) {
                    return text(&format!("Adopting failed: context is one of {}", contexts.join(", ")), true);
                }
                let when = Some(arg(a, "when")).filter(|w| !w.is_empty()).unwrap_or_else(|| "idle".into());
                let mut project = arg(a, "project");
                if project.trim().is_empty()
                    && let Some(tid) = thread_id.as_deref()
                    && let Some(t) = self.pool.threads.get().and_then(|tm| tm.get(tid))
                {
                    project = t.project();
                }
                let wish = Wish {
                    name: arg(a, "name"),
                    model: arg(a, "model"),
                    effort: arg(a, "effort"),
                    context: arg(a, "context"),
                    close_window: flag(&a["close_window"]),
                    project,
                    task_id: arg(a, "task_id"),
                    owner_thread: thread_id,
                };
                match self.adopter.request(&arg(a, "session"), &when, wish).await {
                    Ok(said) => text(&upper_first(&said), false),
                    Err(e) => text(&format!("Adopting failed: {e}"), true),
                }
            }
            "archive" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let state = w.state();
                if !ENDED.contains(&state.as_str()) {
                    return text(&format!("Not archived: {} has not ended ({state}); stop it first.", w.name()), true);
                }
                let mut said = format!("Archived {}.", w.name());
                let mut background = false;
                if flag(&a["remove_worktree"]) {
                    let force = flag(&a["force"]);
                    let pool = self.pool.clone();
                    let w2 = w.clone();
                    let mut handle = tokio::spawn(async move { pool.remove_worktree(&w2, force).await });
                    match tokio::time::timeout(std::time::Duration::from_secs(3), &mut handle).await {
                        Ok(Ok(Ok(done))) => said += &format!(" {}.", upper_first(&done)),
                        Ok(Ok(Err(e))) => return text(&format!("Not archived: {e}"), true),
                        Ok(Err(join_err)) => {
                            return text(&format!("Not archived: worktree removal task failed: {join_err}"), true);
                        }
                        Err(_) => {
                            background = true;
                            let pool = self.pool.clone();
                            let w2 = w.clone();
                            tokio::spawn(async move {
                                match handle.await {
                                    Ok(Ok(done)) => {
                                        let _ = pool
                                            .events_for(w2.rec().owner_thread.as_deref())
                                            .add(json!({"type": "system", "text": format!("Archived {}: {done}.", w2.name())}));
                                    }
                                    Ok(Err(e)) => pool.tell(
                                        &w2.id,
                                        &format!("worktree removal failed: {e}"),
                                        false,
                                        Some(&format!("worktree:{}", w2.id)),
                                    ),
                                    Err(join_err) => pool.tell(
                                        &w2.id,
                                        &format!("worktree removal task failed: {join_err}"),
                                        false,
                                        Some(&format!("worktree:{}", w2.id)),
                                    ),
                                }
                            });
                        }
                    }
                } else if let Some(t) = w.rec().worktree.filter(|t| !t.removed) {
                    said += &format!(" Its worktree {} stays; remove_worktree removes it.", t.path);
                }
                match self.pool.set_archived(&w, true) {
                    Ok(()) => {
                        if background {
                            said += " Worktree removal runs in the background.";
                        }
                        text(&said, false)
                    }
                    Err(e) => text(&format!("Not archived: {e}"), true),
                }
            }
            "release" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else {
                    return text(&format!("No shikigami \"{}\".", arg(a, "worker")), true);
                };
                match self.adopter.release(&w, true).await {
                    Ok(said) => text(&upper_first(&said), false),
                    Err(e) => text(&format!("Releasing failed: {e}"), true),
                }
            }
            "tune" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let (effort, model) = (arg(a, "effort"), arg(a, "model"));
                let quiet = a.get("quiet").and_then(Value::as_bool);
                let channels = match parse_channels_arg(a) {
                    Ok(c) => c,
                    Err(e) => return text(&format!("Could not tune: {e}"), true),
                };
                let max_channel_messages = match parse_max_channel_messages(a) {
                    Ok(m) => m,
                    Err(e) => return text(&format!("Could not tune: {e}"), true),
                };
                let pick = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
                match w
                    .tune(
                        pick(&effort).as_deref(),
                        pick(&model).as_deref(),
                        quiet,
                        channels,
                        max_channel_messages,
                        "seimei",
                    )
                    .await
                {
                    Err(e) => text(&e, true),
                    Ok(changed) if changed.is_empty() => text(&format!("{} already runs like that.", w.name()), false),
                    Ok(changed) => {
                        let later = if w.effort_pending() { " (the effort from its next turn)" } else { "" };
                        text(&format!("{}: {}{later}.", w.name(), changed.join(", ")), false)
                    }
                }
            }
            "recall" => self.recall(a).await,
            "usage" => {
                let usage = self.usage.clone();
                tokio::spawn(async move {
                    let _ = usage.refresh_agy(60.0).await;
                });
                let me = self.clone();
                tokio::task::spawn_blocking(move || {
                    text(&me.usage.report(Some(&me.cost), &me.pool.own_sessions()), false)
                })
                .await
                .unwrap_or_else(|e| text(&format!("The tool failed: {e}"), true))
            }
            _ => {
                let (me, name, a) = (self.clone(), name.to_string(), a.clone());
                tokio::task::spawn_blocking(move || me.blocking_for(&name, &a, thread_id.as_deref()))
                    .await
                    .unwrap_or_else(|e| text(&format!("The tool failed: {e}"), true))
            }
        }
    }

    /// The swarm tool: create, add, status, post, pause, stop and close a swarm of shikigami.
    async fn swarm(&self, a: &Value, thread_id: Option<String>) -> Value {
        let Some(swarms) = self.pool.swarms.get().cloned() else {
            return text("seimei cannot reach the swarms now", true);
        };
        let action = arg(a, "action");
        match action.as_str() {
            "create" => {
                let max_hops = match a.get("max_hops") {
                    None | Some(Value::Null) => None,
                    Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                        Some(n) => Some(n),
                        None => return text("Could not create the swarm: max_hops must be an integer.", true),
                    },
                };
                match swarms.create_for(&arg(a, "title"), &arg(a, "goal"), &arg(a, "cwd"), max_hops, thread_id) {
                    Ok(s) => text(
                        &format!(
                            "Swarm \"{}\" ({}) created. Add members with action=add; they see the goal and the board.",
                            s.title, s.id
                        ),
                        false,
                    ),
                    Err(e) => text(&format!("Could not create the swarm: {e}"), true),
                }
            }
            "add" => {
                let Some(s) = swarms.find(&arg(a, "swarm_id")) else {
                    return text(&format!("No swarm \"{}\".", arg(a, "swarm_id")), true);
                };
                if s.status == "paused" || s.status == "stopped" {
                    return text(&format!("Swarm \"{}\" is {}.", s.title, s.status), true);
                }
                // One task per member, or a sharded list: <name>-1..N, each on its own task.
                let mut tasks: Vec<String> = (a["tasks"].as_array().into_iter().flatten()).map(as_text).collect();
                let one = arg(a, "task");
                if !one.is_empty() {
                    tasks.insert(0, one);
                }
                if tasks.is_empty() {
                    return text("add needs task or tasks.", true);
                }
                let base = slug(&arg(a, "name"));
                let workspace = arg(a, "workspace");
                let workspace = if workspace.is_empty() { "inherit".into() } else { workspace };
                if workspace != "inherit" && workspace != "worktree" {
                    return text("workspace is inherit or worktree.", true);
                }
                let quiet = a["quiet"].as_bool().unwrap_or(true);
                let role = arg(a, "role");
                let owner_project = s
                    .owner_thread
                    .as_deref()
                    .and_then(|tid| self.pool.threads.get().and_then(|tm| tm.get(tid)))
                    .map(|t| t.project());
                let mut summons: Vec<Summon> = vec![];
                let mut names: Vec<String> = vec![];
                for (i, task) in tasks.iter().enumerate() {
                    let name = if tasks.len() > 1 { format!("{base}-{}", i + 1) } else { base.clone() };
                    let branch = format!("swarm-{}-{}", &s.id[..s.id.len().min(8)], name);
                    names.push(name.clone());
                    summons.push(Summon {
                        name: name.clone(),
                        task: task.clone(),
                        cwd: if arg(a, "cwd").is_empty() { s.cwd.clone() } else { arg(a, "cwd") },
                        model: arg(a, "model"),
                        effort: Some(arg(a, "effort")).filter(|e| !e.is_empty()),
                        context: if arg(a, "context").is_empty() { "256k".into() } else { arg(a, "context") },
                        subagents: String::new(),
                        project: owner_project.clone(),
                        link: None,
                        tools: (a["tools"].as_array().into_iter().flatten()).map(as_text).collect(),
                        mode: None,
                        harness: Some(arg(a, "harness")).filter(|h| !h.is_empty()),
                        account: None,
                        worktree: (workspace == "worktree").then_some(branch.clone()),
                        quiet,
                        ephemeral: false,
                        handoff_from: None,
                        role: Some(role.clone()).filter(|r| !r.is_empty()),
                        can_message: vec![],
                        max_peer_turns: None,
                        channels: vec![],
                        max_channel_messages: None,
                        swarm: Some(s.id.clone()),
                        owner_thread: s.owner_thread.clone(),
                        // The roster entry is registered inside summon, before the session starts, so the
                        // member's first tools/list and prompt already carry the swarm context.
                        swarm_member: Some(crate::swarm::SwarmMember {
                            worker_id: String::new(),
                            name: name.clone(),
                            role: role.clone(),
                            workspace: workspace.clone(),
                            branch: if workspace == "worktree" { branch.clone() } else { String::new() },
                        }),
                    });
                }
                let mut added: Vec<String> = vec![];
                let results = self.pool.summon_swarm_batch(summons).await;
                let mut failed: Vec<String> = vec![];
                for (name, res) in names.into_iter().zip(results) {
                    match res {
                        Ok(w) => added.push(format!("{} ({})", w.name(), w.id)),
                        Err(e) => failed.push(format!("{name}: {e}")),
                    }
                }
                if !failed.is_empty() {
                    let succeeded = if added.is_empty() { "none".to_string() } else { added.join(", ") };
                    return text(
                        &format!(
                            "Could not summon all members to swarm \"{}\". Succeeded: {succeeded}. Failed: {}.",
                            s.title,
                            failed.join("; ")
                        ),
                        true,
                    );
                }
                text(&format!("Added to swarm \"{}\": {}.", s.title, added.join(", ")), false)
            }
            "status" => {
                let key = arg(a, "swarm_id");
                let since = a["since_id"].as_u64().unwrap_or(0);
                let include_board = flag(&a["include_board"]) || flag(&a["board"]) || since > 0;
                let limit = a["limit"].as_u64().map_or(50usize, |n| n as usize);
                let max_chars = a["max_chars"].as_u64().map_or(24_000usize, |n| n as usize);
                if key.is_empty() {
                    let rows: Vec<Value> = swarms
                        .all()
                        .iter()
                        .map(|s| {
                            let mut row = crate::swarm::row_summary(s, &self.pool);
                            if include_board {
                                let (posts, truncated) = crate::swarm::board_page(s, since, limit, max_chars);
                                row["board"] = json!(posts);
                                row["board_truncated"] = json!(truncated);
                            }
                            row
                        })
                        .collect();
                    return text(&json!({"swarms": rows}).to_string(), false);
                }
                let Some(s) = swarms.find(&key) else { return text(&format!("No swarm \"{key}\"."), true) };
                let mut row = crate::swarm::row_summary(&s, &self.pool);
                if include_board {
                    let (posts, truncated) = crate::swarm::board_page(&s, since, limit, max_chars);
                    row["board"] = json!(posts);
                    row["board_truncated"] = json!(truncated);
                }
                text(&row.to_string(), false)
            }
            "post" => {
                let Some(s) = swarms.find(&arg(a, "swarm_id")) else {
                    return text(&format!("No swarm \"{}\".", arg(a, "swarm_id")), true);
                };
                let body = arg(a, "text");
                if body.trim().is_empty() {
                    return text("post needs text.", true);
                }
                let mentions = crate::swarm::collect_mentions(&s, &body, a["mentions"].as_array().map(Vec::as_slice));
                let (swarm, _) = match swarms.post(&s.id, "coordinator", &body, mentions.clone()) {
                    Ok(got) => got,
                    Err(e) => return text(&e, true),
                };
                // The coordinator's post wakes the mentioned idle members, or all of them on @all.
                let names = crate::swarm::wake_targets(&swarm, &mentions, None);
                let post_id = swarm.board.last().map(|p| p.id).unwrap_or(0);
                let note = format!(
                    "[swarm \"{}\"] the coordinator posted (#{}): {}\nRead the board with swarm_read (since_id={}) and answer if it is for you.",
                    swarm.title,
                    post_id,
                    body,
                    post_id.saturating_sub(1)
                );
                let woken = crate::swarm::wake_idle(&swarm, &self.pool, &names, &note).await;
                let mut said = format!("Posted to swarm \"{}\".", swarm.title);
                if !woken.is_empty() {
                    said += &format!(" Woke {}.", woken.join(", "));
                }
                text(&said, false)
            }
            "pause" | "stop" => {
                let Some(s) = swarms.find(&arg(a, "swarm_id")) else {
                    return text(&format!("No swarm \"{}\".", arg(a, "swarm_id")), true);
                };
                if action == "stop" {
                    use futures_util::stream::{self, StreamExt};
                    let workers: Vec<Arc<crate::workers::Worker>> = s
                        .members
                        .iter()
                        .filter_map(|m| self.pool.get(&m.worker_id))
                        .filter(|w| crate::workers::stoppable(&w.state()))
                        .collect();
                    stream::iter(workers)
                        .for_each_concurrent(6, |w| async move {
                            w.stop().await;
                        })
                        .await;
                }
                match swarms.set_status(&s.id, if action == "pause" { "paused" } else { "stopped" }) {
                    Ok(s) => text(&format!("Swarm \"{}\" is {}.", s.title, s.status), false),
                    Err(e) => text(&e, true),
                }
            }
            "resume" => {
                let Some(s) = swarms.find(&arg(a, "swarm_id")) else {
                    return text(&format!("No swarm \"{}\".", arg(a, "swarm_id")), true);
                };
                match swarms.resume(&s.id) {
                    Ok(s) => text(&format!("Swarm \"{}\" is {}.", s.title, s.status), false),
                    Err(e) => text(&e, true),
                }
            }
            "close" => {
                let Some(s) = swarms.find(&arg(a, "swarm_id")) else {
                    return text(&format!("No swarm \"{}\".", arg(a, "swarm_id")), true);
                };
                if flag(&a["remove_worktrees"]) {
                    use futures_util::stream::{self, StreamExt};
                    let workers: Vec<Arc<crate::workers::Worker>> =
                        s.members.iter().filter_map(|m| self.pool.get(&m.worker_id)).collect();
                    stream::iter(workers)
                        .for_each_concurrent(6, |w| async move {
                            let _ = self.pool.remove_worktree(&w, false).await;
                        })
                        .await;
                }
                match swarms.remove(&s.id) {
                    Ok(s) => {
                        text(&format!("Swarm \"{}\" closed; its shikigami keep running outside it.", s.title), false)
                    }
                    Err(e) => text(&e, true),
                }
            }
            _ => text("action is create, add, status, post, pause, resume, stop or close.", true),
        }
    }

    /// The question card AskUserQuestion raises, for a harness without one: the user's pick, or why there is none.
    async fn ask(&self, a: &Value, thread_id: Option<&str>) -> Value {
        let input = json!({"questions": [{"question": a["question"], "header": a["header"], "options": a["options"]}]});
        let who = thread_id.and_then(|id| self.pool.thread_name(id)).unwrap_or_else(|| "seimei".into());
        match crate::permissions::ask_for(&self.pool.approvals, &who, thread_id, &input).await.permission {
            Permission::Allow { updated_input, .. } => {
                let answers = updated_input.map(|u| u["answers"].clone()).unwrap_or_default();
                let picked = answers.as_object().into_iter().flatten().map(|(_, v)| as_text(v)).next();
                text(&format!("The user picked: {}", picked.unwrap_or_default()), false)
            }
            Permission::Deny { message, .. } => text(&message, false),
        }
    }

    async fn summon(&self, a: &Value, thread_id: Option<String>) -> Value {
        let opt = |k: &str| Some(arg(a, k)).filter(|s| !s.is_empty());
        let harness = opt("harness").or_else(|| self.pool.default_harness().map(String::from));
        let agent_models = harness.as_deref().and_then(|h| self.pool.agent(h)).filter(|a| !a.models.is_empty());
        let bad = summon_problem_for(a, agent_models.as_ref().map(|a| a.models.as_slice()));
        if !bad.is_empty() {
            return text(&bad, true);
        }
        let owner_thread = thread_id.as_deref().and_then(|id| self.pool.threads.get().and_then(|tm| tm.get(id)));
        let total_running = self.pool.running();
        let confirmed = a["confirmed"] == true;
        if let Some(budget) = owner_thread.as_ref().and_then(|t| t.worker_budget()) {
            let own_running = self.pool.running_for(thread_id.as_deref());
            if total_running >= GLOBAL_WORKER_CAP && !confirmed {
                return text(
                    &format!(
                        "{total_running} shikigami are already running globally (daemon cap {GLOBAL_WORKER_CAP}). \
                         Ask the user before starting more, then call again with confirmed=true."
                    ),
                    true,
                );
            }
            if own_running >= budget as usize && !confirmed {
                return text(
                    &format!(
                        "This thread already has {own_running} running shikigami (worker budget {budget}). Wait for \
                         one to finish or ask the user before starting more, then call again with confirmed=true."
                    ),
                    true,
                );
            }
        } else if total_running >= MAX_RUNNING && !confirmed {
            return text(
                &format!(
                    "{total_running} shikigami are already running. Ask the user before starting more, then call again \
                     with confirmed=true."
                ),
                true,
            );
        }
        let tools = (a["tools"].as_array().into_iter().flatten()).map(as_text).collect();
        let can_message: Vec<String> = match a.get("can_message") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(items)) => items.iter().map(as_text).filter(|s| !s.trim().is_empty()).collect(),
            Some(_) => return text("Could not summon: can_message must be a list of worker names or ids.", true),
        };
        let max_peer_turns = match a.get("max_peer_turns") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
                let cap = crate::workers::HARD_MAX_PEER_TURNS;
                match parsed.and_then(|n| u32::try_from(n).ok()).filter(|&n| (1..=cap).contains(&n)) {
                    Some(n) => Some(n),
                    None => {
                        return text(
                            &format!("Could not summon: max_peer_turns must be an integer between 1 and {cap}."),
                            true,
                        );
                    }
                }
            }
        };
        let channels = match parse_channels_arg(a) {
            Ok(c) => c.unwrap_or_default(),
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let max_channel_messages = match parse_max_channel_messages(a) {
            Ok(m) => m,
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let context =
            opt("context").unwrap_or_else(|| crate::plan::get().contexts().last().copied().unwrap_or("256k").into());
        let task_brief = arg(a, "task");
        let brief_len = task_brief.chars().count();
        let project = opt("project").or_else(|| owner_thread.as_ref().map(|t| t.project()).filter(|p| !p.is_empty()));
        let s = Summon {
            name: arg(a, "name"),
            task: task_brief,
            cwd: arg(a, "cwd"),
            model: arg(a, "model"),
            effort: opt("effort"),
            context,
            subagents: opt("subagent_model").unwrap_or_default(),
            project,
            link: opt("task_id"),
            tools,
            mode: opt("mode"),
            harness: opt("harness"),
            account: opt("account"),
            worktree: opt("worktree"),
            quiet: flag(&a["quiet"]),
            ephemeral: flag(&a["ephemeral"]),
            handoff_from: opt("handoff_from"),
            role: opt("role"),
            can_message,
            max_peer_turns,
            swarm: opt("swarm_id"),
            swarm_member: None,
            owner_thread: thread_id,
            channels,
            max_channel_messages,
        };
        let w = match self.pool.summon(s).await {
            Ok(w) => w,
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let r = w.rec();
        let effort = r.effort.as_deref().filter(|e| !e.is_empty()).unwrap_or("default");
        let sub_note = if r.subagents.is_empty() { String::new() } else { format!(", subagents on {}", r.subagents) };
        let mut said = format!(
            "Summoned {} ({}) in {} on {}, effort {effort}, mode {}, context {}{sub_note}.",
            r.name,
            w.id,
            r.cwd,
            r.model,
            w.mode(),
            r.context_cap,
        );
        if let Some(role) = r.role.as_deref() {
            said += &format!(" Role: {role}.");
        }
        if r.quiet {
            said += " Wakeups muted.";
        }
        if r.ephemeral {
            said += " Ephemeral (not on the board).";
        }
        if !r.can_message.is_empty() {
            let peers: Vec<String> = r
                .can_message
                .iter()
                .map(|id| match self.pool.get(id) {
                    Some(p) => format!("{} ({id}, max {} hops)", p.name(), crate::workers::peer_cap(&r, &p.rec())),
                    None => id.clone(),
                })
                .collect();
            said += &format!(" Linked peers: {}.", peers.join(", "));
        }
        if !r.channels.is_empty() {
            let chs: Vec<String> = r.channels.iter().map(|c| format!("#{c}")).collect();
            let cap = r.max_channel_messages.unwrap_or(crate::workers::DEFAULT_MAX_CHANNEL_MESSAGES);
            said += &format!(" Channels: {} (max {cap} msgs).", chs.join(", "));
        }
        if let Some(t) = &r.worktree {
            said += &format!(" It works in its own worktree on branch {}, made from {}.", t.branch, t.repo);
        }
        if let Some((t, _)) = self.pool.current(&w.id) {
            said += &format!(" On the board as {t}.");
        }
        if brief_len > BRIEF_SOFT_MAX {
            said += &format!(
                "\n\nHeads-up: task brief is {brief_len} chars (over {BRIEF_SOFT_MAX}); long briefs raise resume \
                 rates and turn counts - keep briefs concise and reference repo docs or AGENTS.md."
            );
        }
        let (pool, w2) = (self.pool.clone(), w.clone());
        if let Ok(Some(crowd)) = tokio::task::spawn_blocking(move || writers(&pool, &w2)).await {
            said += &format!("\n\n{crowd}");
        }
        let hkey = self.pool.harness_key(r.harness.as_deref());
        if let Some(quota) = self.usage.quota_heads_up(&hkey, &r.model) {
            said += &format!("\n\n{quota}");
        }
        text(&said, false)
    }

    /// The voice partner's lookups, by their names in voice::lookups. Only the read-only actions named here run; anything else is refused.
    /// Blocking: run it off the async threads.
    pub fn lookup(&self, name: &str, a: &Value) -> Value {
        let heard = arg(a, "name");
        // The voice partner's deeper read: a count over 0 replaces the default, up to a cap.
        let count = |default: i64, max: i64| {
            let c = a["count"].as_i64().or_else(|| arg(a, "count").trim().parse().ok()).unwrap_or(0);
            if c > 0 { c.min(max) } else { default }
        };
        match name {
            "board" => {
                let all = self.board.lock().unwrap().text(false);
                text(&crate::voice::lookups::board(&all, &arg(a, "query")), false)
            }
            "shikigami" if heard.trim().is_empty() => self.workers(&json!({})),
            "shikigami" => {
                let listing = self.pool.listing();
                let rows = listing["list"].as_array().cloned().unwrap_or_default();
                let names: Vec<String> = rows.iter().filter_map(|w| w["name"].as_str().map(String::from)).collect();
                let Some(found) = crate::voice::lookups::closest(&heard, &names) else {
                    return text(&format!("No shikigami is called \"{heard}\". Running: {}", names.join(", ")), true);
                };
                self.blocking("peek", &json!({"worker": found, "count": count(12, 40)}))
            }
            "sessions" if heard.trim().is_empty() => self.blocking("sessions", &json!({})),
            "sessions" => {
                let live = sessions::all(&self.pool.own_sessions());
                let mut names: Vec<String> = live.iter().map(|s| s.name.clone()).collect();
                names.extend(live.iter().filter_map(|s| self.pool.aliases.of(s)));
                let Some(found) = crate::voice::lookups::closest(&heard, &names) else {
                    return text(&format!("No session is called \"{heard}\". Running: {}", names.join(", ")), true);
                };
                self.session_peek(&json!({"session": found, "count": count(4, 20)}))
            }
            _ => text(&format!("{name} is not a lookup"), true),
        }
    }

    /// A tool call that reads or writes files (pricing, images, the board): run off the async threads.
    fn blocking(&self, name: &str, a: &Value) -> Value {
        self.blocking_for(name, a, None)
    }

    fn blocking_for(&self, name: &str, a: &Value, thread_id: Option<&str>) -> Value {
        let s = |k: &str| arg(a, k);
        match name {
            "workers" => self.workers(a),
            "peek" => {
                let key = s("worker");
                let count = a["count"].as_i64().or_else(|| s("count").parse().ok()).unwrap_or(30).max(0) as usize;
                let Some(w) = self.pool.find(&key) else {
                    let Some(log_path) = safe_worker_log(self.pool.state(), &key) else {
                        return text("No such shikigami.", true);
                    };
                    let full = format!("its log: {}", log_path.display());
                    let head = format!("{} (from local log).", key.trim());
                    if flag(&a["full"]) {
                        let last = peek_log_last_assistant(&log_path);
                        return text(&whole(&head, last.as_deref(), &full), false);
                    }
                    let lines = peek_log_recent(&log_path, count);
                    return text(&capped(&head, &lines, &full), false);
                };
                let r = w.rec();
                let log_path = w.log.path();
                let path = r.started.then(|| transcript(&r.session_id, &r.cwd)).flatten();
                let full = match path {
                    Some(p) => format!("its transcript: {}", p.display()),
                    None => format!("its log: {}", log_path.display()),
                };
                let task = chars(&r.task, 500);
                let head = match self.pool.current(&w.id) {
                    Some((id, title)) => {
                        format!("{} ({}) is {}. Now on {id} {title}. First task: {task}", w.name(), w.id, w.state())
                    }
                    None => format!("{} ({}) is {}. Task: {task}", w.name(), w.id, w.state()),
                };
                if flag(&a["full"]) {
                    let recent_last = w
                        .log
                        .before(None, 500)
                        .into_iter()
                        .rev()
                        .find(|e| e["type"] == "assistant" && !as_text(&e["text"]).trim().is_empty())
                        .map(|e| as_text(&e["text"]));
                    let last = match recent_last {
                        Some(msg) if !is_upstream_not_found(&msg) => Some(msg),
                        fallback => peek_log_last_assistant(log_path)
                            .or(fallback)
                            .or_else(|| (!r.result.trim().is_empty()).then_some(r.result)),
                    };
                    return text(&whole(&head, last.as_deref(), &full), false);
                }
                let mut lines: Vec<String> =
                    w.log.before(None, count).iter().filter_map(|ev| format_peek_event(ev)).collect();
                if lines.is_empty() && count > 0 && log_path.is_file() {
                    lines = peek_log_recent(log_path, count);
                }
                text(&capped(&head, &lines, &full), false)
            }
            "show_image" | "send_file" => {
                let log = self.pool.events_for(thread_id);
                share(&log, &self.files, &self.uploads, &self.pool.denied(), name, a, json!({}))
            }
            "show_artifact" => {
                let log = self.pool.events_for(thread_id);
                share_artifact(&log, &self.artifacts, &self.pool.denied(), a, json!({}))
            }
            "tasks" => {
                let mut patched = None;
                if a["action"] == "add"
                    && arg(a, "project").trim().is_empty()
                    && let Some(tid) = thread_id
                    && let Some(t) = self.pool.threads.get().and_then(|tm| tm.get(tid))
                {
                    let proj = t.project();
                    if !proj.is_empty() {
                        let mut v = a.clone();
                        v["project"] = json!(proj);
                        patched = Some(v);
                    }
                }
                let (t, error) = self.board.lock().unwrap().tool(patched.as_ref().unwrap_or(a));
                text(&t, error)
            }
            "notify" => {
                let level = Some(s("level")).filter(|l| !l.is_empty()).unwrap_or("normal".into());
                let key = Some(s("key")).filter(|k| !k.is_empty());
                let reply = a["reply"] == true;
                let pc_suppressed = reply && self.push.turn_from_pc(thread_id);
                let n = self.push.ping_for(thread_id, &s("title"), &s("body"), &level, key.as_deref(), reply);
                let said = if n > 0 {
                    format!("Sent to {n} phone(s).")
                } else if pc_suppressed {
                    "Not sent (0 phone(s)): suppressed because the user sent this message from PC.".into()
                } else {
                    "Not sent: no paired phone with notifications, or the app is in front of the user.".into()
                };
                text(&said, false)
            }
            "voice_summary" => {
                let call = a["call"].as_i64().unwrap_or(0);
                if !self.events.get(call).is_some_and(|e| e["type"] == "voice_end") {
                    return text("No such call.", true);
                }
                let summary = s("text").trim().to_string();
                if summary.is_empty() {
                    return text("Not written: the text is empty.", true);
                }
                let _ = self.events.add(json!({"type": "voice_summary", "call": call, "summary": summary}));
                text("Written onto the call's card.", false)
            }
            "end_call" | "mute_call" | "unmute_call" => {
                if !self.line.on() {
                    return text("No direct voice call is on.", true);
                }
                // In the event stream right after the reply text so far: the call acts once that text has played.
                let what = match name {
                    "end_call" => "hang up",
                    "mute_call" => "mute",
                    _ => "unmute",
                };
                let seconds = a["seconds"].as_f64().filter(|s| s.is_finite() && *s >= 1.0).map(|s| s.min(3600.0));
                self.events.flash(json!({"type": "call", "do": what, "seconds": seconds}));
                text(
                    match name {
                        "end_call" => {
                            "The call hangs up once your words before this call are spoken; words after it are not."
                        }
                        "mute_call" if seconds.is_some() => {
                            "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone, and come back after the seconds with a rising tone. Their button or a typed message unmutes sooner. Your replies meanwhile go to the chat as text."
                        }
                        "mute_call" => {
                            "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone. Their button, a typed message or unmute_call brings both back. Your replies meanwhile go to the chat as text."
                        }
                        _ => "The user's mic and your voice are back: they hear a short rising tone.",
                    },
                    false,
                )
            }
            "presence" => {
                let rows = self.push.presence();
                if rows.is_empty() {
                    return text("No paired phone with notifications.", false);
                }
                let lines: Vec<String> = rows
                    .iter()
                    .map(|r| {
                        let phone = r["phone"].as_str().unwrap_or("");
                        if r["open"] == true {
                            format!("{phone}: open on {}", r["view"].as_str().unwrap_or(""))
                        } else if let Some(left) = r["left"].as_f64() {
                            format!("{phone}: closed (left {})", ago(now() - left))
                        } else {
                            format!("{phone}: closed")
                        }
                    })
                    .collect();
                text(&lines.join("\n"), false)
            }
            "sessions" => {
                let rows = sessions::all(&self.pool.own_sessions());
                if rows.is_empty() {
                    return text("No running sessions.", false);
                }
                let home = home().display().to_string();
                let lines: Vec<String> = (rows.iter())
                    .map(|s| {
                        let head = match self.pool.aliases.of(s) {
                            Some(a) if s.app().is_some() => format!("{a} = \"{}\" [{}]", s.name, s.pid_text()),
                            Some(a) => format!("{a} = \"{}\" [pid {}, to {}]", s.name, s.pid, s.address()),
                            None => format!("{} [{}]", s.name, s.pid_text()),
                        };
                        let mode = s.app().is_none().then(|| sessions::transcript_of(&s.rec)).flatten();
                        let mode = mode.and_then(|p| sessions::mode_of(&p));
                        let mode = mode.map(|m| format!(", mode {m}")).unwrap_or_default();
                        let moved = if s.moved() {
                            format!(", moved here from its terminal (pid {})", s.origin_pid)
                        } else if !s.origin.is_empty() {
                            format!(", continues session {}", s.origin.chars().take(8).collect::<String>())
                        } else {
                            String::new()
                        };
                        format!(
                            "{head}: {} since {}, last activity {}, {}{mode}{moved}, in {}",
                            s.status,
                            sessions::ago(s.since),
                            sessions::ago(s.active),
                            s.kind,
                            s.cwd.replacen(&home, "~", 1)
                        )
                    })
                    .collect();
                text(&lines.join("\n"), false)
            }
            "alias" => self.alias(a),
            "watch" => self.watch(a, thread_id),
            "memory_search" => self.memory_search(a),
            "session_peek" => self.session_peek(a),
            "session_message" => self.session_message(a),
            "session_spawn" => self.session_spawn(a),
            "session_close" => self.session_close(a),
            _ => text(&format!("Tool '{name}' not found"), true),
        }
    }

    /// Ranked BM25 search over local memory files, tasks, and conversational events.
    async fn recall(&self, a: &Value) -> Value {
        let q = arg(a, "q");
        if q.trim().is_empty() {
            return text("recall needs a non-empty query `q`.", true);
        }
        let scope = a["scope"].as_str().map(String::from);
        let limit = a["limit"].as_u64().map(|n| n as usize).unwrap_or(crate::memory::DEFAULT_LIMIT);
        let state = self.pool.state().to_path_buf();
        let res = tokio::task::spawn_blocking(move || crate::memory::search(&state, &q, scope.as_deref(), limit))
            .await
            .unwrap_or_else(|e| Err(format!("recall task failed: {e}")));
        match res {
            Ok(hits) => text(&crate::memory::format_hits(&hits), false),
            Err(e) => text(&e, true),
        }
    }

    /// Project threads: list, read, send, create (Main-only), stop, notify_main (thread-only).
    async fn threads(&self, a: &Value, caller_thread: Option<&str>) -> Value {
        let Some(tm) = self.pool.threads.get().cloned() else {
            return text("seimei cannot reach project threads now.", true);
        };
        let said = arg(a, "text").trim().to_string();
        match a["action"].as_str() {
            Some("list") => text(&self.thread_lines(&tm), false),
            Some("read") => {
                let Some(t) = tm.find(&arg(a, "thread")) else { return text("No such thread.", true) };
                let m = t.meta();
                let row = tm.row(&t);
                let head = format!(
                    "thread \"{}\" ({}) [project {}], {}, cwd {}, started {}:",
                    m.name,
                    t.id,
                    m.project,
                    as_text(&row["state"]),
                    m.cwd,
                    since(m.created)
                );
                text(&format!("{head}\n{}", tm.transcript(&t)), false)
            }
            Some("send") => {
                let Some(t) = tm.find(&arg(a, "thread")) else { return text("No such thread.", true) };
                if said.is_empty() {
                    return text("text is required.", true);
                }
                if caller_thread == Some(t.id.as_str()) {
                    return text("Cannot send a cross-thread message to yourself.", true);
                }
                let from = match caller_thread {
                    Some(cid) => tm
                        .name_of(cid)
                        .map(|n| format!("thread \"{n}\" ({cid})"))
                        .unwrap_or_else(|| format!("thread ({cid})")),
                    None => "seimei".into(),
                };
                t.set_reply_to(caller_thread.map(String::from));
                t.dispatcher.send_peer(&from, &said);
                text(&format!("Sent to thread \"{}\" ({}); its answer comes back to you.", t.name(), t.id), false)
            }
            Some("create") => {
                // Enforce hierarchy depth <= 2: only Main (depth 0) can spawn project threads (depth 1).
                if caller_thread.is_some() {
                    return text("Only Main can create project threads (hierarchy depth <= 2).", true);
                }
                let opt = |k: &str| Some(arg(a, k)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let name = opt("name").unwrap_or_default();
                let project = opt("project");
                let cwd = opt("cwd");
                if name.is_empty() && project.is_none() && cwd.is_none() {
                    return text("create needs project, cwd, or name.", true);
                }
                let worker_budget = match a.get("worker_budget") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
                        match parsed.and_then(|n| u32::try_from(n).ok()).filter(|&n| n >= 1) {
                            Some(n) => Some(n.min(MAX_WORKER_BUDGET)),
                            None => {
                                return text(
                                    &format!("worker_budget must be an integer between 1 and {MAX_WORKER_BUDGET}."),
                                    true,
                                );
                            }
                        }
                    }
                };
                let req = CreateThread {
                    name,
                    project,
                    cwd,
                    harness: opt("harness"),
                    model: opt("model"),
                    effort: opt("effort"),
                    mode: opt("mode"),
                    instructions: opt("instructions"),
                    goal: opt("goal"),
                    icon: opt("icon"),
                    worker_budget,
                    spawned_by: Some("main".into()),
                    pinned: flag(&a["pinned"]),
                };
                let t = match tm.create(req) {
                    Ok(t) => t,
                    Err(e) => return text(&format!("Could not create thread: {e}"), true),
                };
                let mut msg = format!("Created project thread \"{}\" ({}) [project {}].", t.name(), t.id, t.project());
                if let Some(b) = t.worker_budget() {
                    msg += &format!(" Worker budget: {b}.");
                }
                if !said.is_empty() {
                    t.set_reply_to(None);
                    t.dispatcher.send_peer("seimei", &said);
                    msg += " Sent your opening message; its reply comes back to you.";
                }
                text(&msg, false)
            }
            Some("stop") => {
                let Some(t) = tm.find(&arg(a, "thread")) else { return text("No such thread.", true) };
                if caller_thread.is_some_and(|cid| cid != t.id) {
                    return text("Only Main can stop another project thread.", true);
                }
                t.dispatcher.interrupt();
                text(&format!("Interrupted thread \"{}\" ({}).", t.name(), t.id), false)
            }
            Some("notify_main") => {
                let Some(cid) = caller_thread else {
                    return text("notify_main is only for project threads.", true);
                };
                if said.is_empty() {
                    return text("text is required.", true);
                }
                let kind_raw = arg(a, "kind");
                let kind = match kind_raw.trim() {
                    "" | "milestone" => "milestone",
                    "blocker" => "blocker",
                    other => {
                        return text(&format!("kind must be 'milestone' or 'blocker', not '{other}'."), true);
                    }
                };
                let name = tm.name_of(cid).unwrap_or_else(|| cid.to_string());
                let line = format!("thread \"{name}\" ({cid}) {kind}: {said}");
                self.pool.notify_for(None, &line, true, Some(&format!("thread:{cid}:{kind}")));
                text(&format!("Notified Main ({kind})."), false)
            }
            _ => text("action is list, read, send, create, stop or notify_main.", true),
        }
    }

    /// Project threads for agents, pinned and newest first: open ones, then up to 20 archived.
    fn thread_lines(&self, tm: &crate::threads::ThreadManager) -> String {
        let mut lines = vec![];
        let mut archived = 0;
        for t in tm.list() {
            let row = tm.row(&t);
            if row["archived"] == true {
                archived += 1;
                if archived > 20 {
                    continue;
                }
            }
            let mut line = format!(
                "{} \"{}\" [project {}]: {}, {}/{}, cwd {}",
                t.id,
                as_text(&row["name"]),
                as_text(&row["project"]),
                as_text(&row["state"]),
                as_text(&row["harness"]),
                as_text(&row["model"]),
                as_text(&row["cwd"]),
            );
            if row["pinned"] == true {
                line += ", pinned";
            }
            if row["archived"] == true {
                line += ", archived";
            }
            let n = row["unread"].as_u64().unwrap_or(0);
            if n > 0 {
                line += &format!(", {n} unread");
            }
            let cards = row["pending_cards"].as_u64().unwrap_or(0);
            if cards > 0 {
                line += &format!(", {cards} open card(s)");
            }
            if let Some(b) = row["worker_budget"].as_u64() {
                line += &format!(", budget {b}");
            }
            if let Some(g) = row["goal"].as_str().filter(|g| !g.is_empty()) {
                line += &format!(", goal: {}", chars(g, 120));
            }
            line += &format!(", last activity {}", since(row["updated"].as_f64().unwrap_or(0.0)));
            let last = as_text(&row["last"]);
            if !last.is_empty() {
                line += &format!(": {last}");
            }
            lines.push(line);
        }
        if lines.is_empty() { "No project threads.".into() } else { lines.join("\n") }
    }

    /// Watch rules: add, list, remove.
    fn watch(&self, a: &Value, thread_id: Option<&str>) -> Value {
        match a["action"].as_str() {
            Some("list") => text(&self.watches.listing(), false),
            Some("remove") => {
                let id = arg(a, "id");
                let said = if self.watches.remove(&id) { format!("Removed {id}.") } else { "No such rule.".into() };
                text(&said, false)
            }
            Some("after_restart") => {
                match crate::watches::save_after_restart_note(self.pool.state(), &arg(a, "note")) {
                    Ok(true) => text("Saved one-shot after_restart note.", false),
                    Ok(false) => text("Cleared after_restart note.", false),
                    Err(e) => text(&format!("Could not save after_restart note: {e}"), true),
                }
            }
            Some("add") => {
                let or =
                    |k: &str, d: &str| Some(arg(a, k)).filter(|v| truthy(&a[k]) && !v.is_empty()).unwrap_or(d.into());
                let hours = match &a["hours"] {
                    Value::Number(n) => n.as_f64().unwrap_or(0.0),
                    Value::String(h) if !h.trim().is_empty() => match h.trim().parse::<f64>() {
                        Ok(h) => h,
                        Err(_) => {
                            return text(&format!("Could not add: hours must be a number, not \"{h}\""), true);
                        }
                    },
                    _ => DEFAULT_HOURS,
                };
                let timeout = match &a["timeout"] {
                    Value::Null => None,
                    Value::Number(n) => match n.as_i64() {
                        Some(v) => Some(
                            v.clamp(watches::CHECK_TIMEOUT_MIN_SECS as i64, watches::CHECK_TIMEOUT_MAX_SECS as i64)
                                as u64,
                        ),
                        None => {
                            return text(
                                &format!("Could not add: timeout must be an integer number of seconds, not \"{n}\""),
                                true,
                            );
                        }
                    },
                    Value::String(t) if !t.trim().is_empty() => match t.trim().parse::<i64>() {
                        Ok(v) => Some(
                            v.clamp(watches::CHECK_TIMEOUT_MIN_SECS as i64, watches::CHECK_TIMEOUT_MAX_SECS as i64)
                                as u64,
                        ),
                        Err(_) => {
                            return text(
                                &format!("Could not add: timeout must be an integer number of seconds, not \"{t}\""),
                                true,
                            );
                        }
                    },
                    Value::String(_) => None,
                    other => {
                        return text(
                            &format!("Could not add: timeout must be an integer number of seconds, not \"{other}\""),
                            true,
                        );
                    }
                };
                let mut rule = NewRule {
                    trigger: arg(a, "trigger"),
                    target: or("target", "*"),
                    title: or("title", ""),
                    body: or("body", ""),
                    level: or("level", "normal"),
                    key: if truthy(&a["key"]) { a["key"].clone() } else { Value::Null },
                    reply: flag(&a["reply"]),
                    hours,
                    repeat: flag(&a["repeat"]),
                    note: arg(a, "note"),
                    every: arg(a, "every"),
                    check: arg(a, "check"),
                    timeout,
                    session: Value::Null,
                    by: String::new(),
                    shikigami: vec![],
                    sessions: vec![],
                    bundle: flag(&a["bundle"]),
                    owner_thread: thread_id.map(String::from),
                };
                let wakes = WAKES.contains(&rule.trigger.as_str());
                let note_trigger = NOTE_TRIGGERS.contains(&rule.trigger.as_str());
                // An unknown trigger is the first thing to hear about, then a missing title or note.
                let known = self.watches.triggers().iter().any(|(t, _)| *t == rule.trigger);
                if !wakes && known {
                    if note_trigger {
                        if rule.title.trim().is_empty() && rule.note.trim().is_empty() {
                            return text("A rule needs a title for its ping, or a note to wake you.", true);
                        }
                    } else if rule.title.is_empty() {
                        return text("A rule needs a title for its ping.", true);
                    }
                }
                let session = arg(a, "session");
                if rule.trigger == "after_reboot" && !session.trim().is_empty() {
                    let own = self.pool.own_sessions();
                    let Some(s) = sessions::find(&session, &own, Some(&self.pool.aliases)) else {
                        return text(&format!("Could not add: no single running session matches \"{session}\"."), true);
                    };
                    rule.session =
                        json!({"id": s.session_id, "name": s.name, "cwd": s.cwd, "message": arg(a, "message")});
                }
                if rule.trigger == "shikigami_all_done" && rule.target != "*" {
                    for key in rule.target.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                        let Some(w) = self.pool.find(key) else {
                            return text(&format!("Could not add: no shikigami \"{key}\"."), true);
                        };
                        if !rule.shikigami.iter().any(|(id, _, _)| *id == w.id) {
                            rule.shikigami.push((w.id.clone(), w.name(), w.state()));
                        }
                    }
                }
                if rule.trigger == "session_all_idle" && rule.target != "*" {
                    let own = self.pool.own_sessions();
                    let rows = sessions::all(&own);
                    for key in rule.target.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                        let Some(s) = sessions::find_among(key, &rows, Some(&self.pool.aliases)) else {
                            return text(&format!("Could not add: no single running session matches \"{key}\"."), true);
                        };
                        let sid = if !s.session_id.is_empty() { s.session_id.clone() } else { s.pid.to_string() };
                        if !rule.sessions.iter().any(|(id, _, _)| *id == sid) {
                            rule.sessions.push((sid, s.name.clone(), s.status.clone()));
                        }
                    }
                }
                let card = match self.watches.check(&rule).and_then(|r| watches::card_for(&r, self.push.brand())) {
                    Ok(card) => card,
                    Err(e) => return text(&format!("Could not add: {e}"), true),
                };
                // A shell command waits for the user's card, whatever the permission mode, as seimei's other cards do.
                if let Some(card) = card {
                    // A blocking thread: it may wait on the runtime.
                    let who = thread_id.and_then(|id| self.pool.thread_name(id)).unwrap_or_else(|| "seimei".into());
                    let outcome =
                        tokio::runtime::Handle::current().block_on(self.pool.approvals.hold(card, &who, thread_id));
                    if outcome != "approved" {
                        return text(&format!("Not added: the user {outcome} the card."), false);
                    }
                }
                let r = match self.watches.add(rule) {
                    Ok(r) => r,
                    Err(e) => return text(&format!("Could not add: {e}"), true),
                };
                let id = r["id"].as_str().unwrap_or("");
                if r["fired"] == true {
                    let msg = if r["trigger"] == "session_all_idle" {
                        format!("Added {id}: they are all idle already, so it fired now.")
                    } else {
                        format!("Added {id}: they have all ended already, so it fired now.")
                    };
                    return text(&msg, false);
                }
                if wakes {
                    return text(&format!("Added {}.", Watches::wake_line(&r, now())), false);
                }
                text(
                    &format!(
                        "Added {id}: {} {}, expires in {}.",
                        r["trigger"].as_str().unwrap_or(""),
                        r["target"].as_str().unwrap_or(""),
                        mins(r["expires"].as_f64().unwrap_or(0.0) - now())
                    ),
                    false,
                )
            }
            _ => text("action is add, list or remove.", true),
        }
    }

    /// Fast local search across `[memory] dir` and `notes.md`.
    fn memory_search(&self, a: &Value) -> Value {
        let query = arg(a, "query");
        if query.trim().is_empty() {
            return text("query is required", true);
        }
        let limit = match &a["limit"] {
            Value::Null => None,
            Value::Number(n) => match n.as_i64() {
                Some(v) => Some(v.clamp(1, crate::memory::MAX_LIMIT as i64) as usize),
                None => return text(&format!("limit must be an integer, not \"{n}\""), true),
            },
            Value::String(s) if !s.trim().is_empty() => match s.trim().parse::<i64>() {
                Ok(v) => Some(v.clamp(1, crate::memory::MAX_LIMIT as i64) as usize),
                Err(_) => return text(&format!("limit must be an integer, not \"{s}\""), true),
            },
            Value::String(_) => None,
            other => return text(&format!("limit must be an integer, not \"{other}\""), true),
        };
        let path_prefix = Some(arg(a, "path_prefix")).filter(|p| !p.trim().is_empty());
        let hits = self.memory.search(&query, limit, path_prefix.as_deref(), &self.pool.denied());
        let out = serde_json::to_string_pretty(&json!({"results": hits})).unwrap_or_else(|_| "{\"results\":[]}".into());
        text(&out, false)
    }

    /// Name a session, drop a name, or list the names.
    fn alias(&self, a: &Value) -> Value {
        static NAME: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[\w.-]{1,32}$").unwrap());
        let (name, key) = (arg(a, "alias").trim().to_string(), arg(a, "session").trim().to_string());
        let aliases = &self.pool.aliases;
        let own = self.pool.own_sessions();
        let rows = sessions::all(&own);
        if key.is_empty() && name.is_empty() {
            let all = aliases.all();
            if all.is_empty() {
                return text("No aliases yet.", false);
            }
            let lines: Vec<String> = (all.iter())
                .map(|al| match aliases.resolve(al, &rows) {
                    Some(s) => format!("{al} = \"{}\" [{}], {}", s.name, s.pid_text(), s.send_hint(!self.ask)),
                    None => format!("{al} = (not running)"),
                })
                .collect();
            return text(&lines.join("\n"), false);
        }
        if key.is_empty() {
            let said = if aliases.remove(&name) { format!("Removed {name}.") } else { format!("No alias {name}.") };
            return text(&said, false);
        }
        let Some(s) = sessions::find_any(&key, &own, Some(aliases)) else {
            return text(&format!("No single running session matches \"{key}\"."), true);
        };
        if name.is_empty() {
            return match aliases.of(&s) {
                Some(al) if aliases.remove(&al) => text(&format!("Removed {al}."), false),
                _ => text(&format!("{} has no alias.", s.name), false),
            };
        }
        if !NAME.is_match(&name) {
            return text("An alias is up to 32 letters, digits, dots, dashes or underscores.", true);
        }
        aliases.set(&name, &s);
        text(&format!("{name} = \"{}\" [{}], {}.", s.name, s.pid_text(), s.send_hint(!self.ask)), false)
    }

    /// A message to one of the user's external sessions, as their own prompt.
    fn session_message(&self, a: &Value) -> Value {
        let said = arg(a, "text").trim().to_string();
        if said.is_empty() {
            return text("text is the message", true);
        }
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&arg(a, "session"), &own, Some(&self.pool.aliases)) else {
            return text("No single running session matches.", true);
        };
        let Some(src) = sessions::source_for(&s) else {
            return text(&format!("{} is not in an external app: {}.", s.name, s.send_hint(!self.ask)), true);
        };
        // Tools run on a blocking thread, which may wait on the runtime.
        match tokio::runtime::Handle::current().block_on(src.send(&s, &said)) {
            Ok(outcome) => match outcome.note {
                Some(how) => text(&format!("Sent to {}, {how}.", s.name), false),
                None => text(&format!("Typed into {}'s window and sent.", s.name), false),
            },
            Err(e) => text(&format!("Not sent to {}: {e}", s.name), true),
        }
    }

    /// Spawns a new interactive session in its own terminal, detached outside seimei's cgroup when permitted.
    fn session_spawn(&self, a: &Value) -> Value {
        let opt = |k: &str| Some(arg(a, k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let raw_cwd = arg(a, "cwd");
        if raw_cwd.trim().is_empty() {
            return text("session_spawn needs cwd.", true);
        }
        let expanded = std::path::PathBuf::from(crate::paths::expand(raw_cwd.trim()));
        let denied = self.pool.denied();
        if crate::permissions::path_denied(&expanded, &denied) {
            return text("Refused: that folder is denied.", true);
        }
        let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if crate::permissions::path_denied(&canon, &denied) {
            return text("Refused: that folder is denied.", true);
        }
        if !canon.is_dir() {
            return text(&format!("No such folder: {}", canon.display()), true);
        }
        let cwd = canon.display().to_string();
        let title = opt("title").unwrap_or_else(|| {
            canon.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "session".into())
        });
        let spec = sessions::SpawnSpec {
            cwd: cwd.clone(),
            harness: opt("harness"),
            model: opt("model"),
            effort: opt("effort"),
            title: Some(title.clone()),
            prompt: opt("prompt"),
        };
        let empty = std::collections::BTreeMap::new();
        let agents = self.pool.agents.get().unwrap_or(&empty);
        let default_cli = seimei_proto::Options::default().cli_path().display().to_string();
        let inner = match sessions::build_spawn_argv(&spec, &default_cli, agents) {
            Ok(v) => v,
            Err(e) => return text(&format!("Could not spawn session: {e}"), true),
        };
        let detach = crate::util::detach_argv("seimei-sessions");
        let full = match sessions::build_terminal_cmd(self.pool.terminal(), &cwd, &title, &inner, &detach) {
            Ok(v) => v,
            Err(e) => return text(&format!("Could not spawn session: {e}"), true),
        };
        match sessions::spawn_detached_argv(&full, &cwd) {
            Ok(pid) => {
                let escaped = if detach.is_empty() { "" } else { ", outside seimei's cgroup" };
                text(&format!("Spawned session \"{title}\" in {cwd} (pid {pid}{escaped})."), false)
            }
            Err(e) => text(&format!("Could not spawn session: {e}"), true),
        }
    }

    /// Cleanly terminates a targeted interactive session by id, pid, name or alias without hanging on terminal close prompts.
    fn session_close(&self, a: &Value) -> Value {
        let key = arg(a, "session");
        if key.trim().is_empty() {
            return text("session_close needs session (id, pid, name or alias).", true);
        }
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&key, &own, Some(&self.pool.aliases)) else {
            return text(&format!("No single running session matches \"{key}\"."), true);
        };
        if own.contains_key(&s.session_id) {
            return text("Refused: cannot close seimei's own session with session_close.", true);
        }
        let pid = match sessions::close_target_pid(&s) {
            Ok(p) => p,
            Err(e) => return text(&format!("Could not close {}: {e}", s.name), true),
        };
        match sessions::terminate_session_pid(pid, flag(&a["force"])) {
            Ok(how) => text(&format!("Closed session \"{}\" (pid {pid}): {how}.", s.name), false),
            Err(e) => text(&format!("Could not close \"{}\" (pid {pid}): {e}", s.name), true),
        }
    }

    /// A running session's last messages, open question and running calls.
    fn session_peek(&self, a: &Value) -> Value {
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&arg(a, "session"), &own, Some(&self.pool.aliases)) else {
            let names: Vec<String> = sessions::all(&own).into_iter().map(|x| x.name).collect();
            return text(&format!("No single running session matches. Running: {}", names.join(", ")), true);
        };
        let count = a.get("count").map_or(Some(3), |c| c.as_i64().or_else(|| arg(a, "count").trim().parse().ok()));
        let Some(count) = count else { return text("count is a number", true) };
        let count = count.clamp(1, 20) as usize;
        let (p, mode, full) = if let Some(src) = sessions::source_for(&s) {
            match src.peek(&s, count) {
                Ok(p) => (p, String::new(), format!("its page in {}", src.app())),
                Err(e) => return text(&format!("Could not read {}: {e}", s.name), true),
            }
        } else {
            let Some(path) = sessions::transcript_of(&s.rec) else {
                return text(&format!("{} has no transcript yet.", s.name), false);
            };
            let mode = sessions::mode_of(&path).map(|m| format!(", mode {m}")).unwrap_or_default();
            (sessions::peek(&path, count), mode, format!("the transcript: {}", path.display()))
        };
        let py = |v: &Value| match v {
            Value::String(x) => x.clone(),
            Value::Null => "None".into(),
            v => v.to_string(),
        };
        let ts = |v: &Value| chars(v.as_str().unwrap_or(""), 19);
        let mut lines = vec![format!(
            "{} [{}, {}{mode}]: {} since {}, last activity {}, in {}; {}",
            s.name,
            s.pid_text(),
            s.kind,
            s.status,
            sessions::ago(s.since),
            sessions::ago(s.active),
            s.cwd,
            s.send_hint(!self.ask)
        )];
        for q in p["questions"].as_array().into_iter().flatten() {
            lines.push(format!(
                "\nOPEN {} (asked {}Z), waiting for an answer in {}:",
                if s.app().is_some() { "question" } else { "AskUserQuestion" },
                ts(&q["asked"]),
                s.app().unwrap_or("the terminal")
            ));
            for item in q["questions"].as_array().into_iter().flatten() {
                let multi = if item["multiSelect"].as_bool().unwrap_or(false) { " (multi-select)" } else { "" };
                lines.push(format!("- {}{multi}", py(&item["question"])));
                for (i, o) in item["options"].as_array().into_iter().flatten().enumerate() {
                    let d = if o.get("description").is_some() { py(&o["description"]) } else { String::new() };
                    lines.push(format!("    {}. {}: {d}", i + 1, py(&o["label"])));
                }
            }
        }
        for c in p["open_calls"].as_array().into_iter().flatten() {
            lines.push(format!("\nStill running: {} since {}Z: {}", py(&c["tool"]), ts(&c["since"]), py(&c["what"])));
        }
        let mut merged: Vec<(String, &str, String)> = vec![];
        for who in ["user", "assistant"] {
            for m in p[who].as_array().into_iter().flatten() {
                merged.push((py(&m[0]), who, py(&m[1])));
            }
        }
        merged.sort();
        let mut recent: Vec<String> = (merged.iter())
            .map(|(t, who, x)| format!("[{who} {}] {x}", t.chars().skip(11).take(8).collect::<String>()))
            .collect();
        if let Some(first) = recent.first_mut() {
            *first = format!("\nRecent messages, oldest first:\n{first}");
        }
        text(&capped(&lines.join("\n"), &recent, &full), false)
    }

    /// Shikigami from the last day, the archived ones, or every one's task metrics.
    fn workers(&self, a: &Value) -> Value {
        if a["metrics"] == true {
            let mut only = None;
            if a["worker"].as_str().is_some_and(|w| !w.is_empty()) {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                only = Some(w.id.clone());
            }
            let rows = self.pool.metrics(&self.cost, &self.worker_events, only.as_deref());
            return text(&crate::metrics::text(&rows), false);
        }
        let archived = a["archived"] == true;
        let rows: Vec<Value> = if archived {
            let mut old: Vec<_> =
                self.pool.all().iter().map(|w| w.rec()).filter(|r| self.pool.archive.worker(r)).collect();
            old.sort_by(|x, y| y.updated.total_cmp(&x.updated));
            old.iter().take(50).map(|r| self.pool.info(r)).collect()
        } else {
            let listing = self.pool.listing();
            (listing["list"].as_array().into_iter().flatten()).filter(|w| w["archived"] != true).cloned().collect()
        };
        if rows.is_empty() {
            return text(if archived { "No archived shikigami." } else { "No shikigami in the last day." }, false);
        }
        let lines: Vec<String> = rows
            .iter()
            .map(|w| {
                let s = |k: &str| w[k].as_str().unwrap_or("").to_string();
                let mut line = format!(
                    "{} ({}): {}, {}, in {}",
                    s("name"),
                    s("id"),
                    s("state"),
                    since(w["updated"].as_f64().unwrap_or(0.0)),
                    s("cwd")
                );
                if let Some(t) = w["worktree"].as_object().filter(|t| t["removed"] != true) {
                    line += &format!(" (worktree on {} of {})", as_text(&t["branch"]), as_text(&t["repo"]));
                }
                if let Some(tn) = w["owner_thread_name"].as_str().filter(|s| !s.is_empty()) {
                    line += &format!(" [thread {tn}]");
                }
                if w["quiet"] == true {
                    line += ", quiet";
                }
                if w["ephemeral"] == true {
                    line += ", ephemeral";
                }
                if !s("summary").is_empty() {
                    line += &format!(": {}", s("summary"));
                }
                line
            })
            .collect();
        text(&lines.join("\n"), false)
    }
}

fn ago(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_refuses_denied_paths_and_symlinks() {
        let base = std::env::temp_dir().join(format!("seimei-share-deny-{}", crate::util::uuid4()));
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let secret = secrets.join("api_key");
        std::fs::write(&secret, "super-secret").unwrap();
        let link = base.join("escape.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let events = EventLog::open(&base.join("events.jsonl")).unwrap();
        let files = Files::new(&base);
        let uploads = Uploads::new(&base);
        let denied = vec![format!("{}/", secrets.display())];

        for (tool, path) in
            [("send_file", &secret), ("show_image", &secret), ("send_file", &link), ("show_image", &link)]
        {
            let res = share(&events, &files, &uploads, &denied, tool, &json!({"path": path}), json!({}));
            assert_eq!(res["isError"], true, "{tool} on {}: {res}", path.display());
            assert!(res["content"][0]["text"].as_str().unwrap().contains("denied"), "{res}");
        }
        assert!(events.after(0).is_empty(), "refused share must not emit chat events");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn watch_tool_gates_prechecked_time_watch_behind_approval_card() {
        let dir = std::env::temp_dir().join(format!("seimei-watch-tool-card-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(Usage::new(&dir, None));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let audit = Arc::new(crate::audit::Audit::new(&dir));
        let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), &dir, &[]));
        let parts = crate::workers::Parts {
            events: events.clone(),
            board: board.clone(),
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit,
            terminal: String::new(),
            plugins,
        };
        let pool = Pool::new(&dir, "default", "test", parts).unwrap();
        let push = Push::new(
            events.clone(),
            None,
            crate::push::Fcm::new(dir.join("fcm.json")),
            crate::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
            crate::push::Apns::new(dir.join("apns")),
        );
        let watches = Arc::new(Watches::new(&dir.join("watches.json"), push.clone(), Box::new(|_| {})));
        let tools = Arc::new(Tools {
            line: Default::default(),
            adopter: Adopter::new(pool.clone(), approvals.clone(), &dir),
            watches: watches.clone(),
            files: pool.files.clone(),
            artifacts: Arc::new(crate::artifacts::Artifacts::new(&dir)),
            uploads: pool.uploads.clone(),
            pool,
            worker_events: Arc::new(WorkerEvents::new(events.clone())),
            events: events.clone(),
            board,
            usage,
            cost: Arc::new(Cost::new(&dir)),
            push,
            secrets: Arc::new(crate::secrets::Secrets::new(&dir, events.clone(), approvals.clone())),
            memory: Arc::new(crate::memory::MemoryIndex::new(dir.join("memory"), dir.join("notes.md"))),
            ask: false,
        });

        let mut sub = events.subscribe();
        let req = |id: i64| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "watch",
                    "arguments": {
                        "action": "add",
                        "trigger": "time",
                        "target": "5m",
                        "every": "5m",
                        "check": "echo healthy",
                        "timeout": 90,
                        "note": "watch health"
                    }
                }
            })
        };

        // Denying the approval card prevents the rule from being added.
        let t1 = tokio::spawn({
            let tools = tools.clone();
            async move { tools.handle(req(1)).await.unwrap() }
        });
        let card1 = loop {
            let ev = sub.recv().await.unwrap();
            if ev["type"] == "approval" {
                break ev;
            }
        };
        assert_eq!(card1["action"], json!("command"));
        assert!(card1["detail"].as_str().unwrap().contains("echo healthy"), "{card1}");
        assert!(approvals.decide(card1["aid"].as_str().unwrap(), false, Some("deny".into()), None));
        let res1 = t1.await.unwrap();
        assert!(res1["result"]["content"][0]["text"].as_str().unwrap().contains("Not added"), "{res1}");
        assert!(watches.rules().is_empty());

        // Approving the card adds the pre-checked rule.
        let t2 = tokio::spawn({
            let tools = tools.clone();
            async move { tools.handle(req(2)).await.unwrap() }
        });
        let card2 = loop {
            let ev = sub.recv().await.unwrap();
            if ev["type"] == "approval" {
                break ev;
            }
        };
        assert!(approvals.decide(card2["aid"].as_str().unwrap(), true, Some("once".into()), None));
        let res2 = t2.await.unwrap();
        assert!(res2["result"]["content"][0]["text"].as_str().unwrap().contains("Added "), "{res2}");
        assert_eq!(watches.rules().len(), 1);
        assert_eq!(watches.rules()[0]["check"], json!("echo healthy"));
        assert_eq!(watches.rules()[0]["timeout"], json!(90));

        // memory_search MCP tool returns ranked hits across memory dir and notes.md.
        std::fs::create_dir_all(dir.join("memory/infra")).unwrap();
        std::fs::write(dir.join("memory/infra/deploy.md"), "# Deploy Pipeline\nRun musl release builds.\n").unwrap();
        std::fs::write(dir.join("notes.md"), "# Notes\nCheck musl target before shipping.\n").unwrap();
        let mem_res = tools
            .clone()
            .handle(json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "memory_search",
                    "arguments": {"query": "musl", "limit": 5}
                }
            }))
            .await
            .unwrap();
        assert_eq!(mem_res["result"]["isError"], json!(false), "{mem_res}");
        let parsed: Value = serde_json::from_str(mem_res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let results = parsed["results"].as_array().unwrap();
        assert_eq!(results.len(), 2, "{parsed}");
        assert!(results.iter().any(|h| h["path"] == "infra/deploy.md" && h["heading"] == "Deploy Pipeline"));
        assert!(results.iter().any(|h| h["path"] == "notes.md" && h["start_line"] == 1));

        let filtered = tools
            .handle(json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "memory_search",
                    "arguments": {"query": "musl", "path_prefix": "infra/"}
                }
            }))
            .await
            .unwrap();
        let parsed_f: Value = serde_json::from_str(filtered["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed_f["results"].as_array().unwrap().len(), 1, "{parsed_f}");
        assert_eq!(parsed_f["results"][0]["path"], json!("infra/deploy.md"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn share_artifact_validates_and_round_trips_events() {
        let base = std::env::temp_dir().join(format!("seimei-artifact-tool-{}", crate::util::uuid4()));
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let secret_html = secrets.join("leak.html");
        std::fs::write(&secret_html, "<p>secret</p>").unwrap();
        let link_html = base.join("link.html");
        std::os::unix::fs::symlink(&secret_html, &link_html).unwrap();

        let log_path = base.join("events.jsonl");
        let events = EventLog::open(&log_path).unwrap();
        let artifacts = Artifacts::new(&base);
        let denied = vec![format!("{}/", secrets.display())];

        // Validation failures must not emit events.
        let bad_svg = base.join("bad.svg");
        std::fs::write(&bad_svg, [0xffu8, 0xfe, 0xfd]).unwrap();
        let big_html = base.join("big.html");
        std::fs::write(&big_html, vec![b'x'; crate::artifacts::MAX_BYTES + 1]).unwrap();
        let bad_cases = [
            json!({"title": "", "kind": "html", "content": "<p>x</p>"}),
            json!({"title": "Bad kind", "kind": "js", "content": "alert(1)"}),
            json!({"title": "Missing body", "kind": "html"}),
            json!({"title": "Both", "kind": "html", "content": "<p>x</p>", "path": "/tmp/a.html"}),
            json!({"title": "Relative", "kind": "html", "path": "relative.html"}),
            json!({"title": "Denied", "kind": "html", "path": secret_html}),
            json!({"title": "Symlink denied", "kind": "html", "path": link_html}),
            json!({"title": "Bad utf8", "kind": "svg", "path": bad_svg}),
            json!({"title": "Too big inline", "kind": "html", "content": "a".repeat(crate::artifacts::MAX_BYTES + 1)}),
            json!({"title": "Too big file", "kind": "html", "path": big_html}),
        ];
        for args in bad_cases {
            let res = share_artifact(&events, &artifacts, &denied, &args, json!({}));
            assert_eq!(res["isError"], true, "expected error for {args}: {res}");
        }
        assert!(events.after(0).is_empty(), "invalid show_artifact calls must not emit events");

        // An event-lane turn moves to chat when an artifact is shown.
        events.set_turn(serde_json::Map::from_iter([
            ("lane".into(), json!("t")),
            ("turn".into(), json!(7)),
            ("why".into(), json!("worker done")),
        ]));
        let html = "<!doctype html><h1>Demo</h1><script>console.log(1)</script>";
        let res = share_artifact(
            &events,
            &artifacts,
            &denied,
            &json!({"title": "Demo Card", "kind": "html", "content": html}),
            json!({}),
        );
        assert_eq!(res["isError"], false, "{res}");

        let svg_path = base.join("chart.svg");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"5\"/></svg>";
        std::fs::write(&svg_path, svg).unwrap();
        let res2 = share_artifact(
            &events,
            &artifacts,
            &denied,
            &json!({"title": "Chart", "kind": "svg", "path": svg_path}),
            json!({"from": "worker-1", "worker": "w1", "lane": "c"}),
        );
        assert_eq!(res2["isError"], false, "{res2}");

        // Re-open the log from disk to verify JSONL persistence round-trip.
        drop(events);
        let reopened = EventLog::open(&log_path).unwrap();
        let all = reopened.after(0);
        assert_eq!(all.len(), 2);
        let e1 = &all[0];
        let aid1 = e1["artifact"].as_str().unwrap();
        assert_eq!(e1["type"], "artifact");
        assert_eq!(e1["title"], "Demo Card");
        assert_eq!(e1["kind"], "html");
        assert_eq!(e1["size"], html.len());
        assert_eq!(e1["url"], format!("/api/artifacts/{aid1}"));
        assert_eq!(e1["lane"], "c");
        assert!(e1["id"].as_i64().unwrap() > 0);
        let (p1, k1) = artifacts.load(aid1).unwrap();
        assert_eq!(k1, "html");
        assert_eq!(std::fs::read_to_string(p1).unwrap(), html);

        let e2 = &all[1];
        let aid2 = e2["artifact"].as_str().unwrap();
        assert_eq!((&e2["type"], &e2["kind"], &e2["from"]), (&json!("artifact"), &json!("svg"), &json!("worker-1")));
        assert_eq!(e2["url"], format!("/api/artifacts/{aid2}"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn peek_log_helpers_recover_reports_past_404_and_deep_tool_tails() {
        let dir = std::env::temp_dir().join(format!("seimei-peek-log-{}", crate::util::uuid4()));
        let workers = dir.join("workers");
        std::fs::create_dir_all(&workers).unwrap();
        let log = workers.join("deadbeef.jsonl");

        // Write an early full report, >550 tool lines, then an upstream 404 stub at the end.
        let mut lines = vec![
            json!({"id": 1, "type": "user", "text": "audit the repo"}).to_string(),
            json!({"id": 2, "type": "assistant", "text": "Full audit report: all checks passed."}).to_string(),
        ];
        for i in 3..560 {
            lines.push(json!({"id": i, "type": "tool", "name": "Read", "summary": format!("file-{i}.rs")}).to_string());
        }
        lines.push(json!({"id": 560, "type": "tool_result", "error": true, "text": "exit 1"}).to_string());
        lines.push(json!({"id": 561, "type": "assistant", "text": "⚠ NOT_FOUND (code 404)"}).to_string());
        std::fs::write(&log, lines.join("\n") + "\n").unwrap();

        assert_eq!(peek_log_last_assistant(&log).as_deref(), Some("Full audit report: all checks passed."));
        let recent = peek_log_recent(&log, 3);
        assert_eq!(recent.len(), 3, "{recent:?}");
        assert!(recent[0].starts_with("[tool] Read: file-559.rs"), "{recent:?}");
        assert_eq!(recent[1], "[tool error] exit 1");
        assert_eq!(recent[2], "[assistant] ⚠ NOT_FOUND (code 404)");

        // Path traversal is refused; valid worker id resolves to workers/<id>.jsonl.
        assert_eq!(safe_worker_log(&dir, "deadbeef"), Some(log));
        assert_eq!(safe_worker_log(&dir, "../deadbeef"), None);
        assert_eq!(safe_worker_log(&dir, "a/b"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handoff_extracts_deduped_edited_files_and_compact_summary() {
        let dir = std::env::temp_dir().join(format!("seimei-handoff-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("w1.jsonl");
        let mut rows = vec![
            json!({"id": 1, "type": "tool", "name": "Read", "summary": "src/ignored.rs"}).to_string(),
            json!({"id": 2, "type": "tool", "name": "Edit", "summary": "src/a.rs"}).to_string(),
            json!({"id": 3, "type": "tool", "name": "Write", "summary": "src/b.rs"}).to_string(),
            json!({"id": 4, "type": "tool", "name": "edit_file", "summary": "src/a.rs"}).to_string(),
        ];
        for i in 0..25 {
            rows.push(
                json!({"id": 10 + i, "type": "tool", "name": "Write", "summary": format!("src/f{i}.rs")}).to_string(),
            );
        }
        std::fs::write(&log, rows.join("\n") + "\n").unwrap();

        let (files, overflow) = edited_files_from_log(&log, HANDOFF_FILES_MAX);
        assert_eq!(files.len(), HANDOFF_FILES_MAX);
        assert_eq!(files[0], "src/a.rs");
        assert_eq!(files[1], "src/b.rs");
        assert!(!files.iter().any(|f| f.contains("ignored")), "{files:?}");
        assert_eq!(overflow, 7);

        let block = format_handoff("scout", "w1", Some(&"R".repeat(HANDOFF_SUMMARY_MAX + 50)), &files, overflow);
        assert!(block.starts_with("## Handoff from scout (w1)\nFinal summary:\n"), "{block}");
        assert!(block.contains("..."), "{block}");
        assert!(block.contains("- src/a.rs\n- src/b.rs"), "{block}");
        assert!(block.contains("- (+7 more)"), "{block}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_summon_schema_uses_neon_guidance_and_drops_haiku_subagent_default() {
        let mut agents = std::collections::BTreeMap::new();
        agents.insert(
            "agy".into(),
            crate::workers::Agent {
                command: "/home/u/.local/bin/agy".into(),
                models: vec![
                    "gemini-4-neon-low".into(),
                    "gemini-4-neon-medium".into(),
                    "gemini-4-neon-high".into(),
                    "gemini-4-neon-xhigh".into(),
                ],
                ..Default::default()
            },
        );
        let spec = summon_spec_with(&[], &agents, Some("acp:agy"));
        let props = &spec["inputSchema"]["properties"];
        let desc = props["model"]["description"].as_str().unwrap_or("");
        assert!(desc.contains("high for ML/kernel/forensics/adversarial gates"), "{desc}");
        assert!(desc.contains("never xhigh on visual or iterative work"), "{desc}");
        assert!(props["subagent_model"].get("default").is_none(), "stale haiku default must be removed");
        assert!(props["subagent_model"].get("enum").is_none(), "stale model enum must be removed on ACP");
        assert_eq!(props["role"]["enum"], json!(["build", "gate"]));
    }

    #[test]
    fn freshness_notice_triggers_on_stale_task_switch_and_three_compactions() {
        assert_eq!(freshness_notice("w", "id1", false, 250_000, 1), None);
        assert_eq!(freshness_notice("w", "id1", true, 150_000, 0), None);
        assert!(
            freshness_notice("w", "id1", true, 210_000, 0)
                .is_some_and(|m| m.contains("switching tasks") && m.contains("rotate=true"))
        );
        assert!(
            freshness_notice("w", "id1", true, 90_000, 1)
                .is_some_and(|m| m.contains("switching tasks") && m.contains("handoff_from=\"id1\""))
        );
        assert!(
            freshness_notice("w", "id1", false, 100_000, 3)
                .is_some_and(|m| m.contains("3 compactions") && m.contains("rotate=true"))
        );
    }

    #[test]
    fn shikigami_spec_gates_message_peer_channel_swarm_tools_and_summon_lists_peer_fields() {
        let without = shikigami_spec(false, false, false);
        let names_without: Vec<&str> =
            without["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(!names_without.contains(&"message_peer"), "{names_without:?}");
        assert!(!names_without.contains(&"broadcast_channel"), "{names_without:?}");
        assert!(!names_without.contains(&"swarm_post"), "{names_without:?}");
        assert!(!names_without.contains(&"swarm_read"), "{names_without:?}");
        assert!(names_without.contains(&"ask"), "{names_without:?}");

        let with_swarm = shikigami_spec(true, false, true);
        let names_with: Vec<&str> =
            with_swarm["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names_with.contains(&"swarm_post"), "{names_with:?}");
        assert!(names_with.contains(&"swarm_read"), "{names_with:?}");
        let mp = with_swarm["tools"].as_array().unwrap().iter().find(|t| t["name"] == "message_peer").unwrap();
        assert_eq!(mp["inputSchema"]["required"], json!(["worker", "text"]));
        assert_eq!(mp["inputSchema"]["properties"]["rotate"]["type"], "boolean");

        // A worker with peers but no swarm or channel gets message_peer and neither swarm nor broadcast tools.
        let peers_only = shikigami_spec(true, false, false);
        let names_po: Vec<&str> =
            peers_only["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names_po.contains(&"message_peer"), "{names_po:?}");
        assert!(!names_po.contains(&"broadcast_channel"), "{names_po:?}");
        assert!(!names_po.contains(&"swarm_post"), "{names_po:?}");

        // A worker in a shared channel gets message_peer and broadcast_channel.
        let with_chan = shikigami_spec(false, true, false);
        let names_chan: Vec<&str> =
            with_chan["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names_chan.contains(&"message_peer"), "{names_chan:?}");
        assert!(names_chan.contains(&"broadcast_channel"), "{names_chan:?}");
        let bc = with_chan["tools"].as_array().unwrap().iter().find(|t| t["name"] == "broadcast_channel").unwrap();
        assert_eq!(bc["inputSchema"]["required"], json!(["channel", "text"]));

        // A swarm member gets the swarm tools but none of the user-direct ones: it talks to the
        // coordinator on the board, never to the user in chat.
        assert!(!names_with.contains(&"ask"), "{names_with:?}");
        assert!(!names_with.contains(&"show_image"), "{names_with:?}");
        assert!(!names_with.contains(&"send_file"), "{names_with:?}");
        assert!(!names_with.contains(&"show_artifact"), "{names_with:?}");
        assert!(names_with.contains(&"board"), "{names_with:?}");
        assert!(names_with.contains(&"after_reboot"), "{names_with:?}");

        let spec = summon_spec(&[], &[]);
        let props = &spec["inputSchema"]["properties"];
        assert_eq!(props["can_message"]["type"], "array");
        assert_eq!(props["max_peer_turns"]["minimum"], 1);
        assert_eq!(props["max_peer_turns"]["maximum"], crate::workers::HARD_MAX_PEER_TURNS);
        assert_eq!(props["channel"]["type"], "string");
        assert_eq!(props["channels"]["type"], "array");
        assert_eq!(props["max_channel_messages"]["minimum"], 1);
        assert_eq!(props["max_channel_messages"]["maximum"], crate::workers::HARD_MAX_CHANNEL_MESSAGES);
    }
}
