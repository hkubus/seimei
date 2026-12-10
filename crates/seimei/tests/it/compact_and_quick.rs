//! Multi-step turn compaction metadata and concurrent quick-lane answers on both the default harness and ACP.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Apns, Fcm, Push, WebPush};
use seimei_core::workers::Agent;
use serde_json::{Value, json};

use crate::access::post_json;
use crate::dispatcher::{after, turn, until};

async fn start_app(
    state: &Path,
    work: &Path,
    keys: &str,
) -> (Arc<seimei_server::App>, u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("nofcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("noapns")),
    );
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let disp: toml::Table =
        format!("model = \"opus\"\ncwd = \"{}\"\nname = \"seimei-fake\"\n{keys}", work.display()).parse().unwrap();
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events,
            auth: None,
            origins: HashSet::from([format!("http://localhost:{port}")]),
            web: Some(state.join("noweb")),
            state: state.into(),
            push,
            dispatcher: dispatcher::Config::new(&disp, "default", "test machine", true),
            shikigami: "default".into(),
            terminal: String::new(),
            plugins,
            asr: None,
            voice: seimei_core::voice::Config::from_toml(None),
            memory: seimei_core::memory::Config::default(),
            theme: Default::default(),
        })
        .unwrap(),
    );
    if let Some(sock) = app.pool.plugins.bind_socket() {
        tokio::spawn(app.pool.plugins.clone().listen_on(sock, app.approvals.clone()));
    }
    let handle = tokio::spawn({
        let app = app.clone();
        async move {
            let _ = axum::serve(listener, seimei_server::router(app)).await;
        }
    });
    (app, port, handle)
}

async fn send_api(port: u16, body: Value) -> Value {
    let raw = body.to_string();
    let r = tokio::task::spawn_blocking(move || post_json(port, "/api/send", &[], &raw)).await.unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).expect("send json")
}

