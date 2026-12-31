//! Server-driven slash commands: registry, GET /api/commands, and inline execution for /api/send.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::response::Response;
use seimei_core::tasks::{self, NewTask};
use seimei_core::threads::{CreateThread, ProjectThread, UpdateThread};
use seimei_core::util::{as_text, chars, now};
use seimei_core::workers::first_line;
use serde_json::{Value, json};

use crate::{App, ok, skills};

/// One registered slash command exposed by GET /api/commands and handled in /api/send.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
}

/// Ordered list of all v1 server-driven slash commands.
pub const COMMANDS: &[Spec] = &[
    Spec { name: "new", args: "", summary: "Start a fresh session with recap and recent messages" },
    Spec { name: "compact", args: "", summary: "Compact dispatcher context now" },
    Spec { name: "stop", args: "[worker]", summary: "Stop the active turn, or a named shikigami" },
    Spec { name: "model", args: "[name]", summary: "Show or switch the dispatcher model or effort" },
    Spec { name: "task", args: "<title>", summary: "Add an open task to the Tasks board" },
    Spec { name: "thread", args: "<name>", summary: "Create a project thread" },
    Spec { name: "usage", args: "", summary: "Show today's usage, quota, and cache hit rate" },
    Spec { name: "workers", args: "", summary: "List active and recent shikigami" },
    Spec { name: "watches", args: "", summary: "List active watch rules" },
    Spec { name: "help", args: "", summary: "List available slash commands" },
];

/// A parsed skill slash command: its name, canonical SKILL.md path, and trailing prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillInvocation {
    pub name: String,
    pub path: PathBuf,
    pub args: String,
}

/// JSON array of registered built-in commands and discovered skills for GET /api/commands and bootstrap payloads.
pub fn list_json() -> Value {
    list_json_at(None)
}

/// JSON array for a workspace cwd: built-ins first, then skills sorted by name.
pub fn list_json_at(cwd: Option<&Path>) -> Value {
    let mut items: Vec<Value> = COMMANDS
        .iter()
        .map(|c| json!({"name": c.name, "args": c.args, "summary": c.summary, "kind": "builtin"}))
        .collect();
    for s in skills::discover(cwd) {
        items.push(json!({"name": s.name, "args": "[prompt]", "summary": s.summary, "kind": "skill"}));
    }
    Value::Array(items)
}

/// GET /api/commands: the server's registered slash commands and skills, optionally scoped by `?thread=<id>`.
pub async fn list(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let thread_cwd = q
        .get("thread")
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .and_then(|id| app.threads.get(id))
        .map(|t| PathBuf::from(t.cwd()));
    let cwd = thread_cwd.unwrap_or_else(|| app.dispatcher.config().cwd);
    ok(list_json_at(Some(&cwd)))
}

/// Whether a slash token is one of the built-in server commands.
pub(crate) fn is_builtin(name: &str) -> bool {
    COMMANDS.iter().any(|c| c.name.eq_ignore_ascii_case(name))
}

/// Parses a message if it starts with a known `/command`; unknown prefixes like `/root/seimei` return None.
pub fn parse(text: &str) -> Option<(&'static str, &str)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    let (raw_cmd, raw_arg) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    if raw_cmd.is_empty() {
        return None;
    }
    let spec = COMMANDS.iter().find(|c| c.name.eq_ignore_ascii_case(raw_cmd))?;
    Some((spec.name, raw_arg))
}

/// Parses `/<skill-name> [args]` against discovered skills for cwd; unmatched or path-like text returns None.
pub fn parse_skill(text: &str, cwd: Option<&Path>) -> Option<SkillInvocation> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    let (raw_name, raw_arg) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    if raw_name.is_empty() {
        return None;
    }
    let skill = skills::discover(cwd).into_iter().find(|s| s.name.eq_ignore_ascii_case(raw_name))?;
    Some(SkillInvocation { name: skill.name, path: skill.path, args: raw_arg.to_string() })
}

