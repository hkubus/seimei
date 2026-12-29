//! Project threads on the fake CLIs: immediate creation without an initial message, settings updates, pinning,
//! archiving, strict card/worker isolation, project-lead hierarchy (depth <= 2, worker_budget, notify_main),
//! thread task project defaulting and session rollover, ACP threads, deletion with worker fallback to Main, and restarts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::threads::{CreateThread, ProjectThread, UpdateThread};
use seimei_core::workers::{Agent, Summon};
use serde_json::{Value, json};

use crate::dispatcher::{after, app, app_on, turn, until};

fn log(t: &ProjectThread) -> Vec<Value> {
    t.log.after(0).iter().map(|e| (**e).clone()).collect()
}

async fn thread_turn(t: &Arc<ProjectThread>, text: &str) -> Vec<Value> {
    let from = t.log.last_id();
    t.dispatcher.send(text, &[], vec![], &[], None, None);
    let tc = t.clone();
    assert!(
        until(20, move || {
            let evs = tc.log.after(from);
            !tc.dispatcher.busy() && evs.iter().any(|e| e["type"] == "assistant")
        })
        .await,
        "thread turn timed out: {:?}",
        t.log.after(from)
    );
    t.log.after(from).into_iter().map(|e| (*e).clone()).collect()
}