fn heard(log: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn compact_and_quick_default_harness() {
    let base = std::env::temp_dir().join(format!("seimei-compact-quick-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, agent) = (base.join("state"), base.join("work"), base.join("agent"));
    for d in [&state, &work, &agent, &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let log = base.join("heard.jsonl");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", &agent);
    env.set("FAKE_CLAUDE_LOG", &log);
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_default(state, work.canonicalize().unwrap(), log));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_default(state: PathBuf, work: PathBuf, log: PathBuf) {
    let (srv, port, http) = start_app(&state, &work, "").await;
    let disp = tokio::spawn(srv.dispatcher.clone().run());

    // Multi-step turn stamps turn_id on every step and persists turn_done on clean completion.
    let evs = turn(&srv, "!multistep").await;
    let user = evs.iter().find(|e| e["type"] == "user").unwrap();
    let tid = user["id"].as_i64().unwrap();
    let updates: Vec<&Value> = evs.iter().filter(|e| e["type"] == "update").collect();
    let tools: Vec<&Value> = evs.iter().filter(|e| e["type"] == "tool").collect();
    let results: Vec<&Value> = evs.iter().filter(|e| e["type"] == "tool_result").collect();
    let replies: Vec<&Value> = evs.iter().filter(|e| e["type"] == "assistant").collect();
    assert_eq!(updates.len(), 1, "{evs:?}");
    assert_eq!(tools.len(), 2, "{evs:?}");
    assert_eq!(results.len(), 2, "{evs:?}");
    assert_eq!(replies.len(), 2, "{evs:?}");
    for e in updates.iter().chain(&tools).chain(&results).chain(&replies) {
        assert_eq!(e["turn_id"], json!(tid), "every step carries turn_id: {e}");
        assert_eq!(e["lane"], json!("c"), "{e}");
    }
    let final_reply = replies.last().unwrap();
    assert_eq!(final_reply["text"], "All sources done.");
    let done = evs.iter().find(|e| e["type"] == "turn_done").expect("turn_done emitted");
    assert_eq!(done["lane"], json!("c"));
    assert_eq!(done["turn_id"], json!(tid));
    assert_eq!(done["final_id"], final_reply["id"]);
    assert_eq!(done["tools"], json!(2));
    assert_eq!(done["interim"], json!(1));
    assert_eq!(done["steps"], json!(3));
    assert_eq!(done["thoughts"], json!(1));
    assert!(done["duration"].as_f64().unwrap_or(-1.0) >= 0.0, "{done}");
    let st = srv.dispatcher.state();
    assert_eq!(st["busy"], json!(false));
    assert!(st.get("turn_id").is_none(), "live progress clears when idle: {st}");

    // An interrupted turn does not emit turn_done so partial progress stays expanded.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowhang", &[], vec![], &[], None, None);
    assert!(until(10, || after(&srv, from).iter().any(|e| e["type"] == "tool")).await);
    srv.dispatcher.interrupt();
    assert!(until(10, || !srv.dispatcher.busy()).await);
    let evs = after(&srv, from);
    assert!(!evs.iter().any(|e| e["type"] == "turn_done"), "interrupted turn must not compact: {evs:?}");

    // A quick question sent in parallel mode answers before a busy main task finishes.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let busy_state = srv.dispatcher.state();
    assert_eq!(busy_state["busy"], json!(true));
    assert!(busy_state["turn_steps"].as_u64().unwrap_or(0) >= 1, "{busy_state}");
    assert!(busy_state["turn_started"].as_f64().unwrap_or(0.0) > 0.0, "{busy_state}");

    let par_res = send_api(port, json!({"text": "what is 2+2?", "mode": "parallel", "cid": "cid-par"})).await;
    assert_eq!(par_res["ok"], json!(true));
    assert_eq!(par_res["mode"], json!("parallel"));
    assert_eq!(par_res["event"]["type"], json!("user"));
    assert_eq!(par_res["event"]["id"], par_res["id"]);
    assert!(par_res["id"].as_i64().unwrap_or(0) > 0, "{par_res}");
    assert_eq!(par_res["event"]["cid"], json!("cid-par"));
    assert_eq!(par_res["event"]["parallel"], json!(true));

    // The quick reply arrives while the slow task is still running.
    assert!(
        until(10, || { after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["quick"] == json!(true)) }).await,
        "{:?}",
        after(&srv, from)
    );
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && evs.iter().any(|e| e["type"] == "turn_done")
                && srv.dispatcher.state()["quick_busy"] == json!(0)
        })
        .await,
        "{:?}",
        after(&srv, from)
    );

    let evs = after(&srv, from);
    let slow_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let quick_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "what is 2+2?").unwrap();
    assert_eq!(quick_user["parallel"], json!(true));
    let quick_reply = evs.iter().find(|e| e["type"] == "assistant" && e["quick"] == json!(true)).unwrap();
    let slow_final = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Long task finished.").unwrap();
    assert!(
        quick_reply["id"].as_i64().unwrap() < slow_final["id"].as_i64().unwrap(),
        "quick answer should land before slow task finishes: {evs:?}"
    );
    assert_eq!(quick_reply["re"], quick_user["id"]);
    assert_eq!(quick_reply["re_pin"], json!(true));
    assert_eq!(quick_reply["turn_id"], quick_user["id"]);
    assert_ne!(quick_reply["turn_id"], slow_user["id"]);
    let slow_done =
        evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_user["id"]).expect("slow task turn_done");
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert_eq!(slow_done["tools"], json!(2));
    assert_eq!(slow_done["interim"], json!(1));
    assert_eq!(slow_done["steps"], json!(3));

    // A quick answer with a read-only tool call emits its own isolated turn_done.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    send_api(port, json!({"text": "!quicktool", "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().filter(|e| e["type"] == "turn_done").count() == 2
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let q_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!quicktool").unwrap();
    let q_reply = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Quick looked it up.").unwrap();
    let q_tool = evs.iter().find(|e| e["type"] == "tool" && e["quick"] == json!(true)).unwrap();
    assert_eq!(q_tool["turn_id"], q_user["id"]);
    let q_done = evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == q_user["id"]).unwrap();
    assert_eq!(q_done["final_id"], q_reply["id"]);
    assert_eq!(q_done["tools"], json!(1));
    assert_eq!(q_done["thoughts"], json!(1));

    // The dispatcher receives the quiet note about the quick answer on its next turn.
    let _ = turn(&srv, "next turn").await;
    assert!(
        heard(&log)
            .iter()
            .any(|m| m.contains("While you were busy, the user asked in chat:") && m.contains("Answered alongside:")),
        "quiet note should reach dispatcher: {:?}",
        heard(&log)
    );

    // Quick lane can call allowlisted seimei orchestration tools (e.g. starting a side thread) and blocks disallowed ones.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    send_api(
        port,
        json!({"text": r#"!quickcall threads {"action":"start","text":"check the docs"}"#, "mode": "parallel"}),
    )
    .await;
    send_api(port, json!({"text": r#"!quickcall archive {"worker":"w1"}"#, "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().any(|e| {
                    e["type"] == "assistant"
                        && e["quick"] == json!(true)
                        && e["text"].as_str().unwrap_or("").contains("Started the side thread")
                })
                && evs.iter().any(|e| {
                    e["type"] == "assistant"
                        && e["quick"] == json!(true)
                        && e["text"].as_str().unwrap_or("").contains("ERROR Tool 'archive' is not allowed")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    assert!(!srv.pool.threads().is_empty(), "alongside threads start should create a side thread");
    let _ = turn(&srv, "sync after quick action").await;
    assert!(
        heard(&log).iter().any(|m| m.contains("Actions taken alongside:")
            && m.contains("threads")
            && m.contains("Answered alongside:")),
        "quiet note should record alongside orchestration actions: {:?}",
        heard(&log)
    );

    // Parallel mode while idle falls back to the main dispatcher.
    let from = srv.events.last_id();
    let disp_res = send_api(port, json!({"text": "idle fallback", "mode": "parallel", "cid": "cid-disp"})).await;
    assert_eq!(disp_res["ok"], json!(true));
    assert_eq!(disp_res["mode"], json!("dispatcher"));
    assert_eq!(disp_res["event"]["type"], json!("user"));
    assert_eq!(disp_res["event"]["id"], disp_res["id"]);
    assert!(disp_res["id"].as_i64().unwrap_or(0) > 0, "{disp_res}");
    assert_eq!(disp_res["event"]["cid"], json!("cid-disp"));
    assert!(
        until(10, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "assistant")
        })
        .await
    );
    let reply = after(&srv, from).into_iter().find(|e| e["type"] == "assistant").unwrap();
    assert!(reply["text"].as_str().unwrap().starts_with("Echo: "), "idle goes to dispatcher: {reply}");
    assert!(reply.get("quick").is_none(), "{reply}");

    // Parallel mode while a dispatcher approval card is open routes to the dispatcher to settle the card.
    let from = srv.events.last_id();
    srv.dispatcher.send("!approve", &[], vec![], &[], None, None);
    assert!(until(10, || srv.approvals.dispatcher_open()).await);
    send_api(port, json!({"text": "skip that instead", "mode": "parallel"})).await;
    assert!(
        until(10, || {
            !srv.approvals.dispatcher_open()
                && !srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "approval_done")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert!(
        !evs.iter().any(|e| e["quick"] == json!(true)),
        "open approval card must route to dispatcher, not quick lane: {evs:?}"
    );

    // Explicit queue mode logs queued=true and runs cleanly as its own turn after the active task finishes.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    let queue_res = send_api(port, json!({"text": "queued follow-up", "mode": "queue", "cid": "cid-queue"})).await;
    assert_eq!(queue_res["ok"], json!(true));
    assert_eq!(queue_res["mode"], json!("queue"));
    assert_eq!(queue_res["event"]["type"], json!("user"));
    assert_eq!(queue_res["event"]["id"], queue_res["id"]);
    assert!(queue_res["id"].as_i64().unwrap_or(0) > 0, "{queue_res}");
    assert_eq!(queue_res["event"]["cid"], json!("cid-queue"));
    assert_eq!(queue_res["event"]["queued"], json!(true));
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["queued"] == json!(0)
                && evs
                    .iter()
                    .any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("queued follow-up"))
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let q_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "queued follow-up").unwrap();
    assert_eq!(q_user["queued"], json!(true));
    let slow_done = evs
        .iter()
        .find(|e| e["type"] == "turn_done" && e["turn_id"] != q_user["id"])
        .expect("slowtask should finish cleanly before queued follow-up");
    let follow_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("queued follow-up"))
        .unwrap();
    assert!(
        slow_done["id"].as_i64().unwrap() < follow_reply["id"].as_i64().unwrap(),
        "queued follow-up should run after slow task completes: {evs:?}"
    );
    assert_eq!(follow_reply["re"], q_user["id"]);
    assert_eq!(follow_reply["turn_id"], q_user["id"]);

    // Quick-lane handoff: actionable Alongside request emits compact handoff note (no refusal bubble) and runs after main task.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    send_api(port, json!({"text": "!quickhandoff please deploy", "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && srv.dispatcher.state()["queued"] == json!(0)
                && evs
                    .iter()
                    .any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("!quickhandoff"))
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let h_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!quickhandoff please deploy").unwrap();
    let h_sys = evs
        .iter()
        .find(|e| e["type"] == "system" && e["handoff"] == json!(true))
        .expect("handoff system event emitted");
    assert_eq!(h_sys["re"], h_user["id"]);
    assert_eq!(h_sys["handoff_action"], json!("queue"));
    assert!(h_sys["text"].as_str().unwrap_or("").contains("start the requested task"), "{h_sys}");
    assert!(
        !evs.iter().any(|e| e["type"] == "assistant" && e["quick"] == json!(true)),
        "handoff must not emit a quick refusal assistant bubble: {evs:?}"
    );
    let h_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("!quickhandoff"))
        .unwrap();
    assert_eq!(h_reply["re"], h_user["id"]);
    assert!(h_reply.get("quick").is_none(), "{h_reply}");

    // Default busy send (no explicit mode) auto-routes through quick lane; `steer:` steers the running task in place.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    send_api(port, json!({"text": "!quicksteer use postgres instead"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs
                    .iter()
                    .any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("!quicksteer"))
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert_eq!(
        evs.iter().filter(|e| e["type"] == "user" && e["text"] == "!quicksteer use postgres instead").count(),
        1,
        "auto-steer must not duplicate the user event: {evs:?}"
    );
    let s_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!quicksteer use postgres instead").unwrap();
    assert_eq!(s_user["parallel"], json!(true));
    let s_sys = evs
        .iter()
        .find(|e| e["type"] == "system" && e["handoff"] == json!(true))
        .expect("steer handoff system event emitted");
    assert_eq!(s_sys["re"], s_user["id"]);
    assert_eq!(s_sys["handoff_action"], json!("steer"));
    assert!(s_sys["text"].as_str().unwrap_or("").contains("redirect the active task"), "{s_sys}");
    assert!(
        !evs.iter().any(|e| e["type"] == "assistant" && e["quick"] == json!(true)),
        "auto-steer must not emit a quick assistant bubble: {evs:?}"
    );
    let s_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("!quicksteer"))
        .unwrap();
    assert_eq!(s_reply["re"], s_user["id"]);
    assert!(s_reply.get("quick").is_none(), "{s_reply}");

    // Multi-step recurring watch/event turns carry watch_id and stamp replaces on subsequent firings.
    let from = srv.events.last_id();
    srv.dispatcher.wake("watch w1234 fired: check target\n!watchchat");
    assert!(
        until(10, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "Watch check complete: all green.")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let w_final =
        evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Watch check complete: all green.").unwrap();
    assert_eq!(w_final["watch_id"], json!("w1234"));
    let w_done =
        evs.iter().find(|e| e["type"] == "turn_done" && e["final_id"] == w_final["id"]).expect("watch turn_done");
    assert_eq!(w_done["watch_id"], json!("w1234"));
    assert!(w_done.get("replaces").is_none(), "first firing has no replaces: {w_done}");
    assert_eq!(w_done["tools"], json!(1));
    assert_eq!(w_done["interim"], json!(1));
    assert_eq!(w_done["steps"], json!(2));

    let from2 = srv.events.last_id();
    srv.dispatcher.wake("watch w1234 fired: check target\n!watchchat build passed.");
    assert!(
        until(10, || {
            let evs = after(&srv, from2);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "turn_done" && e["watch_id"] == json!("w1234"))
        })
        .await,
        "{:?}",
        after(&srv, from2)
    );
    let evs2 = after(&srv, from2);
    let w2_final =
        evs2.iter().find(|e| e["type"] == "assistant" && e["text"] == "Watch check complete: build passed.").unwrap();
    let w2_done =
        evs2.iter().find(|e| e["type"] == "turn_done" && e["final_id"] == w2_final["id"]).expect("watch 2 turn_done");
    assert_eq!(w2_done["watch_id"], json!("w1234"));
    assert_eq!(w2_done["replaces"], w_final["id"]);

    // Single-reply recurring watch (via held-reply promotion) stamps replaces on both assistant and turn_done.
    let from3 = srv.events.last_id();
    srv.dispatcher.wake("watch w9a8b7 fired: ping\n!watchplain Run 1 running");
    assert!(
        until(10, || {
            let evs = after(&srv, from3);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "turn_done" && e["watch_id"] == json!("w9a8b7"))
        })
        .await
    );
    let evs3 = after(&srv, from3);
    let p1 = evs3.iter().find(|e| e["type"] == "assistant" && e["text"] == "Run 1 running").unwrap();
    assert_eq!(p1["watch_id"], json!("w9a8b7"));
    assert!(p1.get("replaces").is_none());

    let from4 = srv.events.last_id();
    srv.dispatcher.wake("watch w9a8b7 fired: ping\n!watchplain Run 2 passed");
    assert!(
        until(10, || {
            let evs = after(&srv, from4);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "turn_done" && e["watch_id"] == json!("w9a8b7"))
        })
        .await
    );
    let evs4 = after(&srv, from4);
    let p2 = evs4.iter().find(|e| e["type"] == "assistant" && e["text"] == "Run 2 passed").unwrap();
    let p2_done = evs4.iter().find(|e| e["type"] == "turn_done" && e["final_id"] == p2["id"]).unwrap();
    assert_eq!(p2["watch_id"], json!("w9a8b7"));
    assert_eq!(p2["replaces"], p1["id"]);
    assert_eq!(p2_done["watch_id"], json!("w9a8b7"));
    assert_eq!(p2_done["replaces"], p1["id"]);

    // Watch firing while a user turn is running waits until turn_done, never overwrites the user's reply, and suppresses "ok".
    let from5 = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from5).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    srv.dispatcher.wake("watch w675eb fired: check gpu\n!watchok");
    assert!(
        until(15, || {
            let evs = after(&srv, from5);
            !srv.dispatcher.busy()
                && evs.iter().any(|e| e["type"] == "tool_result" && e["text"] == "healthy")
                && evs.iter().any(|e| e["type"] == "turn_done")
        })
        .await,
        "{:?}",
        after(&srv, from5)
    );
    let evs5 = after(&srv, from5);
    let slow_u = evs5.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let slow_final = evs5.iter().find(|e| e["type"] == "assistant" && e["text"] == "Long task finished.").unwrap();
    let slow_done = evs5.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_u["id"]).unwrap();
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert!(
        !evs5.iter().any(|e| e.get("replaces") == Some(&slow_final["id"])),
        "watch must not replace user reply: {evs5:?}"
    );
    assert!(!evs5.iter().any(|e| e["type"] == "assistant" && e["text"] == "ok"), "watch ok leaked: {evs5:?}");
    let w_tool = evs5.iter().find(|e| e["type"] == "tool" && e["summary"] == "echo check-ok").unwrap();
    assert_eq!(w_tool["lane"], json!("t"));
    assert_eq!(w_tool["watch_id"], json!("w675eb"));
    assert!(w_tool["id"].as_i64().unwrap() > slow_done["id"].as_i64().unwrap());

    // Standalone watch turn running a tool and replying "ok" stays completely silent in chat.
    let from6 = srv.events.last_id();
    let mut sub6 = srv.events.subscribe();
    srv.dispatcher.wake("watch w675eb fired: check gpu\n!watchok");
    assert!(
        until(10, || {
            let evs = after(&srv, from6);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "tool_result" && e["text"] == "healthy")
        })
        .await,
        "{:?}",
        after(&srv, from6)
    );
    while let Ok(ev) = sub6.try_recv() {
        assert_ne!(ev["type"], json!("delta"), "quiet watch must not flash deltas: {ev:?}");
        assert_ne!(ev["lane"], json!("c"), "quiet watch must not emit chat events: {ev:?}");
    }
    let evs6 = after(&srv, from6);
    assert!(!evs6.iter().any(|e| e["type"] == "assistant"), "standalone watch ok leaked: {evs6:?}");
    assert!(!evs6.iter().any(|e| e["type"] == "turn_done"), "standalone watch ok emitted turn_done: {evs6:?}");
    assert!(!evs6.iter().any(|e| e["lane"] == "c"), "standalone watch ok touched chat lane: {evs6:?}");

    disp.abort();
    http.abort();
}

