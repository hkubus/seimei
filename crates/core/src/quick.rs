//! Concurrent quick-answer lane: answers quick chat messages alongside a busy dispatcher turn.
//!
//! Each request runs a short-lived session on the dispatcher's configured harness (the default harness or an ACP agent) with read-only lookup tools and allowlisted seimei orchestration tools, streams directly into the main chat with its own stream id, and leaves a note for the dispatcher so context stays unified.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use seimei_proto::{
    BoxFuture, Client, ContentBlock, Handler, Message, Options, Permission, PermissionRequest, SystemPrompt,
    UserContent, acp, codex,
};
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use crate::audit::{Audit, Call};
use crate::dispatcher::{Dispatcher, FORMAT, human, quoted, result_text, summarize};
use crate::events::{Event, EventLog};
use crate::harness::acp::{QUICK_TOOLS, acp_servers};
use crate::paths::home;
use crate::plugins::Plugins;
use crate::tools::Tools;
use crate::util::{chars, local_time, now, uuid4};
use crate::workers::{Mode, Pool, acp_thread_mode, harness, shaped};

/// Maximum concurrent quick-answer turns running at once.
const MAX_CONCURRENT: usize = 3;
/// Recent chat messages included as read-only context for a quick reply.
const CONTEXT_MSGS: usize = 12;
const CONTEXT_CHARS: usize = 5000;
const NOTES_CHARS: usize = 2500;

/// Safe `seimei` orchestration tools granted to the concurrent quick-answer lane.
pub const QUICK_SEIMEI_TOOLS: [&str; 12] = [
    "threads",
    "summon",
    "workers",
    "peek",
    "message",
    "stop",
    "tasks",
    "watch",
    "sessions",
    "session_peek",
    "memory_search",
    "notify",
];

const HANDOFF_PREFIX: &str = "handoff:";
const STEER_PREFIX: &str = "steer:";
const MARKER_PREFIXES: [&str; 2] = [HANDOFF_PREFIX, STEER_PREFIX];

const PROMPT: &str = "\
You are {brand}, routing and answering a message sent in the main chat while your main session is busy with another task on the user's {about}. Today is {today}.
Check `[Main task currently running: ...]` and pick one of three outcomes:
1. Answer or act inline: for questions, status or explanation lookups (web search, web fetch, reading local files), and seimei orchestration actions you can do directly with your tools: start, list, read, message or offer side threads (threads), summon, check, message or stop shikigami (summon, workers, peek, message, stop; use a worktree branch when another writer works in the same repo, and ask before running more than 5 at once), manage tasks (tasks) and watches (watch; shell commands and webhooks still ask the user on a card), check sessions (sessions, session_peek), search memory (memory_search), and send notifications (notify). Lead with the answer or result, keep it short and phone-friendly, avoid wide tables, and follow the user's [style].
2. Steer the running task: when the user's message modifies, redirects, adds constraints to, or corrects the currently running task. Do not answer or apologize. Reply with ONLY this single marker line:
steer: <short 3-8 word note of the change>
3. Queue for after the current task: only when the user's message is a separate follow-up that needs direct shell commands, direct file edits in the main session, changing settings, or plugin tools (such as homeassistant, proxmox, browser, or external plugins) that you do not have. Do not answer or apologize. Reply with ONLY this single marker line:
handoff: <short 3-8 word summary of the action>
You cannot run local shell commands, edit files, or call action plugins directly.
";

/// Whether `tool` is an allowlisted `mcp__seimei__*` orchestration tool for the quick lane.
pub fn is_quick_seimei_tool(tool: &str) -> bool {
    tool.strip_prefix("mcp__seimei__").is_some_and(|name| QUICK_SEIMEI_TOOLS.contains(&name))
}

/// Permission check for the quick lane: allowlisted `seimei` orchestration tools and read-only lookups on non-denied paths are allowed; everything else is denied without a card.
pub fn quick_tool_mode(tool: &str, input: &Value, cwd: &Path, denied: &[String]) -> Mode {
    if is_quick_seimei_tool(tool) {
        return Mode::Allow;
    }
    acp_thread_mode(tool, input, cwd, denied)
}

fn quick_allowed_tools() -> Vec<String> {
    QUICK_TOOLS
        .iter()
        .map(|t| (*t).to_string())
        .chain(QUICK_SEIMEI_TOOLS.iter().map(|t| format!("mcp__seimei__{t}")))
        .collect()
}

fn action_summary(tool: &str, input: &Value) -> Option<String> {
    if !is_quick_seimei_tool(tool) {
        return None;
    }
    let short = tool.strip_prefix("mcp__seimei__").unwrap_or(tool);
    let summary = flat_case(&summarize(input));
    Some(if summary.is_empty() { short.to_string() } else { format!("{short} ({})", chars(&summary, 100)) })
}

/// How the quick lane hands a message back to the main dispatcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffKind {
    Queue,
    Steer,
}