/// The agent prompt for a skill invocation, instructing it to read and follow the resolved SKILL.md.
pub fn skill_prompt(inv: &SkillInvocation) -> String {
    let header = format!("[skill: /{} - read and follow {}]", inv.name, inv.path.display());
    if inv.args.is_empty() { header } else { format!("{header}\n\n{}", inv.args) }
}

/// Runs a parsed slash command directly on the server and returns its inline markdown reply.
pub async fn run(app: &Arc<App>, name: &'static str, arg: &str) -> String {
    match name {
        "new" => cmd_new(app).await,
        "compact" => cmd_compact(app).await,
        "stop" => cmd_stop(app, arg).await,
        "model" => cmd_model(app, arg).await,
        "task" => cmd_task(app, arg),
        "thread" => cmd_thread(app, arg).await,
        "usage" => cmd_usage(app).await,
        "workers" => cmd_workers(app),
        "watches" => cmd_watches(app),
        "help" => cmd_help(Some(&app.dispatcher.config().cwd)),
        _ => format!("Unknown command `/{name}`. Run `/help` to list available commands."),
    }
}

/// Runs a parsed slash command inside a project thread, scoping `/new`, `/compact`, `/stop`, `/model`, and `/task` to it.
pub async fn run_thread(app: &Arc<App>, t: &Arc<ProjectThread>, name: &'static str, arg: &str) -> String {
    match name {
        "new" => match t.dispatcher.rollover().await {
            Ok(msg) => msg,
            Err(why) => format!("Could not start a fresh session: {why}."),
        },
        "compact" => match t.dispatcher.compact().await {
            Ok(msg) => msg,
            Err(why) => format!("Could not compact: {why}."),
        },
        "stop" => {
            if !arg.trim().is_empty() {
                return cmd_stop(app, arg).await;
            }
            let was_busy = t.dispatcher.busy();
            let queued = t.dispatcher.queued_count.load(std::sync::atomic::Ordering::Relaxed);
            t.dispatcher.interrupt();
            if was_busy || queued > 0 { "Stopping the active turn.".into() } else { "Thread is already idle.".into() }
        }
        "model" => cmd_thread_model(app, t, arg).await,
        "task" => cmd_task_in(app, arg, &t.project()),
        "thread" => "Create project threads from Main or the sidebar `+` button (hierarchy depth <= 2).".into(),
        "help" => cmd_help(Some(Path::new(&t.cwd()))),
        _ => run(app, name, arg).await,
    }
}

enum ModelArg {
    Reply(String),
    Switch(Option<String>, Option<String>),
}

fn parse_model_arg(disp: &seimei_core::dispatcher::Dispatcher, label: &str, arg: &str) -> ModelArg {
    let (current_model, current_effort) = disp.current_model();
    let models = disp.available_models();
    let efforts = disp.available_efforts();
    let harness = disp.config().harness;

    let arg = arg.trim();
    if arg.is_empty() {
        let effort_shown = current_effort.as_deref().unwrap_or("default");
        let mut lines =
            vec![format!("{label} model: `{current_model}` | effort: `{effort_shown}` (harness: `{harness}`)")];
        if !models.is_empty() {
            let list: Vec<String> = models.iter().map(|m| format!("`{m}`")).collect();
            lines.push(format!("Models: {}", list.join(", ")));
        }
        if !efforts.is_empty() {
            let list: Vec<String> = efforts.iter().map(|e| format!("`{e}`")).collect();
            lines.push(format!("Efforts: {}", list.join(", ")));
            lines.push("Switch with `/model <name>`, `/model <effort>`, or `/model <name> <effort>`.".into());
        } else if !models.is_empty() {
            lines.push("Switch with `/model <name>`.".into());
        }
        return ModelArg::Reply(lines.join("\n"));
    }
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.len() > 2 {
        return ModelArg::Reply(model_usage(&models, efforts));
    }
    let mut chosen_model: Option<String> = None;
    let mut chosen_effort: Option<String> = None;
    for raw in tokens {
        if let Some(e) = raw.strip_prefix("effort=") {
            if let Some(matched) = efforts.iter().find(|x| x.eq_ignore_ascii_case(e)) {
                if chosen_effort.is_some() {
                    return ModelArg::Reply(model_usage(&models, efforts));
                }
                chosen_effort = Some((*matched).to_string());
                continue;
            }
            return ModelArg::Reply(format!("Unknown effort `{e}`.\n{}", model_usage(&models, efforts)));
        }
        if let Some(m) = models.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if chosen_model.is_some() {
                return ModelArg::Reply(model_usage(&models, efforts));
            }
            chosen_model = Some(m.clone());
            continue;
        }
        if let Some(e) = efforts.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if chosen_effort.is_some() {
                return ModelArg::Reply(model_usage(&models, efforts));
            }
            chosen_effort = Some((*e).to_string());
            continue;
        }
        return ModelArg::Reply(format!("Unknown model or effort `{raw}`.\n{}", model_usage(&models, efforts)));
    }
    ModelArg::Switch(chosen_model, chosen_effort)
}

