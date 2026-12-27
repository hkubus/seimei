//! Side threads on the fake agent CLI, wired as the server wires them: a thread from a chat message, its title, unread, its summary, sending it to seimei, archive, the dispatcher's threads tool and offer, a shikigami made from it, and a restart.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::workers::{Agent, NewThread, Quote, Summon, Worker};
use serde_json::{Map, Value, json};

use crate::dispatcher::{after, app, app_on, turn, until};

fn log(w: &Worker) -> Vec<Value> {
    w.log.after(0).iter().map(|e| (**e).clone()).collect()
}

async fn idle(w: &Arc<Worker>) -> bool {
    let w = w.clone();
    until(20, move || w.state() == "idle").await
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
    let first = app(&state, &work);
    let task = tokio::spawn(first.dispatcher.clone().run());
    let pool = first.pool.clone();

    // A message of seimei's to ask about on the side.
    let evs = turn(&first, "the z13 ships with a kryosheet").await;
    let reply = evs.iter().find(|e| e["type"] == "assistant").unwrap().clone();
    let quote = Quote { id: reply["id"].as_i64().unwrap(), text: reply["text"].as_str().unwrap().into() };

    // The user's thread: its first reply names it and loses the title line; the session got the quote as context.
    let t = NewThread {
        text: "how much pressure does it need?".into(),
        quote: Some(quote.clone()),
        ..NewThread::default()
    };
    let w = pool.start_thread(t).await.unwrap();
    assert!(idle(&w).await);
    assert_eq!(w.name(), "fake topic");
    let evs = log(&w);
    let asked = evs.iter().find(|e| e["type"] == "user").unwrap();
    assert_eq!((&asked["text"], &asked["quote_id"]), (&json!("how much pressure does it need?"), &json!(quote.id)));
    let said = evs.iter().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(said.starts_with("Echo: [About this message in seimei's chat:"), "{said}");
    assert!(!said.contains("title:"));
    // Not a shikigami: no worker row, no board item, no report to seimei.
    assert!(pool.all().is_empty() && pool.listing()["list"].as_array().unwrap().is_empty());
    assert_eq!(first.board.lock().unwrap().snapshot()["tasks"].as_array().map_or(0, |t| t.len()), 0);

    // Unread until seen.
    assert_eq!(pool.thread_row(&w)["unread"], 1);
    assert_eq!(pool.thread_listing()["list"][0]["id"], json!(w.id));
    pool.thread_seen(&w, w.log.last_id());
    assert_eq!(pool.thread_row(&w)["unread"], 0);

    // Its summary comes back without a trace in its log.
    let before = log(&w).len();
    assert_eq!(pool.thread_summary(&w).await.unwrap(), "the thread in short: reuse the sheet.");
    assert!(idle(&w).await);
    assert_eq!(log(&w).len(), before);

    // Send: the user's message in the chat, tagged and answering the quoted message; seimei answers it.
    let from = first.events.last_id();
    first.dispatcher.send_from_thread("reuse the sheet", (&w.id, &w.name()), first.events.get(quote.id).as_deref());
    pool.thread_sent(&w);
    let answered = |evs: &[Value]| evs.iter().any(|e| e["type"] == "assistant");
    assert!(until(20, || answered(&after(&first, from)) && !first.dispatcher.busy()).await);
    let sent = after(&first, from).into_iter().find(|e| e["type"] == "user").unwrap();
    assert_eq!(
        (&sent["thread"], &sent["thread_name"], &sent["quote_id"]),
        (&json!(w.id), &json!("fake topic"), &json!(quote.id))
    );
    let got = heard(&base);
    let last = got.last().unwrap();
    assert!(last.starts_with("[re: ") && last.contains("[from the side thread \"fake topic\""), "{last}");
    assert_eq!(pool.thread_row(&w)["sent"], 1);

    // Archive by hand: out of the open list until it is active again.
    pool.set_thread_archived(&w, true).unwrap();
    assert_eq!(pool.thread_row(&w)["archived"], true);
    assert_eq!(pool.thread_listing()["archived"], 1);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    pool.thread_say(&w, "and the screws?", None, vec![], false, Map::new()).await.unwrap();
    assert!(idle(&w).await);
    assert_eq!(pool.thread_row(&w)["archived"], false);

    // The dispatcher's tool: list, then a message from seimei whose answer comes back to it.
    let evs = turn(&first, "!call threads {\"action\": \"list\"}").await;
    let listed = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(listed.contains(&w.id) && listed.contains("\"fake topic\""), "{listed}");
    let call =
        format!("!call threads {{\"action\": \"send\", \"thread\": \"{}\", \"text\": \"check the mount\"}}", w.id);
    turn(&first, &call).await;
    let from_seimei = |w: &Worker| log(w).iter().any(|e| e["type"] == "user" && e["from"] == "seimei");
    assert!(from_seimei(&w));
    assert!(idle(&w).await);
    let back = |base: &Path| {
        heard(base).iter().any(|h| h.contains("side thread \"fake topic\"") && h.contains("answered your message"))
    };
    assert!(until(20, || back(&base)).await, "{:?}", heard(&base));

    // seimei starts a thread on a chat message of its own.
    let call = "!call threads {\"action\": \"start\", \"text\": \"look into it\", \"quote\": \"the z13 ships with a kryosheet\"}";
    let evs = turn(&first, call).await;
    let said = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    assert!(said.starts_with("Started the side thread"), "{said}");
    let mine = pool.threads().into_iter().find(|t| t.id != w.id).unwrap();
    assert_eq!(pool.thread_row(&mine)["by"], "seimei");
    assert!(from_seimei(&mine));

    // An offer goes under the turn's reply when the turn ends.
    let evs = turn(&first, "!call threads {\"action\": \"offer\"}").await;
    assert!(until(10, || first.events.after(0).iter().any(|e| e["type"] == "offer")).await);
    let offer = first.events.after(0).iter().rev().find(|e| e["type"] == "offer").unwrap().clone();
    let reply = evs.iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert_eq!(offer["re"], reply["id"]);

    // Make it a shikigami: it summons with the thread as context, and the thread goes read-only.
    let s = Summon {
        name: "repaste-check".into(),
        task: "compare the temps".into(),
        cwd: work.display().to_string(),
        model: "sonnet".into(),
        effort: Some("high".into()),
        context: "256k".into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: None,
        worktree: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message: vec![],
        max_peer_turns: None,
        swarm: None,
        swarm_member: None,
    };
    let sw = pool.thread_to_shikigami(&w, s).await.unwrap();
    assert!(sw.rec().task.starts_with("compare the temps") && sw.rec().task.contains("[user] how much pressure"));
    assert_eq!(pool.thread_row(&w)["shikigami"], json!(sw.id));
    assert!(pool.thread_say(&w, "more?", None, vec![], false, Map::new()).await.is_err());

    // A restart keeps the threads.
    task.abort();
    pool.close_all().await;
    drop(first);
    let second = app(&state, &work);
    let again = second.pool.thread(&w.id).unwrap();
    assert_eq!((again.name(), again.state()), ("fake topic".to_string(), "idle".to_string()));
    assert_eq!(second.pool.threads().len(), 2);
    assert!(second.pool.all().iter().all(|x| !x.is_thread()));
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
    let pool = first.pool.clone();

    // Picks the dispatcher's ACP harness and model, strips the leading title line, and renames the thread.
    let t = NewThread { text: "!say title: acp tangent\\nfound the answer".into(), ..NewThread::default() };
    let w = pool.start_thread(t).await.unwrap();
    assert!(idle(&w).await);
    assert_eq!(w.rec().harness.as_deref(), Some("acp:fake"));
    assert_eq!(w.rec().model, "opus");
    assert_eq!(w.name(), "acp tangent");
    let last = log(&w).into_iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert_eq!(last["text"], "found the answer");

    // Side threads receive the seimei MCP server just like the dispatcher.
    pool.thread_say(&w, "!mcp", None, vec![], false, Map::new()).await.unwrap();
    assert!(idle(&w).await);
    let mcp = log(&w).into_iter().rev().find(|e| e["type"] == "assistant").unwrap();
    let mcp_text = mcp["text"].as_str().unwrap_or("");
    assert!(mcp_text.contains("\"name\": \"seimei\""), "{mcp_text}");

    // Commands raise an approval card mirrored into both the thread log and main events; approving lets them run.
    let before_ev = first.events.last_id();
    let w_send = w.clone();
    let pool_send = pool.clone();
    let send_task = tokio::spawn(async move {
        pool_send.thread_say(&w_send, "!tool ls", None, vec![], false, Map::new()).await
    });
    assert!(
        until(20, || first.events.after(before_ev).iter().any(|e| e["type"] == "approval")).await,
        "expected approval card for side thread command"
    );
    let card = first.events.after(before_ev).into_iter().find(|e| e["type"] == "approval").unwrap();
    let aid = card["aid"].as_str().unwrap().to_string();
    assert!(log(&w).iter().any(|e| e["type"] == "approval" && e["aid"] == json!(aid)));
    assert!(first.approvals.decide(&aid, true, Some("once".into()), None));
    send_task.await.unwrap().unwrap();
    assert!(idle(&w).await);
    assert!(log(&w).iter().any(|e| e["type"] == "approval_done" && e["aid"] == json!(aid)));

    // Reads work outside denied paths, while denied paths are blocked without a card.
    let before_denied = first.events.last_id();
    pool.thread_say(&w, "!dshcall read_file {\"Path\": \"/etc/hostname\"}", None, vec![], false, Map::new())
        .await
        .unwrap();
    assert!(idle(&w).await);
    let read_ok = log(&w).into_iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert!(read_ok["text"].as_str().unwrap_or("").starts_with("Ran it"), "{read_ok}");

    let secret = format!("!dshcall read_file {{\"Path\": \"{}\"}}", denied.display());
    pool.thread_say(&w, &secret, None, vec![], false, Map::new()).await.unwrap();
    assert!(idle(&w).await);
    let read_no = log(&w).into_iter().rev().find(|e| e["type"] == "assistant").unwrap();
    assert!(read_no["text"].as_str().unwrap_or("").starts_with("Did not run it"), "{read_no}");
    assert!(first.events.after(before_denied).iter().all(|e| e["type"] != "approval"));

    // Permission mode changes persist on the thread record.
    w.set_mode("acceptEdits").await.unwrap();
    assert_eq!(pool.thread_row(&w)["mode"], json!("acceptEdits"));

    // Quiet summary returns the answer without leaving events in the thread's log.
    let before = log(&w).len();
    let summary = pool.thread_summary(&w).await.unwrap();
    assert!(summary.contains("The user sends this thread"), "{summary}");
    assert!(idle(&w).await);
    assert_eq!(log(&w).len(), before);

    // Restart keeps the ACP thread record, harness, model, and permission mode.
    pool.close_all().await;
    pool.acp.close_all().await;
    drop(first);
    let second = make();
    let again = second.pool.thread(&w.id).unwrap();
    assert_eq!(again.name(), "acp tangent");
    assert_eq!(again.rec().harness.as_deref(), Some("acp:fake"));
    assert_eq!(again.rec().model, "opus");
    assert_eq!(second.pool.thread_row(&again)["mode"], json!("acceptEdits"));

    // Deleting a thread removes it from the pool and disk.
    let log_path = state.join("threads").join(format!("{}.jsonl", again.id));
    assert!(log_path.exists());
    second.pool.delete_thread(&again).await.unwrap();
    assert!(second.pool.thread(&again.id).is_none());
    assert!(!log_path.exists());
}