#[test]
fn threads_on_the_fake_cli() {
    let base = std::env::temp_dir().join(format!("seimei-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, agent) = (base.join("state"), base.join("work"), base.join("agent"));
    for d in [&state, &work, &agent, &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", &agent);
    env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("SEIMEI_BATCH", "0.2");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run(base.clone(), state, work.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

fn heard(base: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

async fn run(base: PathBuf, state: PathBuf, work: PathBuf) {
    let first = Arc::new(app(&state, &work));
    let task = tokio::spawn(first.dispatcher.clone().run());
    first.threads.start();

    // 1. Create a project thread immediately with no initial message; defaults project from folder.
    let proj_dir = work.join("acme-app");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let t = first
        .threads
        .create(CreateThread {
            name: "Acme".into(),
            cwd: Some(proj_dir.display().to_string()),
            pinned: true,
            ..CreateThread::default()
        })
        .unwrap();
    assert_eq!(t.name(), "Acme");
    assert_eq!(t.project(), "acme-app");
    assert_eq!(first.threads.row(&t)["pinned"], true);
    assert_eq!(first.threads.row(&t)["archived"], false);
    assert_eq!(first.threads.row(&t)["state"], "idle");
    assert!(log(&t).is_empty(), "creating a thread does not require an initial message");

    // One active thread per project: creating a second thread for acme-app is rejected.
    let dup =
        first.threads.create(CreateThread { cwd: Some(proj_dir.display().to_string()), ..CreateThread::default() });
    assert!(dup.is_err() && dup.err().unwrap().contains("already exists"));

    // 2. Chat directly inside the thread: reply stays isolated from Main's events.jsonl and bumps unread until seen.
    let main_before = first.events.last_id();
    let evs = thread_turn(&t, "check the router").await;
    let said = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(said.contains("check the router"), "{said}");
    assert!(after(&first, main_before).is_empty(), "thread chat must not write into Main's events.jsonl");
    assert_eq!(first.threads.row(&t)["unread"], 1);
    first.threads.seen(&t.id, t.log.last_id());
    assert_eq!(first.threads.row(&t)["unread"], 0);

    // 3. Settings PATCH: rename, archive/unarchive, mode change.
    first
        .threads
        .update(
            &t.id,
            UpdateThread {
                name: Some("Acme Backend".into()),
                mode: Some("acceptEdits".into()),
                archived: Some(true),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(t.name(), "Acme Backend");
    assert_eq!(first.threads.row(&t)["mode"], "acceptEdits");
    assert_eq!(first.threads.row(&t)["archived"], true);
    assert_eq!(first.threads.listing()["archived"], 1);
    first.threads.update(&t.id, UpdateThread { archived: Some(false), ..UpdateThread::default() }).await.unwrap();
    assert_eq!(first.threads.row(&t)["archived"], false);

    // 4. Thread tasks default project to thread.project(), and rollover starts a fresh thread session.
    let evs =
        thread_turn(&t, "!call tasks {\"action\": \"add\", \"title\": \"Ship metrics endpoint\", \"owner\": \"user\"}")
            .await;
    let task_reply = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(!task_reply.starts_with("ERROR "), "{task_reply}");
    let tasks = first.board.lock().unwrap().snapshot()["tasks"].as_array().cloned().unwrap_or_default();
    assert!(tasks.iter().any(|item| item["title"] == "Ship metrics endpoint" && item["project"] == "acme-app"));
    let old_sid = t.session_id();
    t.dispatcher.rollover().await.unwrap();
    assert_ne!(t.session_id(), old_sid, "rollover should start a fresh thread session");

    // 5. Cross-thread tool from Main: list, send (reply wakes Main), and project-lead create with goal + worker_budget.
    let evs = turn(&first, "!call threads {\"action\": \"list\"}").await;
    let listed = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(listed.contains(&t.id) && listed.contains("\"Acme Backend\"") && listed.contains("acme-app"), "{listed}");

    let call = format!("!call threads {{\"action\": \"send\", \"thread\": \"{}\", \"text\": \"status check\"}}", t.id);
    turn(&first, &call).await;
    assert!(log(&t).iter().any(|e| e["type"] == "user" && e["from"] == "seimei"));
    let back = |base: &Path| {
        heard(base).iter().any(|h| h.contains("thread \"Acme Backend\"") && h.contains("answered your message"))
    };
    assert!(until(20, || back(&base)).await, "{:?}", heard(&base));

    let lead_call = format!(
        "!call threads {{\"action\": \"create\", \"name\": \"Infra Lead\", \"cwd\": \"{}\", \"goal\": \"upgrade cluster\", \"worker_budget\": 6, \"text\": \"start audit\"}}",
        work.display()
    );
    let evs = turn(&first, &lead_call).await;
    let lead_reply = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(lead_reply.contains("Created project thread \"Infra Lead\""), "{lead_reply}");
    let lead = first.threads.find("Infra Lead").expect("project-lead thread created");
    assert_eq!(lead.worker_budget(), Some(6));
    assert_eq!(lead.meta().spawned_by.as_deref(), Some("main"));
    assert_eq!(lead.meta().goal.as_deref(), Some("upgrade cluster"));
    let lead_back = |base: &Path| {
        heard(base).iter().any(|h| h.contains("thread \"Infra Lead\"") && h.contains("answered your message"))
    };
    assert!(until(20, || lead_back(&base)).await, "{:?}", heard(&base));

    // 6. Hierarchy depth <= 2: a project thread cannot create nested threads, and notify_main wakes Main cleanly.
    let nested = thread_turn(&lead, "!call threads {\"action\": \"create\", \"name\": \"Sub\"}").await;
    let nested_txt =
        nested.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(nested_txt.contains("Only Main can create project threads"), "{nested_txt}");

    let _ = thread_turn(
        &lead,
        "!call threads {\"action\": \"notify_main\", \"kind\": \"milestone\", \"text\": \"gate pass green\"}",
    )
    .await;
    let milestone = |base: &Path| {
        heard(base).iter().any(|h| h.contains("thread \"Infra Lead\"") && h.contains("milestone: gate pass green"))
    };
    assert!(until(20, || milestone(&base)).await, "{:?}", heard(&base));

    // 7. Strict card & worker isolation: a shikigami owned by a project thread reports ONLY into that thread.
    let main_id = first.events.last_id();
    let t_id_before = t.log.last_id();
    let w = first
        .pool
        .summon(Summon {
            account: None,
            name: "scoped-worker".into(),
            task: "!event".into(),
            cwd: proj_dir.display().to_string(),
            model: "sonnet".into(),
            effort: Some("low".into()),
            context: "256k".into(),
            subagents: String::new(),
            project: Some(t.project()),
            link: None,
            tools: vec![],
            mode: None,
            harness: None,
            worktree: None,
            quiet: false,
            ephemeral: true,
            timeout_mins: None,
            handoff_from: None,
            role: None,
            can_message: vec![],
            max_peer_turns: None,
            channels: vec![],
            max_channel_messages: None,
            owner_thread: Some(t.id.clone()),
        })
        .await
        .unwrap();
    let wc = w.clone();
    assert!(until(20, move || wc.state() == "done").await, "{}", w.state());
    assert!(
        until(15, || t.log.after(t_id_before).iter().any(|e| e["type"] == "worker" && e["event"] == "done")).await,
        "thread log should receive its owned worker's report card"
    );
    assert!(
        !after(&first, main_id).iter().any(|e| e["type"] == "worker" && e["worker"] == json!(w.id)),
        "Main events.jsonl must NOT receive a thread-owned worker's report card: {:?}",
        after(&first, main_id)
    );
    assert_eq!(first.pool.info(&w.rec())["owner_thread"], json!(t.id));
    assert_eq!(first.pool.info(&w.rec())["owner_thread_name"], json!("Acme Backend"));

    // 8. Deleting a thread reassigns its owned workers to Main and cleans up files.
    let log_path = state.join("threads").join(format!("{}.jsonl", t.id));
    assert!(log_path.exists());
    first.threads.delete(&t.id).await.unwrap();
    assert!(first.threads.get(&t.id).is_none());
    assert!(!log_path.exists());
    assert_eq!(w.rec().owner_thread, None, "deleted thread's workers must fall back to Main");

    // 9. Restart preserves remaining threads, project-lead metadata, and session ids.
    task.abort();
    first.threads.close_all().await;
    first.pool.close_all().await;
    drop(first);

    // Inject a legacy side-thread entry alongside the real project thread to verify migration auto-archives it.
    let threads_file = state.join("threads.json");
    let mut saved: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&threads_file).unwrap()).unwrap();
    saved.push(json!({
        "id": "oldside1",
        "name": "random side question",
        "cwd": work.display().to_string(),
        "model": "sonnet",
        "session_id": "legacy-sid",
        "state": "idle",
        "created": 1700000000.0,
        "updated": 1700000000.0,
        "summary": "old answer",
        "started": true,
        "thread": {"quote": null, "by": "", "named": true, "seen": 0, "sent": 0}
    }));
    std::fs::write(&threads_file, serde_json::to_string_pretty(&saved).unwrap()).unwrap();

    let second = app(&state, &work);
    let again = second.threads.get(&lead.id).expect("lead thread survives restart");
    assert_eq!(again.name(), "Infra Lead");
    assert_eq!(again.worker_budget(), Some(6));
    assert_eq!(again.meta().goal.as_deref(), Some("upgrade cluster"));
    let legacy = second.threads.get("oldside1").expect("legacy side-thread preserved on disk");
    assert!(legacy.archived(), "legacy side-threads auto-archive during migration");
    assert_eq!(second.threads.listing()["list"].as_array().unwrap().len(), 1);
    assert_eq!(second.threads.listing()["archived"], 1);
}

#[test]
fn acp_threads_on_the_fake_agent() {
    let base = std::env::temp_dir().join(format!("seimei-threads-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("SEIMEI_BATCH", "0.2");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_acp(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_acp(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let denied = state.join("auth.json");
    let make = || {
        let app = app_on(&state, &work, "harness = \"acp:fake\"");
        let agent = Agent {
            account_command: None,
            command: root.join("tests/fakes/acp.py").display().to_string(),
            args: vec![],
            env: vec![
                ("FAKE_ACP_DIR".into(), fake.display().to_string()),
                ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ],
            protocol: "acp".into(),
            model: Some("agent-default".into()),
            models: vec!["agent-default".into(), "opus".into()],
        };
        app.pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
        app.pool.deny_paths.set(vec![denied.display().to_string()]).unwrap();
        app
    };

    let first = make();
    first.threads.start();

    // 1. Create an ACP project thread inheriting Main's ACP harness and model.
    let t = first
        .threads
        .create(CreateThread {
            name: "ACP Project".into(),
            cwd: Some(work.display().to_string()),
            ..CreateThread::default()
        })
        .unwrap();
    assert_eq!(t.meta().harness, "acp:fake");
    let evs = thread_turn(&t, "!say ready on acp").await;
    let last = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert_eq!(last["text"], "ready on acp");

    // 2. Project threads receive the seimei MCP server just like Main.
    let evs = thread_turn(&t, "!mcp").await;
    let mcp_text = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap_or("");
    assert!(mcp_text.contains("\"name\": \"seimei\""), "{mcp_text}");

    // 3. Approval cards land ONLY in the thread's log (never Main's events.jsonl) and mirror onto SSE as "w".
    let main_before = first.events.last_id();
    let mut sse = first.events.subscribe();
    let t_before = t.log.last_id();
    t.dispatcher.send("!tool ls", &[], vec![], &[], None, None);
    let mut mirrored_aid = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_millis(200), sse.recv()).await
            && ev["type"] == "w"
            && ev["worker"] == json!(t.id)
            && ev["ev"]["type"] == "approval"
        {
            mirrored_aid = ev["ev"]["aid"].as_str().map(String::from);
            break;
        }
    }
    let aid = mirrored_aid.expect("expected SSE-mirrored approval card for ACP thread command");
    assert!(
        t.log
            .after(t_before)
            .iter()
            .any(|e| e["type"] == "approval" && e["aid"] == json!(aid) && e["thread"] == json!(t.id)),
        "approval card should be stored in the thread log with thread tag"
    );
    assert!(
        !after(&first, main_before).iter().any(|e| e["type"] == "approval"),
        "thread approval card must NOT leak into Main's events.jsonl"
    );
    assert!(first.approvals.decide(&aid, true, Some("once".into()), None));
    assert!(
        until(20, || {
            !t.dispatcher.busy()
                && t.log.after(t_before).iter().any(|e| e["type"] == "approval_done" && e["aid"] == json!(aid))
        })
        .await
    );

    // 4. Reads work outside denied paths, while denied paths are blocked without opening a card.
    let evs = thread_turn(&t, "!dshcall read_file {\"Path\": \"/etc/hostname\"}").await;
    let read_ok = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert!(read_ok["text"].as_str().unwrap_or("").starts_with("Ran it"), "{read_ok}");

    let before_denied = t.log.last_id();
    let secret = format!("!dshcall read_file {{\"Path\": \"{}\"}}", denied.display());
    let evs = thread_turn(&t, &secret).await;
    let read_no = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert!(read_no["text"].as_str().unwrap_or("").starts_with("Did not run it"), "{read_no}");
    assert!(t.log.after(before_denied).iter().all(|e| e["type"] != "approval"));

    // 5. Permission mode changes persist across restart.
    first
        .threads
        .update(&t.id, UpdateThread { mode: Some("acceptEdits".into()), ..UpdateThread::default() })
        .await
        .unwrap();
    assert_eq!(first.threads.row(&t)["mode"], json!("acceptEdits"));

    first.threads.close_all().await;
    first.pool.close_all().await;
    first.pool.acp.close_all().await;
    drop(first);

    let second = make();
    let again = second.threads.get(&t.id).unwrap();
    assert_eq!(again.name(), "ACP Project");
    assert_eq!(again.meta().harness, "acp:fake");
    assert_eq!(second.threads.row(&again)["mode"], json!("acceptEdits"));

    // 6. Deleting removes log and per-thread directory.
    let log_path = state.join("threads").join(format!("{}.jsonl", again.id));
    let dir_path = state.join("threads").join(&again.id);
    assert!(log_path.exists() && dir_path.is_dir());
    second.threads.delete(&again.id).await.unwrap();
    assert!(second.threads.get(&again.id).is_none());
    assert!(!log_path.exists() && !dir_path.exists());
}