async fn cmd_thread_model(app: &Arc<App>, t: &Arc<ProjectThread>, arg: &str) -> String {
    let (model, effort) = match parse_model_arg(&t.dispatcher, "Thread", arg) {
        ModelArg::Reply(s) => return s,
        ModelArg::Switch(m, e) => (m, e),
    };
    let patch = UpdateThread { model, effort: effort.map(Some), ..UpdateThread::default() };
    match app.threads.update(&t.id, patch).await {
        Ok(updated) => {
            let (m, e) = updated.dispatcher.current_model();
            format!("Updated thread: model `{m}`, effort `{}`.", e.as_deref().unwrap_or("default"))
        }
        Err(why) => format!("Could not switch model: {why}."),
    }
}

async fn cmd_new(app: &Arc<App>) -> String {
    match app.dispatcher.rollover().await {
        Ok(msg) => msg,
        Err(why) => format!("Could not start a fresh session: {why}."),
    }
}

async fn cmd_compact(app: &Arc<App>) -> String {
    match app.dispatcher.compact().await {
        Ok(msg) => msg,
        Err(why) => format!("Could not compact: {why}."),
    }
}

async fn cmd_stop(app: &Arc<App>, arg: &str) -> String {
    let target = arg.trim();
    if target.is_empty() {
        let was_busy = app.dispatcher.busy();
        let queued = app.dispatcher.queued_count.load(std::sync::atomic::Ordering::Relaxed);
        app.dispatcher.interrupt();
        return if was_busy || queued > 0 {
            "Stopping the active dispatcher turn.".into()
        } else {
            "Dispatcher is already idle.".into()
        };
    }
    let worker = app
        .pool
        .find(target)
        .or_else(|| app.pool.newest_first().into_iter().find(|w| w.name().eq_ignore_ascii_case(target)));
    let Some(w) = worker else {
        return format!("No shikigami named `{target}`. Run `/workers` to see active and recent shikigami.");
    };
    let state = w.state();
    if matches!(state.as_str(), "done" | "failed" | "stopped" | "interrupted" | "released") {
        return format!("Shikigami `{}` (`{}`) is already **{state}**.", w.name(), w.id);
    }
    w.stop().await;
    format!("Stopped shikigami `{}` (`{}`).", w.name(), w.id)
}

async fn cmd_model(app: &Arc<App>, arg: &str) -> String {
    let (model, effort) = match parse_model_arg(&app.dispatcher, "Dispatcher", arg) {
        ModelArg::Reply(s) => return s,
        ModelArg::Switch(m, e) => (m, e),
    };
    match app.dispatcher.tune(model, effort).await {
        Ok(msg) => msg,
        Err(why) => format!("Could not switch model: {why}."),
    }
}