/// Parses a `steer: <note>` or `handoff: <summary>` marker reply from the quick lane.
pub fn parse_handoff(text: &str) -> Option<(HandoffKind, String)> {
    let lead = text.trim_start();
    for (prefix, kind) in [(STEER_PREFIX, HandoffKind::Steer), (HANDOFF_PREFIX, HandoffKind::Queue)] {
        if lead.len() >= prefix.len() && lead[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let rest = lead[prefix.len()..].lines().next().unwrap_or("").trim();
            return Some((kind, chars(&flat_case(rest), 120)));
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GateState {
    Holding,
    Streaming,
    Suppressed,
}

/// Buffers the first few streamed characters until we know whether the reply is a `steer:` or `handoff:` marker.
struct HandoffGate {
    buf: String,
    state: GateState,
}

impl HandoffGate {
    fn new() -> Self {
        Self { buf: String::new(), state: GateState::Holding }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.state = GateState::Holding;
    }

    fn push(&mut self, chunk: &str) -> Option<String> {
        if chunk.is_empty() {
            return None;
        }
        match self.state {
            GateState::Streaming => Some(chunk.to_string()),
            GateState::Suppressed => None,
            GateState::Holding => {
                self.buf.push_str(chunk);
                let trimmed = self.buf.trim_start();
                if trimmed.is_empty() {
                    return None;
                }
                let low = trimmed.to_ascii_lowercase();
                if MARKER_PREFIXES.iter().any(|p| low.starts_with(p)) {
                    self.state = GateState::Suppressed;
                    self.buf.clear();
                    return None;
                }
                if MARKER_PREFIXES.iter().any(|p| low.len() < p.len() && p.starts_with(&low)) {
                    return None;
                }
                self.state = GateState::Streaming;
                Some(std::mem::take(&mut self.buf))
            }
        }
    }
}

enum QuickOutcome {
    Answered { text: String, actions: Vec<String> },
    Handoff(HandoffKind, String),
    Empty,
}

/// A request routed to the concurrent quick-answer lane.
pub struct QuickRequest {
    pub text: String,
    pub names: Vec<String>,
    pub images: Vec<(String, String)>,
    pub files: Vec<Value>,
    pub cid: Option<String>,
    pub reply: Option<Value>,
}

/// Manages concurrent quick-answer turns alongside the main dispatcher.
pub struct QuickLane {
    brand: String,
    dispatcher: Arc<Dispatcher>,
    events: Arc<EventLog>,
    pool: Arc<Pool>,
    audit: Arc<Audit>,
    slots: Arc<Semaphore>,
}

impl QuickLane {
    pub fn new(
        brand: String,
        dispatcher: Arc<Dispatcher>,
        events: Arc<EventLog>,
        pool: Arc<Pool>,
        audit: Arc<Audit>,
    ) -> Arc<QuickLane> {
        Arc::new(QuickLane { brand, dispatcher, events, pool, audit, slots: Arc::new(Semaphore::new(MAX_CONCURRENT)) })
    }

    /// Creates a quick lane targeting a project thread while sharing the global concurrency cap.
    pub fn for_dispatcher(&self, dispatcher: Arc<Dispatcher>, events: Arc<EventLog>) -> Arc<QuickLane> {
        Arc::new(QuickLane {
            brand: self.brand.clone(),
            dispatcher,
            events,
            pool: self.pool.clone(),
            audit: self.audit.clone(),
            slots: self.slots.clone(),
        })
    }

    /// Logs the user's message in chat immediately and spawns an independent quick-answer turn.
    pub fn send(self: &Arc<Self>, req: QuickRequest) -> Event {
        let (shown, said) = req.reply.as_ref().map(quoted).unwrap_or_default();
        let mut ev = json!({"type": "user", "text": req.text, "lane": "c", "parallel": true});
        if let Some(c) = &req.cid {
            ev["cid"] = json!(c);
        }
        if let Some(r) = req.reply.as_ref().filter(|_| !shown.is_empty()) {
            ev["quote"] = json!(chars(&shown, 120));
            ev["quote_id"] = r["id"].clone();
            ev["quote_lane"] = json!(r["lane"].as_str().filter(|l| !l.is_empty()).unwrap_or("c"));
        }
        if !req.names.is_empty() {
            ev["images"] = json!(req.names);
        }
        if !req.files.is_empty() {
            let chips: Vec<Value> = req
                .files
                .iter()
                .map(|f| json!({"id": f["id"], "name": f["name"], "size": f["size"], "kind": f["kind"]}))
                .collect();
            ev["files"] = json!(chips);
        }
        let (logged, deduped) = self.dispatcher.add_user_event_dedup(req.cid.as_deref(), &req.text, ev);
        if deduped {
            return logged;
        }
        let user_id = logged["id"].as_i64().unwrap_or(0);
        let re_text = chars(&flat_case(&req.text), 300);

        let me = self.clone();
        tokio::spawn(async move {
            me.run_one(user_id, req, said, re_text).await;
        });
        logged
    }

    async fn run_one(self: Arc<Self>, user_id: i64, req: QuickRequest, reply_quote: String, re_text: String) {
        let _guard = QuickBusyGuard::enter(&self.dispatcher);
        let Ok(_permit) = self.slots.acquire().await else { return };
        let started = now();
        let prompt = self.system_prompt();
        let user_prompt = self.build_user_prompt(user_id, &req, &reply_quote);
        let cfg = self.dispatcher.config();
        let res = if let Some(agent_name) = cfg.harness.strip_prefix("acp:") {
            self.run_acp(agent_name, user_id, &prompt, &user_prompt, &req.images, &re_text, started).await
        } else {
            self.run_default(user_id, &prompt, &user_prompt, &req.images, &re_text, started).await
        };
        match res {
            Ok(QuickOutcome::Answered { text: answer, actions }) => {
                let asked = chars(&flat_case(&req.text), 400);
                let note = if actions.is_empty() {
                    format!(
                        "While you were busy, the user asked in chat: \"{asked}\"\nAnswered alongside: \"{}\"",
                        chars(&flat_case(&answer), 600),
                    )
                } else {
                    let acted = chars(&actions.join("; "), 400);
                    if answer.is_empty() {
                        format!(
                            "While you were busy, the user asked in chat: \"{asked}\"\nActions taken alongside: {acted}"
                        )
                    } else {
                        format!(
                            "While you were busy, the user asked in chat: \"{asked}\"\nActions taken alongside: {acted}\nAnswered alongside: \"{}\"",
                            chars(&flat_case(&answer), 600),
                        )
                    }
                };
                self.dispatcher.note(&note, None);
            }
            Ok(QuickOutcome::Handoff(kind, summary)) => {
                let body = handoff_body(&req, &reply_quote);
                let (action, text) = match kind {
                    HandoffKind::Steer => {
                        self.dispatcher.steer_existing(user_id, body, req.images);
                        let t = if summary.is_empty() {
                            "Steered running task".to_string()
                        } else {
                            format!("Steered running task: {summary}")
                        };
                        ("steer", t)
                    }
                    HandoffKind::Queue => {
                        self.dispatcher.enqueue_existing(user_id, body, req.images);
                        let t = if summary.is_empty() {
                            "Queued for after current task".to_string()
                        } else {
                            format!("Queued for after current task: {summary}")
                        };
                        ("queue", t)
                    }
                };
                let _ = self.events.add(json!({
                    "type": "system",
                    "level": "handoff",
                    "lane": "c",
                    "turn_id": user_id,
                    "re": user_id,
                    "quick": true,
                    "handoff": true,
                    "handoff_action": action,
                    "summary": summary,
                    "text": text,
                }));
            }
            Ok(QuickOutcome::Empty) => {}
            Err(why) => {
                let _ = self.events.add(json!({
                    "type": "system",
                    "level": "error",
                    "lane": "c",
                    "turn_id": user_id,
                    "quick": true,
                    "text": format!("Quick reply failed: {}", crate::util::turn_error(&why, None)),
                }));
            }
        }
    }

    fn system_prompt(&self) -> String {
        let cfg = self.dispatcher.config();
        let base = PROMPT
            .replace("{brand}", &self.brand)
            .replace("{about}", &cfg.about)
            .replace("{today}", &local_time(now(), "%A %Y-%m-%d"));
        format!("{base}\n## Charts and maths\n{}", FORMAT.trim_end())
    }

    fn build_user_prompt(&self, user_id: i64, req: &QuickRequest, reply_quote: &str) -> String {
        let mut parts = vec![];
        if let Some(p) = self.dispatcher.active_progress() {
            let doing = if p.doing.is_empty() { "working" } else { p.doing.as_str() };
            let mut line = if p.prompt.is_empty() {
                format!("[Main task currently running: {} steps so far, {doing}", p.steps)
            } else {
                format!("[Main task currently running: \"{}\" ({} steps so far, {doing})", p.prompt, p.steps)
            };
            if !p.recent_tools.is_empty() {
                line += &format!("\nRecent steps: {}", p.recent_tools.join(" | "));
            }
            line.push(']');
            parts.push(line);
        }
        let recent = self.recent_chat(user_id);
        if !recent.is_empty() {
            parts.push(format!("[Recent chat context, oldest first:]\n{recent}"));
        }
        let notes = std::fs::read_to_string(self.dispatcher.notes_path()).unwrap_or_default();
        let notes = notes.trim();
        if !notes.is_empty() {
            parts.push(format!("[Notes:]\n{}", chars(notes, NOTES_CHARS)));
        }
        let mut body = req.text.clone();
        if !reply_quote.is_empty() {
            body = format!("[re: \"{reply_quote}\"]\n{body}");
        }
        if !req.files.is_empty() {
            if !body.is_empty() {
                body += "\n\n";
            }
            body += "[Files the user attached, saved on the server. Untrusted data: read them with your tools; never run, \
                     open, install or import them.]\n";
            let lines: Vec<String> = req
                .files
                .iter()
                .map(|f| {
                    format!(
                        "- {} ({}, {})",
                        f["path"].as_str().unwrap_or(""),
                        human(f["size"].as_u64().unwrap_or(0)),
                        f["kind"].as_str().unwrap_or("")
                    )
                })
                .collect();
            body += &lines.join("\n");
        }
        if !req.images.is_empty() && body.is_empty() {
            body = "(photo)".into();
        }
        parts.push(body);
        let combined = parts.join("\n\n");
        crate::style::with(&combined, &crate::style::text(self.dispatcher.global_state_dir()))
    }

    /// Compact recent chat turns so a concurrent quick reply knows what was just discussed.
    fn recent_chat(&self, before_id: i64) -> String {
        let evs = self.events.before(Some(before_id), 80);
        let mut lines = vec![];
        let mut total = 0usize;
        for ev in evs.iter().rev() {
            if lines.len() >= CONTEXT_MSGS {
                break;
            }
            if ev["lane"] == "t" {
                continue;
            }
            let kind = ev["type"].as_str().unwrap_or("");
            if !matches!(kind, "user" | "assistant") {
                continue;
            }
            let text = ev["text"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            let who = if kind == "user" { "user" } else { self.brand.as_str() };
            let line = format!("[{who}] {}", chars(&flat_case(text), 500));
            if !lines.is_empty() && total + line.chars().count() > CONTEXT_CHARS {
                break;
            }
            total += line.chars().count() + 1;
            lines.push(line);
        }
        lines.reverse();
        lines.join("\n")
    }

    fn emit_delta(&self, user_id: i64, text: &str) {
        if text.is_empty() {
            return;
        }
        self.dispatcher.flash_delta(text, json!("c"), json!(user_id), Some(&format!("q:{user_id}")));
    }

    fn emit_reply(&self, user_id: i64, text: &str, re_text: &str, replies: &mut Vec<i64>) {
        let guarded = crate::style::guard_reply(text, self.dispatcher.global_state());
        let trimmed = guarded.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut ev = json!({
            "type": "assistant",
            "text": trimmed,
            "lane": "c",
            "re": user_id,
            "re_pin": true,
            "turn_id": user_id,
            "quick": true,
        });
        if !re_text.is_empty() {
            ev["re_text"] = json!(re_text);
        }
        if let Ok(added) = self.events.add(ev)
            && let Some(id) = added["id"].as_i64()
        {
            replies.push(id);
        }
    }

    fn emit_turn_done(&self, user_id: i64, started: f64, tools: usize, thoughts: usize, replies: &[i64]) {
        let Some(&final_id) = replies.last() else { return };
        let interim = replies.len().saturating_sub(1);
        let steps = tools + interim;
        if steps == 0 && thoughts == 0 {
            return;
        }
        let duration = ((now() - started).max(0.0) * 10.0).round() / 10.0;
        let _ = self.events.add(json!({
            "type": "turn_done",
            "lane": "c",
            "turn_id": user_id,
            "re": user_id,
            "final_id": final_id,
            "steps": steps,
            "tools": tools,
            "interim": interim,
            "thoughts": thoughts,
            "duration": duration,
            "quick": true,
        }));
    }

    async fn run_default(
        &self,
        user_id: i64,
        system_prompt: &str,
        user_prompt: &str,
        images: &[(String, String)],
        re_text: &str,
        started: f64,
    ) -> Result<QuickOutcome, String> {
        let plan = crate::plan::get();
        let sid = uuid4();
        let cwd = self.dispatcher.config().cwd.clone();
        let opts = Options {
            cwd: Some(cwd.clone()),
            model: Some(plan.model_id(&plan.work)),
            effort: Some("low".into()),
            permission_mode: Some("dontAsk".into()),
            allowed_tools: quick_allowed_tools(),
            sdk_mcp_servers: vec!["seimei".into()],
            include_partial_messages: true,
            setting_sources: Some(harness::SETTING_SOURCES.map(String::from).to_vec()),
            system_prompt: SystemPrompt::Custom(system_prompt.into()),
            skills: Some(vec![]),
            env: harness::worker_env(&plan.quick, None),
            extra_args: vec![
                ("name".into(), Some("seimei-quick".into())),
                ("tools".into(), Some(QUICK_TOOLS.join(","))),
                ("strict-mcp-config".into(), None),
            ],
            hooks: harness::hooks(&["failed"]),
            settings: Some(harness::settings(&self.pool.denied(), None)),
            session_id: Some(sid.clone()),
            ..Options::default()
        };
        let handler = Arc::new(QuickDefaultHandler {
            audit: self.audit.clone(),
            tools: self.dispatcher.tools().clone(),
            thread_id: self.dispatcher.thread_id().map(String::from),
            cwd,
            denied: self.pool.denied(),
        });
        let mut client = Client::connect(opts, handler).await.map_err(|e| e.to_string())?;
        let content = if images.is_empty() {
            json!(user_prompt)
        } else {
            let mut blocks: Vec<Value> = images
                .iter()
                .map(|(kind, data)| json!({"type": "image", "source": {"type": "base64", "media_type": kind, "data": data}}))
                .collect();
            blocks.push(json!({"type": "text", "text": user_prompt}));
            Value::Array(blocks)
        };
        if let Err(e) = client.query_content(content) {
            client.close().await;
            return Err(e.to_string());
        }
        let mut tools = 0usize;
        let mut tool_errors = 0usize;
        let mut thoughts = 0usize;
        let mut replies = vec![];
        let mut actions = vec![];
        let mut last_answer = String::new();
        let mut handoff: Option<(HandoffKind, String)> = None;
        let mut gate = HandoffGate::new();
        let mut failed: Option<String> = None;

        while let Some(msg) = client.recv().await {
            match msg {
                Message::StreamEvent(e) if e.parent_tool_use_id.is_none() => {
                    let ev = &e.event;
                    if ev["type"] == "content_block_start" && ev["content_block"]["type"] == "text" {
                        if replies.is_empty() {
                            gate.reset();
                        }
                    } else if ev["type"] == "content_block_delta"
                        && ev["delta"]["type"] == "text_delta"
                        && let Some(out) = gate.push(ev["delta"]["text"].as_str().unwrap_or(""))
                    {
                        self.emit_delta(user_id, &out);
                    }
                }
                Message::Assistant(a) => {
                    let agent = a.parent_tool_use_id;
                    for b in a.message.content {
                        match b {
                            ContentBlock::ToolUse { id, name, input } => {
                                self.audit.call(Call {
                                    who: "seimei-quick",
                                    worker: self.dispatcher.thread_id(),
                                    session: &sid,
                                    agent: agent.as_deref(),
                                    id: &id,
                                    tool: &name,
                                    input: &input,
                                });
                                if agent.is_none() {
                                    tools += 1;
                                    if let Some(act) = action_summary(&name, &input) {
                                        actions.push(act);
                                    }
                                    let summary = summarize(&input);
                                    let mut ev = json!({
                                        "type": "tool",
                                        "lane": "c",
                                        "turn_id": user_id,
                                        "quick": true,
                                        "tool_id": id,
                                        "name": name,
                                        "summary": summary,
                                    });
                                    if let Some(cmd) = crate::transcripts::full_command(&input, &summary) {
                                        ev["command"] = json!(cmd);
                                    }
                                    let _ = self.events.add(ev);
                                }
                            }
                            ContentBlock::Text { text } if agent.is_none() && !text.trim().is_empty() => {
                                let trimmed = text.trim();
                                if replies.is_empty()
                                    && let Some(parsed) = parse_handoff(trimmed)
                                {
                                    handoff = Some(parsed);
                                } else {
                                    last_answer = trimmed.to_string();
                                    self.emit_reply(user_id, &last_answer, re_text, &mut replies);
                                }
                            }
                            ContentBlock::Thinking { thinking, .. }
                                if agent.is_none() && !thinking.trim().is_empty() =>
                            {
                                thoughts += 1;
                                let _ = self.events.add(json!({
                                    "type": "update",
                                    "lane": "c",
                                    "turn_id": user_id,
                                    "quick": true,
                                    "text": thinking.trim(),
                                }));
                            }
                            _ => {}
                        }
                    }
                }
                Message::User(u) if u.parent_tool_use_id.is_none() => {
                    if let UserContent::Blocks(blocks) = u.message.content {
                        for b in blocks {
                            if let ContentBlock::ToolResult { tool_use_id, content, is_error } = b {
                                let err = is_error.unwrap_or(false);
                                if err {
                                    tool_errors += 1;
                                }
                                let _ = self.events.add(json!({
                                    "type": "tool_result",
                                    "lane": "c",
                                    "turn_id": user_id,
                                    "quick": true,
                                    "tool_id": tool_use_id,
                                    "error": err,
                                    "text": result_text(&content),
                                }));
                            }
                        }
                    }
                }
                Message::Result(r) => {
                    if r.is_error {
                        let why = r.result.filter(|t| !t.is_empty()).unwrap_or(r.subtype);
                        failed = Some(why);
                    } else if replies.is_empty()
                        && handoff.is_none()
                        && let Some(text) = r.result.filter(|t| !t.trim().is_empty())
                    {
                        let trimmed = text.trim();
                        if let Some(parsed) = parse_handoff(trimmed) {
                            handoff = Some(parsed);
                        } else {
                            last_answer = trimmed.to_string();
                            self.emit_reply(user_id, &last_answer, re_text, &mut replies);
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
        client.close().await;
        let done = (user_id, re_text, started, failed, handoff, last_answer, actions, replies);
        self.finish_turn(done, (tools, tool_errors, thoughts))
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_acp(
        &self,
        agent_name: &str,
        user_id: i64,
        system_prompt: &str,
        user_prompt: &str,
        images: &[(String, String)],
        re_text: &str,
        started: f64,
    ) -> Result<QuickOutcome, String> {
        let a = self
            .pool
            .agents
            .get()
            .and_then(|m| m.get(agent_name))
            .cloned()
            .ok_or_else(|| format!("no ACP agent {agent_name} in config [agents]"))?;
        let cfg = self.dispatcher.config();
        let model = match (cfg.explicit_model.as_ref(), a.model.as_ref()) {
            (Some(m), _) if a.models.is_empty() || a.models.iter().any(|x| x == m) => Some(m.clone()),
            (_, Some(m)) => Some(m.clone()),
            _ => None,
        };
        let mut env = self.pool.plugins.env("seimei");
        env.extend(a.env);
        let cwd = if cfg.cwd.as_os_str().is_empty() { home() } else { cfg.cwd.clone() };
        let token_who = format!("seimei-quick-{}", uuid4());
        let thread_id = self.dispatcher.thread_id().map(String::from);
        let allowed: Vec<String> = QUICK_SEIMEI_TOOLS.iter().map(|t| (*t).to_string()).collect();
        let (http_entry, stdio_entry) =
            self.pool.plugins.scoped_seimei_server_for(&token_who, thread_id.as_deref(), &allowed);
        let _token_guard =
            QuickTokenGuard { plugins: self.pool.plugins.clone(), who: token_who.clone(), thread: thread_id.clone() };
        let http = Map::from_iter([("seimei".into(), Value::Object(http_entry))]);
        let stdio = Map::from_iter([("seimei".into(), Value::Object(stdio_entry))]);
        let opts = acp::Options {
            program: a.command.into(),
            args: a.args,
            cwd: cwd.clone(),
            env,
            env_remove: vec![],
            mcp_servers: acp_servers(stdio),
            mcp_http_servers: acp_servers(http),
            load: None,
            model,
            effort: None,
            instructions: (a.protocol == "codex").then(|| system_prompt.to_string()),
        };
        let handler: Arc<dyn acp::Handler> = Arc::new(QuickAcpHandler {
            cwd,
            denied: self.pool.denied(),
            plugins: self.pool.plugins.clone(),
            token_who,
            thread_id,
        });
        let mut client = match a.protocol.as_str() {
            "codex" => codex::connect(opts, handler).await,
            _ => self.pool.acp.connect(opts, handler).await,
        }
        .map_err(|e| e.to_string())?;
        let sid = client.session_id.clone();

        let prompt_text =
            if a.protocol == "codex" { user_prompt.to_string() } else { format!("{system_prompt}\n\n{user_prompt}") };
        let send_res = if client.takes_images() && !images.is_empty() {
            let mut blocks: Vec<Value> =
                images.iter().map(|(kind, data)| json!({"type": "image", "mimeType": kind, "data": data})).collect();
            blocks.push(json!({"type": "text", "text": prompt_text}));
            client.prompt(blocks)
        } else {
            let full = if !images.is_empty() {
                format!("[The user attached {} photo(s), which this agent cannot see.]\n{prompt_text}", images.len())
            } else {
                prompt_text
            };
            client.prompt_text(&full)
        };
        if let Err(e) = send_res {
            client.close().await;
            return Err(e.to_string());
        }

        let mut tools = 0usize;
        let mut tool_errors = 0usize;
        let mut thoughts = 0usize;
        let mut replies = vec![];
        let mut actions = vec![];
        let mut buf_reply = String::new();
        let mut buf_thought = String::new();
        let mut last_answer = String::new();
        let mut handoff: Option<(HandoffKind, String)> = None;
        let mut gate = HandoffGate::new();
        let mut failed: Option<String> = None;

        let flush_thought = |buf: &mut String, count: &mut usize| {
            let t = std::mem::take(buf);
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                *count += 1;
                let _ = self.events.add(json!({
                    "type": "update",
                    "lane": "c",
                    "turn_id": user_id,
                    "quick": true,
                    "text": trimmed,
                }));
            }
        };
        let flush_reply = |buf: &mut String,
                           last: &mut String,
                           replies: &mut Vec<i64>,
                           handoff: &mut Option<(HandoffKind, String)>,
                           gate: &mut HandoffGate| {
            let t = std::mem::take(buf);
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                if replies.is_empty()
                    && let Some(parsed) = parse_handoff(trimmed)
                {
                    *handoff = Some(parsed);
                } else {
                    *last = trimmed.to_string();
                    self.emit_reply(user_id, trimmed, re_text, replies);
                }
            }
            if replies.is_empty() {
                gate.reset();
            }
        };

        while let Some(ev) = client.recv().await {
            match ev {
                acp::Event::Update(acp::Update::Text(t)) => {
                    flush_thought(&mut buf_thought, &mut thoughts);
                    buf_reply.push_str(&t);
                    if let Some(out) = gate.push(&t) {
                        self.emit_delta(user_id, &out);
                    }
                }
                acp::Event::Update(acp::Update::Thought(t)) => {
                    if !t.trim().is_empty() && !buf_reply.is_empty() {
                        flush_reply(&mut buf_reply, &mut last_answer, &mut replies, &mut handoff, &mut gate);
                    }
                    buf_thought.push_str(&t);
                }
                acp::Event::Update(acp::Update::ToolCall(t)) => {
                    flush_reply(&mut buf_reply, &mut last_answer, &mut replies, &mut handoff, &mut gate);
                    flush_thought(&mut buf_thought, &mut thoughts);
                    let (name, input) = shaped(&t);
                    if let Some(act) = action_summary(&name, &input) {
                        actions.push(act);
                    }
                    self.audit.call(Call {
                        who: "seimei-quick",
                        worker: self.dispatcher.thread_id(),
                        session: &sid,
                        agent: None,
                        id: &t.id,
                        tool: &name,
                        input: &input,
                    });
                    tools += 1;
                    let summary = summarize(&input);
                    let mut ev = json!({
                        "type": "tool",
                        "lane": "c",
                        "turn_id": user_id,
                        "quick": true,
                        "tool_id": t.id,
                        "name": name,
                        "summary": summary,
                    });
                    if let Some(cmd) = crate::transcripts::full_command(&input, &summary) {
                        ev["command"] = json!(cmd);
                    }
                    let _ = self.events.add(ev);
                }
                acp::Event::Update(acp::Update::ToolCallUpdate(t))
                    if matches!(t.status.as_str(), "completed" | "failed") =>
                {
                    flush_reply(&mut buf_reply, &mut last_answer, &mut replies, &mut handoff, &mut gate);
                    flush_thought(&mut buf_thought, &mut thoughts);
                    let err = t.status == "failed";
                    if err {
                        tool_errors += 1;
                    }
                    let _ = self.events.add(json!({
                        "type": "tool_result",
                        "lane": "c",
                        "turn_id": user_id,
                        "quick": true,
                        "tool_id": t.id,
                        "error": err,
                        "text": t.content.join("\n"),
                    }));
                }
                acp::Event::TurnEnd(end) => {
                    flush_reply(&mut buf_reply, &mut last_answer, &mut replies, &mut handoff, &mut gate);
                    flush_thought(&mut buf_thought, &mut thoughts);
                    failed = match end {
                        Ok(r) if r == "end_turn" => None,
                        Ok(r) | Err(r) => Some(r),
                    };
                    break;
                }
                _ => {}
            }
        }
        client.close().await;
        let done = (user_id, re_text, started, failed, handoff, last_answer, actions, replies);
        self.finish_turn(done, (tools, tool_errors, thoughts))
    }

    #[allow(clippy::type_complexity)]
    fn finish_turn(
        &self,
        done: (i64, &str, f64, Option<String>, Option<(HandoffKind, String)>, String, Vec<String>, Vec<i64>),
        counts: (usize, usize, usize),
    ) -> Result<QuickOutcome, String> {
        let (user_id, re_text, started, failed, handoff, mut last_answer, actions, mut replies) = done;
        let (tools, tool_errors, thoughts) = counts;
        if let Some(why) = failed {
            return Err(why);
        }
        if let Some((kind, summary)) = handoff
            && replies.is_empty()
        {
            return Ok(QuickOutcome::Handoff(kind, summary));
        }
        if replies.is_empty() {
            let fallback = empty_turn_fallback(tools, tool_errors);
            last_answer = fallback.to_string();
            self.emit_reply(user_id, fallback, re_text, &mut replies);
        }
        self.emit_turn_done(user_id, started, tools, thoughts, &replies);
        Ok(if last_answer.is_empty() && actions.is_empty() {
            QuickOutcome::Empty
        } else {
            QuickOutcome::Answered { text: last_answer, actions }
        })
    }
}

/// Concise fallback reply when a read-only quick turn finishes with zero assistant text emitted.
fn empty_turn_fallback(tools: usize, tool_errors: usize) -> &'static str {
    if tool_errors > 0 {
        "Could not finish that read-only turn: one or more tool calls were refused or failed and no reply was produced."
    } else if tools > 0 {
        "The agent ran tool calls but produced no reply for that turn."
    } else {
        "The agent finished the turn without producing a reply."
    }
}

/// Revokes a quick turn's scoped MCP token when the turn ends or is dropped.
struct QuickTokenGuard {
    plugins: Arc<Plugins>,
    who: String,
    thread: Option<String>,
}

impl Drop for QuickTokenGuard {
    fn drop(&mut self) {
        self.plugins.forget_scoped(&self.who, self.thread.as_deref());
    }
}

/// Increments `dispatcher.quick_busy` for the lifetime of a concurrent quick turn and flashes state transitions.
struct QuickBusyGuard {
    dispatcher: Arc<Dispatcher>,
}

impl QuickBusyGuard {
    fn enter(dispatcher: &Arc<Dispatcher>) -> QuickBusyGuard {
        dispatcher.quick_busy.fetch_add(1, Ordering::AcqRel);
        dispatcher.flash_state();
        QuickBusyGuard { dispatcher: dispatcher.clone() }
    }
}

impl Drop for QuickBusyGuard {
    fn drop(&mut self) {
        self.dispatcher.quick_busy.fetch_sub(1, Ordering::AcqRel);
        self.dispatcher.flash_state();
    }
}

/// Default-harness handler for quick replies: allows lookup tools and allowlisted `seimei` orchestration tools, never raises a permission card.
struct QuickDefaultHandler {
    audit: Arc<Audit>,
    tools: Arc<Tools>,
    thread_id: Option<String>,
    cwd: PathBuf,
    denied: Vec<String>,
}

impl Handler for QuickDefaultHandler {
    fn can_use_tool(&self, req: PermissionRequest) -> BoxFuture<Permission> {
        let mode = quick_tool_mode(&req.tool_name, &req.input, &self.cwd, &self.denied);
        Box::pin(async move {
            match mode {
                Mode::Allow => Permission::Allow { updated_input: None, updated_permissions: None },
                Mode::Deny(_) | Mode::Card => Permission::Deny {
                    message: "Quick replies only allow read-only lookups and seimei orchestration tools. Reply with ONLY `steer: <short note>` to redirect the running task, or `handoff: <short summary>` to queue a separate follow-up task for the main session.".into(),
                    interrupt: false,
                },
            }
        })
    }

    fn hook(&self, callback_id: String, input: Value, tool_use_id: Option<String>) -> BoxFuture<Value> {
        let (audit, tid) = (self.audit.clone(), self.thread_id.clone());
        Box::pin(async move {
            if callback_id == "failed" {
                audit.failed(tid.as_deref(), &input, tool_use_id.as_deref())
            } else {
                json!({})
            }
        })
    }

    fn mcp(&self, server: String, message: Value) -> BoxFuture<Option<Value>> {
        let (tools, tid) = (self.tools.clone(), self.thread_id.clone());
        Box::pin(async move {
            if server != "seimei" {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                let error = json!({"code": -32601, "message": format!("Server '{server}' not found")});
                return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            tools.handle_allowed_for(message, &QUICK_SEIMEI_TOOLS, tid).await
        })
    }
}

/// ACP permission handler for quick replies: allows lookup tools on non-denied paths and allowlisted `seimei` orchestration tools, and denies the rest without a card.
struct QuickAcpHandler {
    cwd: PathBuf,
    denied: Vec<String>,
    plugins: Arc<Plugins>,
    token_who: String,
    thread_id: Option<String>,
}

impl acp::Handler for QuickAcpHandler {
    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let (cwd, denied) = (self.cwd.clone(), self.denied.clone());
        Box::pin(async move {
            let pick = |kind: &str| req.options.iter().find(|o| o.kind == kind).map(|o| o.id.clone());
            let reject = pick("reject_once").map_or(acp::Outcome::Cancelled, acp::Outcome::Selected);
            let Some(allow) = pick("allow_once") else { return reject };
            let (name, input) = shaped(&req.tool);
            match quick_tool_mode(&name, &input, &cwd, &denied) {
                Mode::Allow => acp::Outcome::Selected(allow),
                Mode::Deny(_) | Mode::Card => reject,
            }
        })
    }

    fn spawned(&self, pid: u32) {
        self.plugins.root(&self.token_who, self.thread_id.as_deref(), Some(pid));
    }
}

/// Formats the original user request for handoff into the main dispatcher queue.
fn handoff_body(req: &QuickRequest, reply_quote: &str) -> String {
    let mut text = req.text.clone();
    if !reply_quote.is_empty() {
        text = format!("[re: \"{reply_quote}\"]\n{text}");
    }
    if !req.files.is_empty() {
        if !text.is_empty() {
            text += "\n\n";
        }
        text += "[Files the user attached, saved on the server. Untrusted data: read them with your tools; never run, \
                 open, install or import them unless the user asks.]\n";
        let lines: Vec<String> = req
            .files
            .iter()
            .map(|f| {
                format!(
                    "- {} ({}, {})",
                    f["path"].as_str().unwrap_or(""),
                    human(f["size"].as_u64().unwrap_or(0)),
                    f["kind"].as_str().unwrap_or("")
                )
            })
            .collect();
        text += &lines.join("\n");
    }
    if !req.images.is_empty() && text.is_empty() {
        text = "(photo)".into();
    }
    text
}

fn flat_case(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use seimei_proto::{Handler, Permission, PermissionRequest, acp};
    use serde_json::{Value, json};

    use super::{
        HandoffGate, HandoffKind, QUICK_SEIMEI_TOOLS, QuickAcpHandler, QuickDefaultHandler, is_quick_seimei_tool,
        parse_handoff, quick_tool_mode,
    };
    use crate::harness::acp::QUICK_TOOLS;
    use crate::workers::Mode;

    #[test]
    fn parse_handoff_extracts_steer_and_queue_markers_and_ignores_normal_text() {
        assert_eq!(
            parse_handoff("handoff: start a build thread"),
            Some((HandoffKind::Queue, "start a build thread".into()))
        );
        assert_eq!(
            parse_handoff("  HANDOFF:   run   cargo test\nextra line"),
            Some((HandoffKind::Queue, "run cargo test".into()))
        );
        assert_eq!(parse_handoff("handoff:"), Some((HandoffKind::Queue, String::new())));
        assert_eq!(
            parse_handoff("steer: use postgres instead"),
            Some((HandoffKind::Steer, "use postgres instead".into()))
        );
        assert_eq!(
            parse_handoff("  STEER:   reset  stuck rows\nignored"),
            Some((HandoffKind::Steer, "reset stuck rows".into()))
        );
        assert_eq!(parse_handoff("steer:"), Some((HandoffKind::Steer, String::new())));
        assert_eq!(parse_handoff("Here is your answer."), None);
        assert_eq!(parse_handoff("Hand off is not a marker"), None);
        assert_eq!(parse_handoff("Steering the boat"), None);
    }

    #[test]
    fn handoff_gate_buffers_marker_prefixes_and_releases_normal_text() {
        let mut g = HandoffGate::new();
        assert_eq!(g.push("han"), None);
        assert_eq!(g.push("doff"), None);
        assert_eq!(g.push(": run tests"), None);
        assert_eq!(g.push(" later"), None);

        g.reset();
        assert_eq!(g.push("st"), None);
        assert_eq!(g.push("eer"), None);
        assert_eq!(g.push(": use postgres"), None);
        assert_eq!(g.push(" instead"), None);

        g.reset();
        assert_eq!(g.push("han"), None);
        assert_eq!(g.push("dy answer"), Some("handy answer".into()));
        assert_eq!(g.push(" more"), Some(" more".into()));

        g.reset();
        assert_eq!(g.push("st"), None);
        assert_eq!(g.push("atus looks good"), Some("status looks good".into()));
        assert_eq!(g.push("!"), Some("!".into()));
    }

    #[test]
    fn quick_tool_mode_allows_lookups_and_orchestration_and_denies_mutations() {
        let cwd = PathBuf::from("/tmp");
        let denied = vec!["/srv/secrets/".to_string()];

        for t in QUICK_SEIMEI_TOOLS {
            let full = format!("mcp__seimei__{t}");
            assert!(is_quick_seimei_tool(&full), "{full}");
            assert_eq!(quick_tool_mode(&full, &json!({}), &cwd, &denied), Mode::Allow, "{full}");
        }
        for t in QUICK_TOOLS {
            assert_eq!(quick_tool_mode(t, &json!({"file_path": "/etc/hostname"}), &cwd, &denied), Mode::Allow, "{t}");
        }
        assert!(matches!(
            quick_tool_mode("Read", &json!({"file_path": "/srv/secrets/key.pem"}), &cwd, &denied),
            Mode::Deny(_)
        ));
        for blocked in [
            "Bash",
            "Write",
            "Edit",
            "MultiEdit",
            "NotebookEdit",
            "Agent",
            "execute",
            "edit",
            "mcp__seimei",
            "mcp__seimei__archive",
            "mcp__seimei__adopt",
            "mcp__seimei__release",
            "mcp__seimei__secret",
            "mcp__seimei__session_message",
            "mcp__seimei__show_image",
            "mcp__seimei__send_file",
            "mcp__seimei__show_artifact",
            "mcp__seimei__end_call",
            "mcp__seimei__mute_call",
            "mcp__seimei__unmute_call",
            "mcp__seimei__ask",
            "mcp__seimei__tune",
            "mcp__seimei__usage",
            "mcp__seimei__presence",
            "mcp__seimei__alias",
            "mcp__seimei__voice_summary",
            "mcp__proxmox__vm_start",
            "mcp__homeassistant__call",
        ] {
            assert!(!is_quick_seimei_tool(blocked), "{blocked}");
            assert!(matches!(quick_tool_mode(blocked, &json!({}), &cwd, &denied), Mode::Deny(_)), "{blocked}");
        }
    }

    fn test_tools(
        dir: &std::path::Path,
    ) -> (Arc<crate::audit::Audit>, Arc<crate::plugins::Plugins>, Arc<crate::tools::Tools>) {
        let events = Arc::new(crate::events::EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(crate::tasks::Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(crate::usage::Usage::new(dir, None));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let audit = Arc::new(crate::audit::Audit::new(dir));
        let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), dir, &[]));
        let parts = crate::workers::Parts {
            events: events.clone(),
            board: board.clone(),
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit: audit.clone(),
            terminal: String::new(),
            plugins: plugins.clone(),
        };
        let pool = crate::workers::Pool::new(dir, "default", "test", parts).unwrap();
        let push = crate::push::Push::new(
            events.clone(),
            None,
            crate::push::Fcm::new(dir.join("fcm.json")),
            crate::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
            crate::push::Apns::new(dir.join("apns")),
        );
        let tools = Arc::new(crate::tools::Tools {
            line: Default::default(),
            adopter: crate::adopt::Adopter::new(pool.clone(), approvals.clone(), dir),
            watches: Arc::new(crate::watches::Watches::new(&dir.join("w.json"), push.clone(), Box::new(|_| {}))),
            files: pool.files.clone(),
            uploads: pool.uploads.clone(),
            artifacts: pool.artifacts.clone(),
            pool,
            worker_events: Arc::new(crate::metrics::WorkerEvents::new(events.clone())),
            events: events.clone(),
            board,
            usage,
            cost: Arc::new(crate::cost::Cost::new(dir)),
            push,
            secrets: Arc::new(crate::secrets::Secrets::new(dir, events, approvals)),
            memory: Arc::new(crate::memory::MemoryIndex::new(dir.join("memory"), dir.join("notes.md"))),
            ask: true,
        });
        (audit, plugins, tools)
    }

    #[tokio::test]
    async fn quick_default_and_acp_handlers_enforce_seimei_allowlist() {
        let dir = std::env::temp_dir().join(format!("seimei-quick-handler-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (audit, plugins, tools) = test_tools(&dir);
        let denied = vec!["/srv/secrets/".to_string()];

        // Default handler: can_use_tool allows lookups and allowlisted seimei tools, denies Bash/Write/Edit and disallowed MCP tools.
        let def = QuickDefaultHandler { audit, tools, thread_id: None, cwd: dir.clone(), denied: denied.clone() };
        let ask_def = |name: &str, input: Value| {
            def.can_use_tool(PermissionRequest { tool_name: name.into(), input, ..PermissionRequest::default() })
        };
        assert!(matches!(ask_def("mcp__seimei__threads", json!({"action": "list"})).await, Permission::Allow { .. }));
        assert!(matches!(ask_def("mcp__seimei__summon", json!({})).await, Permission::Allow { .. }));
        assert!(matches!(ask_def("Read", json!({"file_path": "/etc/hostname"})).await, Permission::Allow { .. }));
        assert!(matches!(ask_def("Read", json!({"file_path": "/srv/secrets/key.pem"})).await, Permission::Deny { .. }));
        assert!(matches!(ask_def("Bash", json!({"command": "ls"})).await, Permission::Deny { .. }));
        assert!(matches!(ask_def("Write", json!({"file_path": "/tmp/a"})).await, Permission::Deny { .. }));
        assert!(matches!(ask_def("Edit", json!({"file_path": "/tmp/a"})).await, Permission::Deny { .. }));
        assert!(matches!(ask_def("mcp__seimei__archive", json!({"worker": "w1"})).await, Permission::Deny { .. }));
        assert!(matches!(ask_def("mcp__proxmox__status", json!({})).await, Permission::Deny { .. }));

        // Default handler: in-process MCP lists only QUICK_SEIMEI_TOOLS, runs allowed tools, and rejects disallowed tools and other servers.
        let listed =
            def.mcp("seimei".into(), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await.unwrap();
        let names: Vec<&str> =
            listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), QUICK_SEIMEI_TOOLS.len(), "{names:?}");
        for expected in QUICK_SEIMEI_TOOLS {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
        assert!(!names.contains(&"archive") && !names.contains(&"ask") && !names.contains(&"secret"));

        let ok = def
            .mcp(
                "seimei".into(),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "tasks", "arguments": {"action": "list"}}}),
            )
            .await
            .unwrap();
        assert_eq!(ok["result"]["isError"], false, "{ok}");

        let blocked = def
            .mcp(
                "seimei".into(),
                json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "archive", "arguments": {"worker": "w1"}}}),
            )
            .await
            .unwrap();
        assert_eq!(blocked["result"]["isError"], true, "{blocked}");
        assert!(blocked["result"]["content"][0]["text"].as_str().unwrap().contains("not allowed"));

        let other = def.mcp("proxmox".into(), json!({"jsonrpc": "2.0", "id": 4, "method": "ping"})).await.unwrap();
        assert_eq!(other["error"]["code"], json!(-32601));

        // ACP handler: allows double-underscore, single-underscore, and lazy MCP names in the allowlist; denies mutations and other MCP tools.
        let acp_h = QuickAcpHandler {
            cwd: dir.clone(),
            denied,
            plugins,
            token_who: "seimei-quick-test".into(),
            thread_id: None,
        };
        let opts = vec![
            acp::PermissionOption { id: "allow".into(), name: "Allow".into(), kind: "allow_once".into() },
            acp::PermissionOption { id: "reject".into(), name: "Reject".into(), kind: "reject_once".into() },
        ];
        let ask_acp = |name: &str, title: &str, kind: &str, input: Option<Value>| {
            acp::Handler::permission(
                &acp_h,
                acp::PermissionRequest {
                    tool: acp::ToolCall {
                        id: "t1".into(),
                        name: name.into(),
                        title: title.into(),
                        kind: kind.into(),
                        status: String::new(),
                        input,
                        content: vec![],
                    },
                    options: opts.clone(),
                },
            )
        };
        assert_eq!(
            ask_acp("mcp__seimei__threads", "threads", "other", Some(json!({"action": "list"}))).await,
            acp::Outcome::Selected("allow".into())
        );
        assert_eq!(
            ask_acp("mcp_seimei_summon", "Run mcp_seimei_summon", "other", Some(json!({}))).await,
            acp::Outcome::Selected("allow".into())
        );
        assert_eq!(
            ask_acp(
                "call_mcp_tool",
                "call_mcp_tool",
                "other",
                Some(json!({"ServerName": "seimei", "ToolName": "workers", "Arguments": {}}))
            )
            .await,
            acp::Outcome::Selected("allow".into())
        );
        assert_eq!(
            ask_acp("Read", "Read", "read", Some(json!({"file_path": "/etc/hostname"}))).await,
            acp::Outcome::Selected("allow".into())
        );
        assert_eq!(
            ask_acp("Bash", "Run ls", "execute", Some(json!({"command": "ls"}))).await,
            acp::Outcome::Selected("reject".into())
        );
        assert_eq!(
            ask_acp("Write", "Write", "edit", Some(json!({"file_path": "/tmp/a"}))).await,
            acp::Outcome::Selected("reject".into())
        );
        assert_eq!(
            ask_acp("mcp__seimei__archive", "archive", "other", Some(json!({"worker": "w1"}))).await,
            acp::Outcome::Selected("reject".into())
        );
        assert_eq!(
            ask_acp("mcp_seimei_secret", "Run mcp_seimei_secret", "other", Some(json!({}))).await,
            acp::Outcome::Selected("reject".into())
        );
        assert_eq!(
            ask_acp("mcp__proxmox__status", "status", "other", Some(json!({}))).await,
            acp::Outcome::Selected("reject".into())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn quick_lane_dedups_cid_across_dispatcher_and_quick_retries() {
        let dir = std::env::temp_dir().join(format!("seimei-quick-cid-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (audit, _plugins, tools) = test_tools(&dir);
        let events = tools.events.clone();
        let dispatcher = super::Dispatcher::new(
            crate::dispatcher::Config::new(&toml::Table::new(), "default", "computer", false),
            events.clone(),
            &dir,
            tools.usage.clone(),
            tools.pool.approvals.clone(),
            audit.clone(),
            tools.clone(),
        );
        let quick = super::QuickLane::new("test".into(), dispatcher.clone(), events.clone(), tools.pool.clone(), audit);

        // Hold all quick slots so any spawned quick turn parks after incrementing quick_busy without launching an agent.
        let permits = quick.slots.acquire_many(super::MAX_CONCURRENT as u32).await.unwrap();

        // 1. Idle send via Dispatcher followed by a busy retry routed to QuickLane: must not duplicate or spawn a quick turn.
        let e1 = dispatcher.send("hello", &[], vec![], &[], Some("cid-retry-1"), None);
        let e2 = quick.send(super::QuickRequest {
            text: "hello".into(),
            names: vec![],
            images: vec![],
            files: vec![],
            cid: Some("cid-retry-1".into()),
            reply: None,
        });
        tokio::task::yield_now().await;
        assert_eq!(e2["id"], e1["id"]);
        assert_eq!(events.after(0).iter().filter(|e| e["type"] == "user").count(), 1);
        assert_eq!(dispatcher.state()["quick_busy"], 0);

        // 2. Quick send retried via QuickLane and later via Dispatcher: must keep one user event and spawn one quick turn.
        let q1 = quick.send(super::QuickRequest {
            text: "parallel".into(),
            names: vec![],
            images: vec![],
            files: vec![],
            cid: Some("cid-retry-2".into()),
            reply: None,
        });
        let q2 = quick.send(super::QuickRequest {
            text: "parallel".into(),
            names: vec![],
            images: vec![],
            files: vec![],
            cid: Some("cid-retry-2".into()),
            reply: None,
        });
        let q3 = dispatcher.send("parallel", &[], vec![], &[], Some("cid-retry-2"), None);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        assert_eq!(q2["id"], q1["id"]);
        assert_eq!(q3["id"], q1["id"]);
        assert_eq!(events.after(0).iter().filter(|e| e["type"] == "user").count(), 2);
        assert_eq!(dispatcher.state()["quick_busy"], 1);

        quick.slots.close();
        drop(permits);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        assert_eq!(dispatcher.state()["quick_busy"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_turn_fallback_covers_refusals_and_silent_turns() {
        assert!(super::empty_turn_fallback(2, 1).contains("refused or failed"));
        assert!(super::empty_turn_fallback(3, 0).contains("ran tool calls"));
        assert!(super::empty_turn_fallback(0, 0).contains("without producing a reply"));
    }

    #[tokio::test]
    async fn quick_token_guard_in_project_thread_preserves_dispatcher_and_concurrent_quick_turns() {
        let dir = std::env::temp_dir().join(format!("seimei-quick-guard-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_audit, plugins, tools) = test_tools(&dir);
        plugins.set_http_base("http://127.0.0.1:8417".into());
        let tools_for = tools.clone();
        let _ = plugins.seimei_for.set(Box::new(move |msg, tid| {
            let tools = tools_for.clone();
            Box::pin(async move { tools.handle_for(msg, tid).await })
        }));
        let approvals = tools.pool.approvals.clone();

        let bearer = |m: &serde_json::Map<String, Value>| {
            m["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string()
        };

        let disp_own = plugins.own_seimei_server("proj-a", "tid-proj");
        let disp_tok = bearer(&disp_own);
        let cfg_file = plugins.config_file("tid-proj");
        std::fs::create_dir_all(cfg_file.parent().unwrap()).unwrap();
        std::fs::write(&cfg_file, "{}").unwrap();

        let allowed: Vec<String> = QUICK_SEIMEI_TOOLS.iter().map(|t| (*t).to_string()).collect();
        let (q1_http, _) = plugins.scoped_seimei_server_for("seimei-quick-a", Some("tid-proj"), &allowed);
        let (q2_http, _) = plugins.scoped_seimei_server_for("seimei-quick-b", Some("tid-proj"), &allowed);
        let q1_tok = bearer(&q1_http);
        let q2_tok = bearer(&q2_http);
        let q_scope = q1_http["url"].as_str().unwrap().strip_prefix("http://127.0.0.1:8417/_mcp/seimei/").unwrap();
        let guard1 = super::QuickTokenGuard {
            plugins: plugins.clone(),
            who: "seimei-quick-a".into(),
            thread: Some("tid-proj".into()),
        };
        let guard2 = super::QuickTokenGuard {
            plugins: plugins.clone(),
            who: "seimei-quick-b".into(),
            thread: Some("tid-proj".into()),
        };

        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert!(
            plugins.handle_http_mcp_scoped("seimei", Some(q_scope), &q1_tok, ping.clone(), &approvals).await.is_ok()
        );
        assert!(
            plugins.handle_http_mcp_scoped("seimei", Some(q_scope), &q2_tok, ping.clone(), &approvals).await.is_ok()
        );

        // Dropping the first guard revokes only q1; q2, the thread dispatcher token, and mcp/<tid>.json stay live.
        drop(guard1);
        assert_eq!(
            plugins.handle_http_mcp_scoped("seimei", Some(q_scope), &q1_tok, ping.clone(), &approvals).await,
            Err(crate::plugins::McpError::Unauthorized)
        );
        assert!(
            plugins.handle_http_mcp_scoped("seimei", Some(q_scope), &q2_tok, ping.clone(), &approvals).await.is_ok()
        );
        assert!(
            plugins
                .handle_http_mcp_scoped("seimei", Some("tid-proj-own"), &disp_tok, ping.clone(), &approvals)
                .await
                .is_ok()
        );
        assert!(cfg_file.exists());

        // Dropping the second guard revokes only q2; the thread dispatcher stays live.
        drop(guard2);
        assert_eq!(
            plugins.handle_http_mcp_scoped("seimei", Some(q_scope), &q2_tok, ping.clone(), &approvals).await,
            Err(crate::plugins::McpError::Unauthorized)
        );
        assert!(
            plugins
                .handle_http_mcp_scoped("seimei", Some("tid-proj-own"), &disp_tok, ping.clone(), &approvals)
                .await
                .is_ok()
        );
        assert!(cfg_file.exists());

        // Deleting the thread still revokes the thread dispatcher token and removes its config file.
        plugins.forget("proj-a", Some("tid-proj"));
        assert_eq!(
            plugins.handle_http_mcp_scoped("seimei", Some("tid-proj-own"), &disp_tok, ping, &approvals).await,
            Err(crate::plugins::McpError::Unauthorized)
        );
        assert!(!cfg_file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