#[test]
fn compact_and_quick_acp_harness() {
    let base = std::env::temp_dir().join(format!("seimei-compact-quick-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_acp(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_acp(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let (srv, port, http) = start_app(&state, &work, "harness = \"acp:fake\"").await;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_MUX".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    srv.pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();

    let disp = tokio::spawn(srv.dispatcher.clone().run());

    // Multi-step ACP turn emits turn_id on all steps and turn_done at end.
    let evs = turn(&srv, "!multistep").await;
    let user = evs.iter().find(|e| e["type"] == "user").unwrap();
    let tid = user["id"].as_i64().unwrap();
    let replies: Vec<&Value> = evs.iter().filter(|e| e["type"] == "assistant").collect();
    assert_eq!(replies.len(), 2, "{evs:?}");
    let done = evs.iter().find(|e| e["type"] == "turn_done").expect("ACP turn_done");
    assert_eq!(done["turn_id"], json!(tid));
    assert_eq!(done["final_id"], replies.last().unwrap()["id"]);
    assert_eq!(done["tools"], json!(2));
    assert_eq!(done["interim"], json!(1));
    assert_eq!(done["steps"], json!(3));
    assert_eq!(done["thoughts"], json!(1));

    // Concurrent quick read on ACP succeeds while !slowtask runs, and execute is auto-denied without a card.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    send_api(port, json!({"text": "!quickread", "mode": "parallel"})).await;
    send_api(port, json!({"text": "!tool echo hi", "mode": "parallel"})).await;

    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.")
                && evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "Quick read ok (allow-once).")
                && evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "Did not run it (reject-once).")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert!(!evs.iter().any(|e| e["type"] == "approval"), "quick lane must never open approval cards: {evs:?}");
    let slow_final = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.").unwrap();
    let quick_read =
        evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Quick read ok (allow-once).").unwrap();
    assert!(
        quick_read["id"].as_i64().unwrap() < slow_final["id"].as_i64().unwrap(),
        "ACP quick read should finish before slow task: {evs:?}"
    );
    let slow_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let slow_done = evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_user["id"]).unwrap();
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert_eq!(slow_done["tools"], json!(2));
    assert_eq!(slow_done["interim"], json!(1));
    assert_eq!(slow_done["steps"], json!(3));

    // ACP quick lane attaches the scoped seimei MCP server, allows orchestration tools, and denies disallowed tools and file edits.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await
    );
    send_api(port, json!({"text": r#"!dshcall mcp__seimei__threads {"action":"list"}"#, "mode": "parallel"})).await;
    send_api(port, json!({"text": r#"!dshcall mcp__seimei__archive {"worker":"w1"}"#, "mode": "parallel"})).await;
    send_api(port, json!({"text": r#"!dshcall write_file {"path":"/tmp/x"}"#, "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().filter(|e| e["type"] == "assistant" && e["quick"] == json!(true)).count() == 3
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert!(!evs.iter().any(|e| e["type"] == "approval"), "quick ACP permissions must not open cards: {evs:?}");
    let reply_for = |prompt: &str| {
        let uid = evs.iter().find(|e| e["type"] == "user" && e["text"] == prompt).unwrap()["id"].clone();
        evs.iter().find(|e| e["type"] == "assistant" && e["quick"] == json!(true) && e["re"] == uid).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(reply_for(r#"!dshcall mcp__seimei__threads {"action":"list"}"#), "Ran it (allow-once).");
    assert_eq!(reply_for(r#"!dshcall mcp__seimei__archive {"worker":"w1"}"#), "Did not run it (reject-once).");
    assert_eq!(reply_for(r#"!dshcall write_file {"path":"/tmp/x"}"#), "Did not run it (reject-once).");

    // ACP quick lane calls the scoped seimei MCP server over plugins.sock to start a side thread and rejects disallowed tools.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await
    );
    send_api(
        port,
        json!({"text": r#"!call seimei threads {"action":"start","text":"check acp thread"}"#, "mode": "parallel"}),
    )
    .await;
    send_api(port, json!({"text": r#"!call seimei archive {"worker":"w1"}"#, "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().filter(|e| e["type"] == "assistant" && e["quick"] == json!(true)).count() == 2
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert!(
        evs.iter().any(|e| {
            e["type"] == "assistant"
                && e["quick"] == json!(true)
                && e["text"].as_str().unwrap_or("").contains("Started the side thread")
        }),
        "ACP quick call should start a side thread via scoped seimei MCP: {evs:?}"
    );
    assert!(
        evs.iter().any(|e| {
            e["type"] == "assistant"
                && e["quick"] == json!(true)
                && e["text"].as_str().unwrap_or("").contains("Tool 'archive' is not allowed")
        }),
        "ACP quick scoped seimei MCP must reject disallowed tools: {evs:?}"
    );
    assert!(!srv.pool.threads().is_empty(), "ACP quick call should create a side thread");

    // ACP quick-lane handoff: streams "handoff: ..." suppressed and queues onto main dispatcher cleanly.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await
    );
    send_api(port, json!({"text": "!quickhandoff run action", "mode": "parallel"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && srv.dispatcher.state()["queued"] == json!(0)
                && evs.iter().any(|e| e["type"] == "system" && e["handoff"] == json!(true))
                && evs.iter().filter(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.").count() == 1
                && evs.iter().any(|e| {
                    e["type"] == "assistant"
                        && e["quick"].is_null()
                        && e["text"].as_str().unwrap_or("").contains("run the action")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let acp_h_sys = evs.iter().find(|e| e["type"] == "system" && e["handoff"] == json!(true)).unwrap();
    assert_eq!(acp_h_sys["handoff_action"], json!("queue"));
    assert!(
        !evs.iter().any(|e| e["type"] == "assistant" && e["quick"] == json!(true)),
        "ACP handoff must not emit a quick refusal assistant bubble: {evs:?}"
    );

    // ACP quick-lane auto-steer: streams "st", "eer:", "..." suppressed and steers main without duplicating user event.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await
    );
    send_api(port, json!({"text": "!quicksteer redirect task"})).await;
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["quick_busy"] == json!(0)
                && evs.iter().any(|e| e["type"] == "system" && e["handoff_action"] == json!("steer"))
                && evs.iter().any(|e| {
                    e["type"] == "assistant"
                        && e["quick"].is_null()
                        && e["text"].as_str().unwrap_or("").contains("redirect the active task")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert_eq!(
        evs.iter().filter(|e| e["type"] == "user" && e["text"] == "!quicksteer redirect task").count(),
        1,
        "ACP auto-steer must not duplicate the user event: {evs:?}"
    );
    assert!(
        !evs.iter().any(|e| e["type"] == "assistant" && e["quick"] == json!(true)),
        "ACP auto-steer must not emit a quick assistant bubble: {evs:?}"
    );

    // Give spawned session/close a moment before tearing down the runtime.
    tokio::time::sleep(Duration::from_millis(50)).await;
    disp.abort();
    http.abort();
}

#[test]
fn watch_isolation_and_quiet_ok_on_steerable_acp() {
    let base = std::env::temp_dir().join(format!("seimei-watch-steerable-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_steerable_acp_watch(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_steerable_acp_watch(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let (srv, _port, http) = start_app(&state, &work, "harness = \"acp:steer\"").await;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_STEER".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    srv.pool.agents.set(BTreeMap::from([("steer".to_string(), agent)])).unwrap();
    let disp = tokio::spawn(srv.dispatcher.clone().run());

    // 1. Recurring watch firing mid-turn on a steerable ACP agent waits for the user turn to finish.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    srv.dispatcher.wake("watch w675eb fired: check gpu\n!watchok");
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && evs.iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_wok")
                && evs.iter().any(|e| e["type"] == "turn_done")
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let slow_u = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let slow_final = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.").unwrap();
    let slow_done = evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_u["id"]).unwrap();
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert!(
        !evs.iter().any(|e| e.get("replaces") == Some(&slow_final["id"])),
        "watch must never overwrite user reply on steerable ACP: {evs:?}"
    );
    assert!(
        !evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "ok"),
        "watch ok must never appear in chat on steerable ACP: {evs:?}"
    );
    let w_tool = evs.iter().find(|e| e["type"] == "tool" && e["tool_id"] == "call_wok").unwrap();
    assert_eq!(w_tool["lane"], json!("t"));
    assert_eq!(w_tool["watch_id"], json!("w675eb"));
    assert!(w_tool["id"].as_i64().unwrap() > slow_done["id"].as_i64().unwrap());

    // 2. Standalone watch turn on steerable ACP streaming "o", "k" after a tool call emits zero chat events or deltas.
    let from2 = srv.events.last_id();
    let mut sub2 = srv.events.subscribe();
    srv.dispatcher.wake("watch w675eb fired: check gpu\n!watchok");
    assert!(
        until(10, || {
            let evs = after(&srv, from2);
            !srv.dispatcher.busy() && evs.iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_wok")
        })
        .await,
        "{:?}",
        after(&srv, from2)
    );
    while let Ok(ev) = sub2.try_recv() {
        assert_ne!(ev["type"], json!("delta"), "quiet ACP watch must not flash deltas: {ev:?}");
        assert_ne!(ev["lane"], json!("c"), "quiet ACP watch must not emit chat events: {ev:?}");
    }
    let evs2 = after(&srv, from2);
    assert!(!evs2.iter().any(|e| e["type"] == "assistant"), "standalone ACP watch ok leaked: {evs2:?}");
    assert!(!evs2.iter().any(|e| e["type"] == "turn_done"), "standalone ACP watch emitted turn_done: {evs2:?}");
    assert!(!evs2.iter().any(|e| e["lane"] == "c"), "standalone ACP watch touched chat lane: {evs2:?}");

    tokio::time::sleep(Duration::from_millis(50)).await;
    disp.abort();
    http.abort();
}

#[test]
fn fresh_episode_rollover_via_new_and_prompt_change() {
    let base = std::env::temp_dir().join(format!("seimei-episode-rollover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, agent) = (base.join("state"), base.join("work"), base.join("agent"));
    for d in [&state, &work, &agent, &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let log = base.join("heard.jsonl");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", &agent);
    env.set("FAKE_CLAUDE_LOG", &log);
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_episode_rollover(state, work.canonicalize().unwrap(), log));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_episode_rollover(state: PathBuf, work: PathBuf, log: PathBuf) {
    use seimei_core::tasks::{self, NewTask};

    let (srv, port, http) = start_app(&state, &work, "").await;
    std::fs::write(state.join("notes.md"), "Durable fact: production uses port 8417.").unwrap();
    srv.board.lock().unwrap().add(NewTask::new("Ship episode rollover", "seimei", tasks::YOU)).unwrap();
    {
        let board = srv.board.clone();
        let _ = srv.dispatcher.recall.set(Box::new(move || {
            Some(format!("## Open board items\n{}\n\n## Shikigami at work\n(none)", board.lock().unwrap().text(false)))
        }));
    }

    let disp = tokio::spawn(srv.dispatcher.clone().run());

    // Initial conversation establishes chat history and a live session id.
    let evs1 = turn(&srv, "remember alpha").await;
    assert!(evs1.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap().contains("remember alpha")));
    let (_, old_sid) = crate::dispatcher::saved(&state);

    // /new while a turn is running returns a clear busy message and never interrupts the active turn.
    let busy_from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, busy_from)
                .iter()
                .any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    let busy_new = send_api(port, json!({"text": "/new", "cid": "cid-new-busy"})).await;
    assert_eq!(busy_new["mode"], json!("command"));
    assert_eq!(busy_new["command"], json!("new"));
    assert!(busy_new["reply"]["text"].as_str().unwrap().contains("busy"), "{busy_new}");
    assert!(
        until(15, || {
            !srv.dispatcher.busy()
                && after(&srv, busy_from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Long task finished.")
        })
        .await
    );
    assert_eq!(crate::dispatcher::saved(&state).1, old_sid, "busy /new must not interrupt or reset the session");

    // Manual /new while idle runs the trajectory-only flush turn, resets to a fresh session id, and confirms inline.
    let before_new = srv.events.last_id();
    let new_res = send_api(port, json!({"text": "/new", "cid": "cid-new"})).await;
    assert_eq!(new_res["mode"], json!("command"));
    assert_eq!(new_res["command"], json!("new"));
    assert!(new_res["reply"]["text"].as_str().unwrap().contains("Started a fresh session with recap"), "{new_res}");
    let (_, new_sid) = crate::dispatcher::saved(&state);
    assert_ne!(new_sid, old_sid, "/new must spin up a brand-new harness session");

    let new_evs = after(&srv, before_new);
    let notice = new_evs
        .iter()
        .find(|e| e["type"] == "system" && e["text"] == "Started a fresh session.")
        .expect("quiet rollover notice emitted");
    assert_eq!(notice["lane"], json!("t"));
    assert_eq!(notice["quiet"], json!(true));
    assert!(notice.get("level").is_none());
    let new_uid = new_res["id"].as_i64().unwrap();
    assert_eq!(notice["episode"]["id"], json!(1));
    assert_eq!(notice["episode"]["end_id"], json!(new_uid - 1));
    assert!(
        notice["episode"]["recap"].as_str().is_some_and(|r| r.contains("Active work: continuing current episode.")),
        "{notice}"
    );
    assert_eq!(notice["episode"]["fallback"], json!("remember alpha"));
    assert_eq!(srv.dispatcher.episodes.list().len(), 1);
    assert!(state.join("episodes.json").exists(), "episodes.json persisted after /new");
    assert!(
        !new_evs.iter().any(|e| e["type"] == "system" && e["lane"] == "c"),
        "rollover must not emit noisy chat system events: {new_evs:?}"
    );

    // Next turn on the new session carries recap, notes.md, open tasks, and recent user/assistant chat messages once.
    let _ = turn(&srv, "after fresh rollover").await;
    let msgs = heard(&log);
    let seeded = msgs.last().unwrap();
    assert!(seeded.starts_with("[seimei] After compaction"), "{seeded}");
    assert!(seeded.contains("## Recap from previous session"), "{seeded}");
    assert!(seeded.contains("Active work: continuing current episode."), "{seeded}");
    assert!(seeded.contains("Durable fact: production uses port 8417."), "{seeded}");
    assert!(seeded.contains("Ship episode rollover"), "{seeded}");
    assert!(seeded.contains("## Recent chat messages, oldest first"), "{seeded}");
    assert!(seeded.contains("user: remember alpha"), "{seeded}");
    assert!(seeded.contains("assistant: Echo: remember alpha"), "{seeded}");
    assert!(seeded.contains("after fresh rollover"), "{seeded}");

    // Following turn on the same fresh session is plain (seed consumed once).
    let _ = turn(&srv, "plain follow-up").await;
    assert!(heard(&log).last().unwrap().starts_with("plain follow-up"));

    // Visible chat history remains completely intact across rollover.
    let all_evs = srv.events.after(0);
    assert!(all_evs.iter().any(|e| e["type"] == "user" && e["text"] == "remember alpha"));
    assert!(all_evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap().contains("remember alpha")));
    assert!(all_evs.iter().any(|e| e["type"] == "user" && e["text"] == "after fresh rollover"));

    // Restart with a modified prompt.md triggers automatic idle rollover to a new session with the latest prompt.
    tokio::time::timeout(Duration::from_secs(10), srv.dispatcher.close()).await.unwrap();
    let _ = disp.await;
    http.abort();
    drop(srv);

    std::fs::write(state.join("prompt.md"), "older deployed system prompt").unwrap();
    let (srv2, _port2, http2) = start_app(&state, &work, "").await;
    let from_restart = srv2.events.last_id();
    let disp2 = tokio::spawn(srv2.dispatcher.clone().run());
    assert!(
        until(15, || {
            srv2.dispatcher.session_id().is_some_and(|sid| sid != new_sid)
                && after(&srv2, from_restart).iter().any(|e| {
                    e["type"] == "system"
                        && e["lane"] == "t"
                        && e["quiet"] == json!(true)
                        && e["text"] == "Started a fresh session (system prompt updated)."
                })
        })
        .await,
        "expected automatic prompt-change rollover: {:?}",
        after(&srv2, from_restart)
    );
    assert_eq!(std::fs::read_to_string(state.join("prompt.md")).unwrap(), srv2.dispatcher.prompt());
    let _ = turn(&srv2, "after prompt rollover").await;
    let after_prompt_msg = heard(&log).pop().unwrap();
    assert!(after_prompt_msg.starts_with("[seimei] After compaction"), "{after_prompt_msg}");
    assert!(after_prompt_msg.contains("after prompt rollover"), "{after_prompt_msg}");
    assert_eq!(srv2.dispatcher.episodes.list().len(), 2, "prompt-change rollover persists episode 2");

    tokio::time::timeout(Duration::from_secs(10), srv2.dispatcher.close()).await.unwrap();
    let _ = disp2.await;
    http2.abort();
}
