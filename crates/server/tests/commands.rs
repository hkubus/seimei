//! Integration tests for GET /api/commands and server-driven slash commands in POST /api/send.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Mutex;

use common::{http_json, start_server};
use seimei_core::util::now;
use seimei_core::watches::NewRule;
use serde_json::{Map, Value, json};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Isolates global skill discovery from the user's home for the duration of a test.
struct SkillsEnv {
    saved: Option<OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl SkillsEnv {
    fn set(path: &Path) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var_os("SEIMEI_SKILLS_HOME");
        // SAFETY: every commands test holds ENV_LOCK while SEIMEI_SKILLS_HOME is set.
        unsafe { std::env::set_var("SEIMEI_SKILLS_HOME", path) };
        Self { saved, _lock: lock }
    }
}

impl Drop for SkillsEnv {
    fn drop(&mut self) {
        // SAFETY: the lock is still held until this guard's fields drop.
        unsafe {
            match self.saved.take() {
                Some(v) => std::env::set_var("SEIMEI_SKILLS_HOME", v),
                None => std::env::remove_var("SEIMEI_SKILLS_HOME"),
            }
        }
    }
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    common::temp_dir("cmdtest", name)
}

fn write_skill(cwd: &Path, dir: &str, content: &str) {
    let d = cwd.join(".agents/skills").join(dir);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("SKILL.md"), content).unwrap();
}

async fn send_cmd(port: u16, text: &str, cid: &str) -> Value {
    let (status, val) = http_json(port, "POST", "/api/send", Some(&json!({"text": text, "cid": cid}))).await;
    assert_eq!(status, 200, "{val}");
    val
}

#[test]
fn parse_matches_only_known_commands() {
    assert_eq!(seimei_server::commands::parse("/new"), Some(("new", "")));
    assert_eq!(seimei_server::commands::parse("/compact"), Some(("compact", "")));
    assert_eq!(seimei_server::commands::parse("  /HELP  "), Some(("help", "")));
    assert_eq!(seimei_server::commands::parse("/Task   Buy milk "), Some(("task", "Buy milk")));
    assert_eq!(seimei_server::commands::parse("/stop worker-1"), Some(("stop", "worker-1")));
    assert_eq!(seimei_server::commands::parse("/root/seimei"), None);
    assert_eq!(seimei_server::commands::parse("/unknown foo"), None);
    assert_eq!(seimei_server::commands::parse("/"), None);
    assert_eq!(seimei_server::commands::parse("plain text"), None);
}