fn model_usage(models: &[String], efforts: &[&str]) -> String {
    let mut parts = vec!["Usage: `/model [name] [effort]`.".to_string()];
    if !models.is_empty() {
        let list: Vec<String> = models.iter().map(|m| format!("`{m}`")).collect();
        parts.push(format!("Models: {}", list.join(", ")));
    }
    if !efforts.is_empty() {
        let list: Vec<String> = efforts.iter().map(|e| format!("`{e}`")).collect();
        parts.push(format!("Efforts: {}", list.join(", ")));
    }
    parts.join("\n")
}

fn cmd_task(app: &Arc<App>, arg: &str) -> String {
    cmd_task_in(app, arg, "general")
}

fn cmd_task_in(app: &Arc<App>, arg: &str, project: &str) -> String {
    let title = arg.trim();
    if title.is_empty() {
        return "Usage: `/task <title>` - add an open task to the Tasks board.".into();
    }
    let proj = if project.trim().is_empty() { "general" } else { project.trim() };
    let mut board = app.board.lock().unwrap();
    match board.add(NewTask::new(title, proj, tasks::YOU)) {
        Ok(t) => format!("Added task **{}**: {} (project: `{}`)", t.id, t.title, t.project),
        Err(e) => format!("Could not add task: {e}"),
    }
}

async fn cmd_thread(app: &Arc<App>, arg: &str) -> String {
    let name = arg.trim();
    if name.is_empty() {
        return "Usage: `/thread <name>` - create a project thread.".into();
    }
    let req = CreateThread { name: name.to_string(), ..CreateThread::default() };
    match app.threads.create(req) {
        Ok(t) => {
            format!(
                "Created project thread **{}** (`{}`, project `{}`)\nOpen from the sidebar or `#thread={}`.",
                t.name(),
                t.id,
                t.project(),
                t.id
            )
        }
        Err(e) => format!("Could not create project thread: {e}"),
    }
}