#[tokio::test]
async fn commands_endpoint_and_bootstrap_list_all_v1_commands() {
    let base = temp_dir("list");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let _env = SkillsEnv::set(&base.join("home"));
    write_skill(
        &work,
        "demo-skill",
        "---\nname: demo-skill\ndescription: >-\n  Runs the demo\n  checklist\n---\n# Demo\n",
    );
    let home = base.join("home");
    write_skill(&home, "global-skill", "---\nname: global-skill\ndescription: Available everywhere\n---\n");
    let (_app, port, handle) = start_server(&state, &work).await;

    let (status, cmds) = http_json(port, "GET", "/api/commands", None).await;
    assert_eq!(status, 200);
    let arr = cmds.as_array().expect("commands array");
    let names: Vec<&str> = arr.iter().filter_map(|c| c["name"].as_str()).collect();
    assert_eq!(
        names,
        vec![
            "new",
            "compact",
            "stop",
            "model",
            "task",
            "thread",
            "usage",
            "workers",
            "watches",
            "help",
            "demo-skill",
            "global-skill"
        ]
    );
    for c in arr {
        assert!(c["name"].is_string());
        assert!(c["args"].is_string());
        assert!(!c["summary"].as_str().unwrap_or("").is_empty());
        assert!(c["kind"] == "builtin" || c["kind"] == "skill");
    }
    assert_eq!(arr[0]["kind"], "builtin");
    let demo = arr.iter().find(|c| c["name"] == "demo-skill").unwrap();
    assert_eq!(demo["kind"], "skill");
    assert_eq!(demo["args"], "[prompt]");
    assert_eq!(demo["summary"], "Runs the demo checklist");
    let global = arr.iter().find(|c| c["name"] == "global-skill").unwrap();
    assert_eq!(global["summary"], "Available everywhere");

    let (hstatus, hist) = http_json(port, "GET", "/api/history?limit=0", None).await;
    assert_eq!(hstatus, 200);
    assert_eq!(hist["commands"], cmds);

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn slash_commands_execute_inline_and_unknown_paths_pass_through() {
    let base = temp_dir("exec");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let _env = SkillsEnv::set(&base.join("home"));
    write_skill(&work, "help-skill", "---\nname: help-skill\ndescription: Listed by help\n---\n");

    // Seed one recent shikigami record so /workers and /stop have a target to inspect.
    let seeded_worker = json!([{
        "id": "w1234567",
        "name": "builder",
        "task": "Verify slash command worker listing",
        "cwd": work.display().to_string(),
        "model": "sonnet",
        "effort": "high",
        "state": "done",
        "created": now() - 60.0,
        "updated": now() - 10.0,
    }]);
    std::fs::write(state.join("workers.json"), seeded_worker.to_string()).unwrap();

    let (app, port, handle) = start_server(&state, &work).await;

    // 1. /help
    let r = send_cmd(port, "/help", "c-help").await;
    assert_eq!(r["mode"], "command");
    assert_eq!(r["command"], "help");
    assert_eq!(r["event"]["cid"], "c-help");
    assert_eq!(r["reply"]["type"], "assistant");
    assert_eq!(r["reply"]["command"], "help");
    assert_eq!(r["reply"]["re"], r["id"]);
    let help_text = r["reply"]["text"].as_str().unwrap();
    for name in ["new", "compact", "stop", "model", "task", "thread", "usage", "workers", "watches", "help"] {
        assert!(help_text.contains(&format!("/{name}")), "missing /{name} in {help_text}");
    }
    assert!(help_text.contains("Skills:") && help_text.contains("/help-skill"), "{help_text}");
    assert!(help_text.contains("Listed by help"), "{help_text}");

    // 2. /task (usage + add without waking LLM)
    let r_empty = send_cmd(port, "/task", "c-task-empty").await;
    assert!(r_empty["reply"]["text"].as_str().unwrap().contains("Usage: `/task <title>`"));
    assert!(app.board.lock().unwrap().tasks().is_empty());

    let r_add = send_cmd(port, "/task Ship slash commands", "c-task-add").await;
    assert_eq!(r_add["mode"], "command");
    let task_reply = r_add["reply"]["text"].as_str().unwrap();
    assert!(task_reply.contains("#1") && task_reply.contains("Ship slash commands"), "{task_reply}");
    {
        let board = app.board.lock().unwrap();
        assert_eq!(board.tasks().len(), 1);
        assert_eq!(board.tasks()[0].title, "Ship slash commands");
        assert_eq!(board.tasks()[0].state, "open");
    }

    // 3. /model (readout, switch model, switch model+effort, invalid choice)
    let r_model = send_cmd(port, "/model", "c-model-show").await;
    let mtxt = r_model["reply"]["text"].as_str().unwrap();
    assert!(mtxt.contains("`opus`") && mtxt.contains("`sonnet`") && mtxt.contains("`high`"), "{mtxt}");

    let r_sw = send_cmd(port, "/model sonnet", "c-model-sw").await;
    assert!(r_sw["reply"]["text"].as_str().unwrap().contains("`sonnet`"));
    assert_eq!(app.dispatcher.current_model().0, "sonnet");

    let r_sw2 = send_cmd(port, "/model opus high", "c-model-sw2").await;
    let sw2 = r_sw2["reply"]["text"].as_str().unwrap();
    assert!(sw2.contains("`opus`") && sw2.contains("`high`"), "{sw2}");
    assert_eq!(app.dispatcher.current_model(), ("opus".into(), Some("high".into())));

    let r_bad = send_cmd(port, "/model nonexistent", "c-model-bad").await;
    assert!(r_bad["reply"]["text"].as_str().unwrap().contains("Unknown model or effort"));

    // 4. /usage (with quota windows + recorded in-memory turn)
    let mut windows = Map::new();
    windows.insert("five_hour".into(), json!({"utilization": 0.42, "resets_at": now() + 7200.0}));
    windows.insert("seven_day".into(), json!({"utilization": 0.15, "resets_at": now() + 86400.0}));
    app.usage.set_windows("test-harness", windows, "allowed", "test");
    app.usage.turn(
        "seimei",
        "test-harness",
        "sess-1",
        Some(&json!({"opus": {
            "inputTokens": 2000,
            "outputTokens": 500,
            "cacheReadInputTokens": 8000,
            "cacheCreationInputTokens": 0
        }})),
        true,
    );
    let r_usage = send_cmd(port, "/usage", "c-usage").await;
    let utxt = r_usage["reply"]["text"].as_str().unwrap();
    assert!(utxt.contains("42%") && utxt.contains("15%"), "{utxt}");
    assert!(utxt.contains("10.0k in") && utxt.contains("80.0% cache hit") && utxt.contains("500 out"), "{utxt}");

    // 5. /workers
    let r_workers = send_cmd(port, "/workers", "c-workers").await;
    let wtxt = r_workers["reply"]["text"].as_str().unwrap();
    assert!(wtxt.contains("builder") && wtxt.contains("w1234567") && wtxt.contains("done"), "{wtxt}");

    // 6. /watches (empty, then with a rule)
    let r_w0 = send_cmd(port, "/watches", "c-watches-0").await;
    assert!(r_w0["reply"]["text"].as_str().unwrap().contains("No active watch rules"));

    let rule = NewRule {
        trigger: "time".into(),
        target: "in 1h".into(),
        title: "Check deploy".into(),
        body: String::new(),
        level: "normal".into(),
        key: Value::Null,
        reply: false,
        hours: 24.0,
        repeat: false,
        note: "Check deploy health".into(),
        every: "1h".into(),
        check: String::new(),
        timeout: None,
        session: Value::Null,
        by: String::new(),
        shikigami: vec![],
        sessions: vec![],
        bundle: false,
        owner_thread: None,
    };
    app.watches.add(rule).unwrap();
    let r_w1 = send_cmd(port, "/watches", "c-watches-1").await;
    let watch_txt = r_w1["reply"]["text"].as_str().unwrap();
    assert!(watch_txt.contains("Check deploy health") && watch_txt.contains("every 1h"), "{watch_txt}");

    // 7. /stop (dispatcher idle, unknown worker, already-done worker)
    let r_stop0 = send_cmd(port, "/stop", "c-stop-0").await;
    assert!(r_stop0["reply"]["text"].as_str().unwrap().contains("idle"));

    let r_stop_missing = send_cmd(port, "/stop ghost", "c-stop-ghost").await;
    assert!(r_stop_missing["reply"]["text"].as_str().unwrap().contains("No shikigami named `ghost`"));

    let r_stop_done = send_cmd(port, "/stop builder", "c-stop-builder").await;
    assert!(r_stop_done["reply"]["text"].as_str().unwrap().contains("already **done**"));

    // 8. /compact (reports cleanly when dispatcher is not connected)
    let r_compact = send_cmd(port, "/compact", "c-compact").await;
    assert_eq!(r_compact["command"], "compact");
    assert!(r_compact["reply"]["text"].as_str().unwrap().contains("not connected"));

    // 8b. /new (resets saved session, marks rehydration seed, logs quiet trajectory event, preserves chat history)
    std::fs::write(state.join("session.json"), json!({"harness": "claude", "session": "old-sid"}).to_string()).unwrap();
    let before_new = app.events.last_id();
    let r_new = send_cmd(port, "/new", "c-new").await;
    assert_eq!(r_new["mode"], "command");
    assert_eq!(r_new["command"], "new");
    assert!(r_new["reply"]["text"].as_str().unwrap().contains("fresh session"), "{r_new}");
    assert!(!state.join("session.json").exists(), "/new must clear saved session");
    assert!(state.join("compacted").exists(), "/new must mark rehydration seed");
    let new_evs = app.events.after(before_new);
    let notice = new_evs
        .iter()
        .find(|e| e["type"] == "system" && e["lane"] == "t" && e["quiet"] == json!(true))
        .expect("quiet trajectory notice emitted");
    assert!(notice.get("level").is_none(), "rollover notice must not be a warn popup: {notice}");
    assert!(app.events.after(0).iter().any(|e| e["type"] == "user" && e["text"] == "/help"));

    // 9. /thread (empty arg returns usage; named arg creates a project thread)
    let r_thread0 = send_cmd(port, "/thread", "c-thread-0").await;
    assert!(r_thread0["reply"]["text"].as_str().unwrap().contains("Usage: `/thread <name>`"));
    let r_thread1 = send_cmd(port, "/thread acme", "c-thread-1").await;
    assert!(r_thread1["reply"]["text"].as_str().unwrap().contains("Created project thread **acme**"));
    assert_eq!(app.threads.list().len(), 1);

    // 10. Non-command paths like /root/seimei and unknown /foo pass through to dispatcher normally.
    let r_path = send_cmd(port, "/root/seimei", "c-path").await;
    assert_eq!(r_path["mode"], "dispatcher");
    assert!(r_path.get("reply").is_none());
    assert_eq!(r_path["event"]["text"], "/root/seimei");

    let r_unknown = send_cmd(port, "/unknown foo bar", "c-unknown").await;
    assert_eq!(r_unknown["mode"], "dispatcher");
    assert!(r_unknown.get("reply").is_none());

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn skill_dispatch_preserves_user_text_and_works_in_main_and_project_threads() {
    let base = temp_dir("skills");
    let (state, work, thread_work) = (base.join("state"), base.join("work"), base.join("thread-work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&thread_work).unwrap();
    let _env = SkillsEnv::set(&base.join("home"));
    write_skill(&work, "main-skill", "---\nname: main-skill\ndescription: Main workspace skill\n---\n");
    write_skill(&thread_work, "thread-skill", "---\nname: thread-skill\ndescription: Thread skill\n---\n");

    let (app, port, handle) = start_server(&state, &work).await;

    // Main dispatch keeps the typed slash message in the log and goes through the normal dispatcher path.
    let r = send_cmd(port, "/main-skill review the diff", "c-skill-main").await;
    assert_eq!(r["mode"], "dispatcher");
    assert!(r.get("reply").is_none());
    assert_eq!(r["event"]["type"], "user");
    assert_eq!(r["event"]["text"], "/main-skill review the diff");

    let r_noargs = send_cmd(port, "/main-skill", "c-skill-main-noargs").await;
    assert_eq!(r_noargs["mode"], "dispatcher");
    assert_eq!(r_noargs["event"]["text"], "/main-skill");

    // Path-like messages and unknown slash tokens still pass through untouched.
    let r_path = send_cmd(port, "/root/seimei/crates/server", "c-skill-path").await;
    assert_eq!(r_path["mode"], "dispatcher");
    assert_eq!(r_path["event"]["text"], "/root/seimei/crates/server");
    let r_unknown = send_cmd(port, "/not-a-skill foo", "c-skill-unknown").await;
    assert_eq!(r_unknown["mode"], "dispatcher");
    assert_eq!(r_unknown["event"]["text"], "/not-a-skill foo");

    let (status, created) = http_json(
        port,
        "POST",
        "/api/threads",
        Some(&json!({"name": "Skills thread", "cwd": thread_work.display().to_string()})),
    )
    .await;
    assert_eq!(status, 200, "{created}");
    let tid = created["thread"]["id"].as_str().expect("thread id").to_string();

    // GET /api/commands?thread=<id> uses the thread's cwd; unknown threads fall back to Main.
    let (status, thread_cmds) = http_json(port, "GET", &format!("/api/commands?thread={tid}"), None).await;
    assert_eq!(status, 200);
    let thread_names: Vec<&str> = thread_cmds.as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(thread_names.contains(&"thread-skill"), "{thread_cmds}");
    assert!(!thread_names.contains(&"main-skill"), "{thread_cmds}");
    let (status, fallback_cmds) = http_json(port, "GET", "/api/commands?thread=missing", None).await;
    assert_eq!(status, 200);
    let fallback_names: Vec<&str> =
        fallback_cmds.as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(fallback_names.contains(&"main-skill"), "{fallback_cmds}");
    assert!(!fallback_names.contains(&"thread-skill"), "{fallback_cmds}");

    // Project-thread dispatch: original text stays in the thread log and the dispatcher receives the turn.
    let (status, sent) = http_json(
        port,
        "POST",
        &format!("/api/threads/{tid}/send"),
        Some(&json!({"text": "/thread-skill check status", "cid": "c-skill-thread"})),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert_eq!(sent["mode"], "dispatcher");
    assert!(sent.get("reply").is_none());
    assert_eq!(sent["event"]["text"], "/thread-skill check status");

    // Thread /help includes the thread-local skill.
    let (status, help) = http_json(
        port,
        "POST",
        &format!("/api/threads/{tid}/send"),
        Some(&json!({"text": "/help", "cid": "c-skill-thread-help"})),
    )
    .await;
    assert_eq!(status, 200, "{help}");
    let help_text = help["reply"]["text"].as_str().unwrap();
    assert!(help_text.contains("/thread-skill") && help_text.contains("Thread skill"), "{help_text}");
    assert!(!help_text.contains("/main-skill"), "{help_text}");

    // No inline command reply was logged for the skill dispatches.
    assert!(!app.events.after(0).iter().any(|e| e["type"] == "assistant" && e.get("command").is_some()));
    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}