async fn cmd_usage(app: &Arc<App>) -> String {
    let _ = app.usage.refresh_agy(60.0).await;
    let snap = app.usage.snapshot();
    let mut lines = vec![];
    let at = now();

    // Quota windows per harness from the live usage snapshot.
    if let Some(by) = snap["by_harness"].as_object() {
        for (key, h) in by {
            let Some(windows) = h["windows"].as_object().filter(|w| !w.is_empty()) else { continue };
            let title = h["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(key);
            let mut bits = vec![];
            for (wkey, w) in windows {
                let Some(util) = w["utilization"].as_f64() else { continue };
                let label = short_window(wkey, w);
                let pct = (util * 100.0).round() as i64;
                let reset = w["resets_at"]
                    .as_f64()
                    .filter(|&r| r > at)
                    .map(|r| format!(" ({})", fmt_span(r - at)))
                    .unwrap_or_default();
                bits.push(format!("{label}: **{pct}%**{reset}"));
            }
            if !bits.is_empty() {
                lines.push(format!("Quota ({title}): {}", bits.join(" | ")));
            }
        }
    }

    // Today's tokens and cache hit rate from usage state (`today.sessions`).
    let (mut input, mut output, mut cache_read, mut cache_write, mut turns) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut sessions = 0usize;
    if let Some(map) = snap["today"]["sessions"].as_object() {
        for s in map.values() {
            let s_in = s["input"].as_u64().unwrap_or(0);
            let s_out = s["output"].as_u64().unwrap_or(0);
            let s_cr = s["cache_read"].as_u64().unwrap_or(0);
            let s_cw = s["cache_write"].as_u64().unwrap_or(0);
            let s_t = s["turns"].as_u64().unwrap_or(0);
            if s_in + s_out + s_cr + s_cw + s_t > 0 {
                sessions += 1;
            }
            input += s_in;
            output += s_out;
            cache_read += s_cr;
            cache_write += s_cw;
            turns += s_t;
        }
    }

    let total_in = input + cache_read + cache_write;
    if total_in + output > 0 || turns > 0 {
        let hit_pct = if total_in > 0 { (cache_read as f64 / total_in as f64) * 100.0 } else { 0.0 };
        let mut today_line = format!(
            "Today: {} in ({} cached, {:.1}% cache hit) | {} out",
            fmt_tokens(total_in),
            fmt_tokens(cache_read),
            hit_pct,
            fmt_tokens(output),
        );
        if turns > 0 {
            today_line += &format!(" | {turns} turns across {sessions} session(s)");
        }
        lines.push(today_line);
    }

    if lines.is_empty() {
        return "No usage recorded today yet.".into();
    }
    lines.join("\n")
}

fn short_window(key: &str, w: &Value) -> String {
    if let Some(label) = w["label"].as_str().filter(|s| !s.is_empty()) {
        return label.to_string();
    }
    match key {
        "five_hour" => "5h".into(),
        "seven_day" => "7d".into(),
        "seven_day_opus" => "7d opus".into(),
        "seven_day_sonnet" => "7d sonnet".into(),
        other => other.replace('_', " "),
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn fmt_span(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let days = total / 86400;
    let hours = (total % 86400) / 3600;
    let mins = (total % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{}m", mins.max(1))
    }
}

fn cmd_workers(app: &Arc<App>) -> String {
    let all = app.pool.newest_first();
    let mut active = vec![];
    let mut recent = vec![];
    for w in all {
        let rec = w.rec();
        if app.pool.archive.worker(&rec) {
            continue;
        }
        let state = rec.state.as_str();
        if matches!(state, "starting" | "running" | "asking" | "laptop") {
            active.push((w, rec));
        } else {
            recent.push((w, rec));
        }
    }
    if active.is_empty() && recent.is_empty() {
        return "No active or recent shikigami.".into();
    }
    let mut shown: Vec<_> = active.into_iter().collect();
    let remaining = 12usize.saturating_sub(shown.len());
    shown.extend(recent.into_iter().take(remaining));

    let mut lines = vec![format!("Shikigami ({}):", shown.len())];
    for (w, rec) in shown {
        let model = if rec.model.is_empty() {
            String::new()
        } else if let Some(e) = rec.effort.as_deref().filter(|s| !s.is_empty()) {
            format!(" ({}/{e})", rec.model)
        } else {
            format!(" ({})", rec.model)
        };
        let task = first_line(&rec.task, 80);
        let suffix = if task.is_empty() { String::new() } else { format!(" - {task}") };
        lines.push(format!("- `{}` (`{}`) - **{}**{model}{suffix}", w.name(), w.id, rec.state));
    }
    lines.join("\n")
}

fn cmd_watches(app: &Arc<App>) -> String {
    let rows = app.watches.rows();
    if rows.is_empty() {
        return "No active watch rules.".into();
    }
    let mut lines = vec![format!("Active watches ({}):", rows.len())];
    for r in rows.iter().take(20) {
        let id = as_text(&r["id"]);
        let group = as_text(&r["group"]);
        let title = chars(&as_text(&r["title"]), 100);
        let every = r["every"].as_str().filter(|s| !s.is_empty());
        let kind = match every {
            Some(e) => format!("{group}, every {e}"),
            None => group,
        };
        let sub = chars(&as_text(&r["sub"]), 60);
        let detail = if sub.is_empty() || sub == title { String::new() } else { format!(" ({sub})") };
        lines.push(format!("- `{id}` ({kind}) - {title}{detail}"));
    }
    if rows.len() > 20 {
        lines.push(format!("... and {} more.", rows.len() - 20));
    }
    lines.join("\n")
}

fn cmd_help(cwd: Option<&Path>) -> String {
    let mut lines = vec!["Available slash commands:".to_string()];
    for c in COMMANDS {
        let usage = if c.args.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.args) };
        lines.push(format!("- `{usage}` - {}", c.summary));
    }
    let found = skills::discover(cwd);
    if !found.is_empty() {
        lines.push("Skills:".into());
        for s in found {
            if s.summary.is_empty() {
                lines.push(format!("- `/{}`", s.name));
            } else {
                lines.push(format!("- `/{}` - {}", s.name, s.summary));
            }
        }
    }
    lines.join("\n")
}
