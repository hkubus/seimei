//! Swarms on a fake ACP agent: the swarm tool's lifecycle, sharded adds, the member tools over the plugin
//! socket, mention wakeups, the hop cap and the swarm tags on workers and tasks. No harness CLI and no model.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use seimei_core::approvals::Approvals;
use seimei_core::audit::Audit;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Apns, Fcm, Push, WebPush};
use seimei_core::swarm::Swarms;
use seimei_core::tasks::Board;
use seimei_core::tools::Tools;
use seimei_core::usage::Usage;
use seimei_core::workers::{Agent, Parts, Pool, Summon, Worker};
use serde_json::{Value, json};

use crate::shikigami::{root, said, turn, until};

fn said_from(w: &Worker, from: usize) -> Vec<String> {
    said(w, from)
}

/// Sends a `!call` and waits for the tool result the fake agent says back (the assistant text that is json).
/// The turn's echoed prompt can itself look like json, so the count of json texts before the send is the mark.
async fn call_tool(w: &Arc<Worker>, cmd: &str) -> Value {
    let before = said(w, 0).iter().filter(|t| t.starts_with('{')).count();
    w.send(cmd, None, vec![]).await.unwrap();
    let w2 = w.clone();
    let ok = until(20, || said(&w2, 0).iter().filter(|t| t.starts_with('{')).count() > before).await;
    assert!(ok, "no tool reply to {cmd}: {:?}", said(w, 0));
    let raw = said(w, 0).into_iter().rev().find(|t| t.starts_with('{')).unwrap();
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("not json: {e}: {raw:?}"))
}

struct Rig {
    base: std::path::PathBuf,
    state: std::path::PathBuf,
    work: std::path::PathBuf,
    pool: Arc<Pool>,
    tools: Arc<Tools>,
    swarms: Arc<Swarms>,
    events: Arc<EventLog>,
    board: Arc<Mutex<Board>>,
}

fn rig(name: &str) -> Rig {
    let base = std::env::temp_dir().join(format!("seimei-swarm-{name}-{}", std::process::id()));
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = work.canonicalize().unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
    let parts = Parts {
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins: plugins.clone(),
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let swarms = Swarms::open(&state.join("swarms.json"), events.clone());
    swarms.set_pool(&pool);
    let _ = pool.swarms.set(swarms.clone());
    let agent = Agent {
        command: root().join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("fcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("apns")),
    );
    let tools = Arc::new(Tools {
        line: Default::default(),
        adopter: seimei_core::adopt::Adopter::new(pool.clone(), approvals.clone(), &state),
        watches: Arc::new(seimei_core::watches::Watches::new(&state.join("w.json"), push.clone(), Box::new(|_| {}))),
        files: pool.files.clone(),
        uploads: pool.uploads.clone(),
        artifacts: pool.artifacts.clone(),
        pool: pool.clone(),
        worker_events: Arc::new(seimei_core::metrics::WorkerEvents::new(events.clone())),
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, None)),
        cost: Arc::new(seimei_core::cost::Cost::new(&state)),
        push,
        secrets: Arc::new(seimei_core::secrets::Secrets::new(&state, events.clone(), approvals.clone())),
        memory: Arc::new(seimei_core::memory::MemoryIndex::new(state.join("memory"), state.join("notes.md"))),
        ask: false,
    });
    // The plugin socket serves the shikigami server the fake agent starts for its own tools.
    tokio::spawn(plugins.listen(approvals));
    Rig { base, state, work, pool, tools, swarms, events, board }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// The swarm tool, called as the dispatcher's harness calls it.
async fn swarm(tools: &Arc<Tools>, a: Value) -> Value {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "swarm", "arguments": a}});
    let out = tools.clone().handle(msg).await.expect("a reply");
    out["result"].clone()
}

fn said_text(r: &Value) -> String {
    r["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn summon(work: &Path, name: &str, task: &str, swarm: Option<String>) -> Summon {
    Summon {
        name: name.into(),
        task: task.into(),
        cwd: work.display().to_string(),
        model: String::new(),
        effort: None,
        context: "256k".into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: Some("acp:fake".into()),
        account: None,
        worktree: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message: vec![],
        max_peer_turns: None,
        channels: vec![],
        max_channel_messages: None,
        swarm,
        swarm_member: None,
        owner_thread: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn swarm_tool_lifecycle_and_sharded_add() {
    let rig = rig("life");
    // create: the swarm exists, persisted, and shows in status.
    let r = swarm(
        &rig.tools,
        json!({"action": "create", "title": "demo", "goal": "fix the parser", "cwd": rig.work.display().to_string()}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let text = said_text(&r);
    let id = rig.swarms.all()[0].id.clone();
    assert!(text.contains(&id), "{text}");
    assert!(rig.state.join("swarms.json").exists());
    // max_hops above the cap is refused.
    let r = swarm(&rig.tools, json!({"action": "create", "title": "bad", "goal": "g", "cwd": "/tmp", "max_hops": 101}))
        .await;
    assert_eq!(r["isError"], true, "{r}");

    // add with tasks shards the work: scout-1 and scout-2, each on its own task.
    let r = swarm(
        &rig.tools,
        json!({"action": "add", "swarm_id": id, "name": "scout", "tasks": ["!say one", "!say two"],
            "model": "sonnet", "effort": "low", "context": "256k", "harness": "acp:fake"}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let s = rig.swarms.get(&id).unwrap();
    assert_eq!(s.members.len(), 2, "{s:?}");
    assert_eq!(s.members[0].name, "scout-1");
    assert_eq!(s.members[1].name, "scout-2");
    let w1 = rig.pool.get(&s.members[0].worker_id).unwrap();
    let w2 = rig.pool.get(&s.members[1].worker_id).unwrap();
    // Each member's record carries the swarm, and its board task is tagged.
    assert_eq!(w1.rec().swarm.as_deref(), Some(id.as_str()));
    let t1 = rig.board.lock().unwrap().current(&w1.id).unwrap().clone();
    assert_eq!(t1.swarm_id.as_deref(), Some(id.as_str()));
    assert_eq!(t1.swarm_title.as_deref(), Some("demo"));
    // The worker row the pages get carries the swarm tags.
    let row = rig.pool.info(&w1.rec());
    assert_eq!(row["swarm_id"], json!(id));
    assert_eq!(row["swarm_title"], json!("demo"));
    let w1c = w1.clone();
    let w2c = w2.clone();
    assert!(until(20, || w1c.state() == "done" && w2c.state() == "done").await, "{} {}", w1.state(), w2.state());

    // status: one swarm's detail, then the list.
    let r = swarm(&rig.tools, json!({"action": "status", "swarm_id": id})).await;
    let detail: Value = serde_json::from_str(&said_text(&r)).unwrap();
    assert_eq!(detail["title"], "demo");
    assert_eq!(detail["members"].as_array().unwrap().len(), 2);
    assert_eq!(detail["members"][0]["state"], "done");
    let r = swarm(&rig.tools, json!({"action": "status"})).await;
    let list: Value = serde_json::from_str(&said_text(&r)).unwrap();
    assert_eq!(list["swarms"].as_array().unwrap().len(), 1);

    // post as the coordinator wakes an idle member; a running member is not woken.
    let r = swarm(&rig.tools, json!({"action": "post", "swarm_id": id, "text": "hi @scout-1"})).await;
    assert_eq!(r["isError"], false, "{r}");
    assert!(said_text(&r).contains("Woke scout-1"), "{r}");
    let s = rig.swarms.get(&id).unwrap();
    assert_eq!(s.board.len(), 1);
    assert_eq!(s.board[0].from, "coordinator");
    assert_eq!(s.board[0].mentions, vec!["scout-1".to_string()]);
    let w1c = w1.clone();
    assert!(until(20, || said_from(&w1c, 1).iter().any(|t| t.contains("You said:"))).await, "{:?}", said(&w1, 0));

    // pause refuses new posts; resume takes them again; stop ends the swarm; close removes it.
    let r = swarm(&rig.tools, json!({"action": "pause", "swarm_id": id})).await;
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(rig.swarms.get(&id).unwrap().status, "paused");
    let r = swarm(&rig.tools, json!({"action": "post", "swarm_id": id, "text": "again"})).await;
    assert_eq!(r["isError"], true, "{r}");
    // resume: the paused swarm runs again and takes posts; a running swarm is not paused.
    let r = swarm(&rig.tools, json!({"action": "resume", "swarm_id": id})).await;
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(rig.swarms.get(&id).unwrap().status, "running");
    assert!(
        rig.events.after(0).iter().any(|e| e["type"] == "swarm" && e["event"] == "resumed" && e["swarm"] == json!(id)),
        "a resumed event was emitted"
    );
    let r = swarm(&rig.tools, json!({"action": "resume", "swarm_id": id})).await;
    assert_eq!(r["isError"], true, "{r}");
    let r = swarm(&rig.tools, json!({"action": "post", "swarm_id": id, "text": "again"})).await;
    assert_eq!(r["isError"], false, "{r}");
    let r = swarm(&rig.tools, json!({"action": "stop", "swarm_id": id})).await;
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(rig.swarms.get(&id).unwrap().status, "stopped");
    let r = swarm(&rig.tools, json!({"action": "close", "swarm_id": id})).await;
    assert_eq!(r["isError"], false, "{r}");
    assert!(rig.swarms.get(&id).is_none());
    // The file survives a reload with the swarm gone.
    let again = Swarms::open(&rig.state.join("swarms.json"), rig.events.clone());
    assert!(again.all().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn swarm_member_tools_post_read_and_hop_cap() {
    let rig = rig("member");
    let r = swarm(
        &rig.tools,
        json!({"action": "create", "title": "demo", "goal": "g", "cwd": rig.work.display().to_string(), "max_hops": 3}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let id = rig.swarms.all()[0].id.clone();
    // Two members, summoned through the pool directly (the tool's add is covered above).
    let s = rig.swarms.get(&id).unwrap();
    let wa = rig.pool.summon(summon(&rig.work, "alpha", "!say start", Some(id.clone()))).await.unwrap();
    let wb = rig.pool.summon(summon(&rig.work, "beta", "!say beta start", Some(id.clone()))).await.unwrap();
    for (w, name) in [(&wa, "alpha"), (&wb, "beta")] {
        rig.swarms
            .add_member(
                &id,
                seimei_core::swarm::SwarmMember {
                    worker_id: w.id.clone(),
                    name: name.into(),
                    role: "build".into(),
                    workspace: "inherit".into(),
                    branch: String::new(),
                },
            )
            .unwrap();
    }
    let _ = s;
    let wac = wa.clone();
    let wbc = wb.clone();
    assert!(until(20, || wac.state() == "done" && wbc.state() == "done").await, "{} {}", wa.state(), wb.state());

    // A member that belongs to no swarm gets no swarm tools in its spec, and swarm_read refuses it.
    let plain = rig.pool.summon(summon(&rig.work, "plain", "!say hi", None)).await.unwrap();
    let (_, ok) = turn(&plain, "!say again", "done").await;
    assert!(ok, "{}", plain.state());
    let spec = seimei_core::tools::shikigami_spec(false, false, plain.rec().swarm.is_some());
    let names: Vec<&str> = spec["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(!names.contains(&"swarm_post"), "{names:?}");
    let spec = seimei_core::tools::shikigami_spec(false, false, wa.rec().swarm.is_some());
    let names: Vec<&str> = spec["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"swarm_post") && names.contains(&"swarm_read"), "{names:?}");

    // The system prompt of a member carries the swarm header.
    let prompt = wa.prompt();
    assert!(prompt.contains("swarm \"demo\""), "{prompt}");
    assert!(prompt.contains("alpha"), "{prompt}");
    assert!(!plain.prompt().contains("swarm \"demo\""));

    // swarm_read over the plugin socket, as the fake agent calls it: the goal, the roster, the board.
    let got = call_tool(&wa, "!call shikigami swarm_read {}").await;
    let read: Value = serde_json::from_str(got["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(read["title"], "demo");
    assert_eq!(read["goal"], "g");
    assert_eq!(read["roster"].as_array().unwrap().len(), 2);

    // swarm_post with @beta: the post lands, the hop counter moves, and beta (idle) is woken.
    let got = call_tool(&wa, "!call shikigami swarm_post {\"text\": \"found it, @beta look\"}").await;
    let text = got["content"][0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("hop 1/3"), "{text}");
    assert!(text.contains("woke beta"), "{text}");
    let s = rig.swarms.get(&id).unwrap();
    assert_eq!(s.hop_count, 1);
    assert_eq!(s.board[0].from, "alpha");
    assert_eq!(s.board[0].mentions, vec!["beta".to_string()]);
    // beta was woken with the post as its next message.
    let wbc = wb.clone();
    assert!(
        until(20, || said_from(&wbc, 0).iter().any(|t| t.contains("[swarm \"demo\"]"))).await,
        "{:?}",
        said(&wb, 0)
    );

    // The hop cap escalates to the coordinator instead of looping: post until the budget is spent.
    // (beta's wake-up turn echoes the post; it makes no post of its own.)
    let mut capped = false;
    for _ in 0..5 {
        let (s, c) = rig.swarms.post(&id, "alpha", "more", vec![]).unwrap();
        if c {
            capped = true;
            assert_eq!(s.hop_count, s.max_hops, "the cap fires on the last hop");
            break;
        }
    }
    assert!(capped, "the budget of 3 was never spent: {:?}", rig.swarms.get(&id).unwrap().hop_count);
    // The cap is reported once, not on every later post.
    let (_, capped) = rig.swarms.post(&id, "alpha", "over", vec![]).unwrap();
    assert!(!capped, "the cap is reported once");

    // When every member has ended, the coordinator is told once and the swarm shows done.
    // Both members run one more turn each so a state change arrives while the other has ended already.
    let wac = wa.clone();
    let wbc = wb.clone();
    assert!(until(20, || wac.state() == "done" && wbc.state() == "done").await, "{} {}", wa.state(), wb.state());
    // A fresh turn on alpha ends while beta is done: that state change settles the swarm.
    wa.send("!say wrap up", None, vec![]).await.unwrap();
    assert!(until(20, || rig.swarms.get(&id).is_some_and(|s| s.status == "done")).await, "{:?}", rig.swarms.get(&id));
    let s = rig.swarms.get(&id).unwrap();
    assert!(s.settled_at.is_some());
    assert!(
        rig.events.after(0).iter().any(|e| e["type"] == "swarm" && e["event"] == "done" && e["swarm"] == json!(id))
    );
}

/// A swarm member never reaches the user's chat: its tools/list carries the swarm tools and none of
/// the user-direct ones, its ask goes to the coordinator on the board, show_image is refused, and its
/// reports raise no chat cards. The roster entry exists before its first turn ends.
#[tokio::test(flavor = "multi_thread")]
async fn swarm_member_isolation_from_user_chat() {
    let rig = rig("isolated");
    let r = swarm(
        &rig.tools,
        json!({"action": "create", "title": "demo", "goal": "g", "cwd": rig.work.display().to_string()}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let id = rig.swarms.all()[0].id.clone();

    // Added through the swarm tool, as the dispatcher does it: the roster entry is registered inside
    // the summon, before the member's session starts.
    let r = swarm(
        &rig.tools,
        json!({"action": "add", "swarm_id": id, "name": "alpha", "task": "!say working", "harness": "acp:fake"}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let s = rig.swarms.get(&id).unwrap();
    assert_eq!(s.members.len(), 1, "the roster entry exists right after add: {s:?}");
    let wa = rig.pool.get(&s.members[0].worker_id).unwrap();
    assert_eq!(s.members[0].name, "alpha");

    // The member's tools/list over the plugin socket, as its agent fetches it: the swarm tools are
    // there, the user-direct ones are not.
    let got = call_tool(&wa, "!tools shikigami").await;
    let names: Vec<String> =
        got["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert!(names.iter().any(|n| n == "swarm_post"), "{names:?}");
    assert!(names.iter().any(|n| n == "swarm_read"), "{names:?}");
    for gone in ["ask", "show_image", "send_file", "show_artifact"] {
        assert!(!names.iter().any(|n| n == gone), "{gone} must be withheld: {names:?}");
    }

    // Even a call the spec no longer lists is refused or redirected, never emitted to the user's chat.
    let before = rig.events.after(0).len();
    let got = call_tool(&wa, "!call shikigami ask {\"question\": \"blue or green?\"}").await;
    let said = got["content"][0]["text"].as_str().unwrap_or("").to_string();
    assert!(said.contains("coordinator"), "an ask goes to the coordinator: {said}");
    // The question landed on the swarm board as a @coordinator post, not as an asking card in chat.
    let s = rig.swarms.get(&id).unwrap();
    assert!(
        s.board.iter().any(|p| p.text.contains("blue or green") && p.mentions.contains(&"coordinator".to_string())),
        "{:?}",
        s.board
    );
    assert!(wa.state() != "asking", "a member never sits in the asking state for the user");
    let got = call_tool(&wa, "!call shikigami show_image {\"path\": \"/etc/hostname\"}").await;
    assert_eq!(got["isError"], true, "show_image is refused for a member: {got}");
    // No user-facing card or file event reached the chat log from any of that.
    let fresh: Vec<Value> = rig.events.after(0).into_iter().skip(before).map(|e| (*e).clone()).collect();
    assert!(
        !fresh.iter().any(|e| e["type"] == "image"
            || e["type"] == "file"
            || e["type"] == "artifact"
            || (e["type"] == "worker" && e["event"].as_str() == Some("asking"))),
        "no user-facing events: {fresh:?}"
    );

    // Its prompt tells it plainly: inside a swarm, never talk to the user, only the board.
    let prompt = wa.prompt();
    assert!(prompt.contains("never talk to the user directly"), "{prompt}");
    assert!(prompt.contains("mcp__shikigami__swarm_post"), "{prompt}");

    // A plain shikigami keeps the user-direct tools and raises chat cards as before.
    let plain = rig.pool.summon(summon(&rig.work, "plain", "!say hi", None)).await.unwrap();
    let (_, ok) = turn(&plain, "!say again", "done").await;
    assert!(ok, "{}", plain.state());
    let got = call_tool(&plain, "!tools shikigami").await;
    let names: Vec<String> =
        got["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert!(names.iter().any(|n| n == "ask"), "{names:?}");
    assert!(!names.iter().any(|n| n == "swarm_post"), "{names:?}");

    // When the member finishes, no worker card lands in the chat log; the swarm roll-up carries it.
    let wac = wa.clone();
    assert!(until(20, || wac.state() == "done").await, "{}", wa.state());
    assert!(
        !rig.events.after(0).iter().any(|e| e["type"] == "worker" && e["worker"] == json!(wa.id)),
        "a member raises no chat cards: {:?}",
        rig.events.after(0).iter().filter(|e| e["type"] == "worker").collect::<Vec<_>>()
    );
}

/// Starts a minimal localhost Streamable HTTP MCP server backed by `plugins` on an ephemeral port,
/// mirroring `seimei-server`'s `/_mcp/{plugin}` and `/_mcp/{plugin}/{scope}` routes.
async fn start_http_mcp(plugins: Arc<Plugins>, approvals: Arc<Approvals>) -> (String, tokio::task::JoinHandle<()>) {
    use axum::body::Bytes;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;

    async fn serve_one(
        plugins: Arc<Plugins>,
        approvals: Arc<Approvals>,
        plugin: String,
        scope: Option<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> axum::response::Response {
        let Some(token) = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return (StatusCode::UNAUTHORIZED, "missing bearer").into_response();
        };
        let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
            return (StatusCode::BAD_REQUEST, "bad json").into_response();
        };
        match plugins.handle_http_mcp_scoped(&plugin, scope.as_deref(), token, msg, &approvals).await {
            Ok(Some(reply)) => (StatusCode::OK, axum::Json(reply)).into_response(),
            Ok(None) => StatusCode::ACCEPTED.into_response(),
            Err(_) => (StatusCode::FORBIDDEN, "forbidden").into_response(),
        }
    }

    let app = axum::Router::new()
        .route(
            "/_mcp/{plugin}",
            post(
                |State((p, a)): State<(Arc<Plugins>, Arc<Approvals>)>,
                 UrlPath(plugin): UrlPath<String>,
                 h: HeaderMap,
                 b: Bytes| { serve_one(p, a, plugin, None, h, b) },
            ),
        )
        .route(
            "/_mcp/{plugin}/{scope}",
            post(
                |State((p, a)): State<(Arc<Plugins>, Arc<Approvals>)>,
                 UrlPath((plugin, scope)): UrlPath<(String, String)>,
                 h: HeaderMap,
                 b: Bytes| { serve_one(p, a, plugin, Some(scope), h, b) },
            ),
        )
        .with_state((plugins, approvals));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base, handle)
}

/// Proves HTTP MCP descriptor caches keyed on `(name, url, header_names)` cannot leak standalone
/// shikigami tools into swarm members, and `tools/list` during `session/new` returns swarm tools.
#[tokio::test(flavor = "multi_thread")]
async fn swarm_mcp_urls_and_early_tools_list_isolate_caches_from_standalone_workers() {
    let base_dir = std::env::temp_dir().join(format!("seimei-swarm-http-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base_dir.join("state"), base_dir.join("work"), base_dir.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = work.canonicalize().unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let (http_base, server) = start_http_mcp(plugins.clone(), approvals.clone()).await;
    plugins.set_http_base(http_base.clone());

    let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
    let parts = Parts {
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins: plugins.clone(),
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let swarms = Swarms::open(&state.join("swarms.json"), events.clone());
    swarms.set_pool(&pool);
    let _ = pool.swarms.set(swarms.clone());
    let agent = Agent {
        command: root().join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_HTTP".into(), "1".into()),
            ("FAKE_ACP_EARLY_MCP".into(), "shikigami".into()),
            ("FAKE_ACP_MUX".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("fcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("apns")),
    );
    let tools = Arc::new(Tools {
        line: Default::default(),
        adopter: seimei_core::adopt::Adopter::new(pool.clone(), approvals.clone(), &state),
        watches: Arc::new(seimei_core::watches::Watches::new(&state.join("w.json"), push.clone(), Box::new(|_| {}))),
        files: pool.files.clone(),
        uploads: pool.uploads.clone(),
        artifacts: pool.artifacts.clone(),
        pool: pool.clone(),
        worker_events: Arc::new(seimei_core::metrics::WorkerEvents::new(events.clone())),
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, None)),
        cost: Arc::new(seimei_core::cost::Cost::new(&state)),
        push,
        secrets: Arc::new(seimei_core::secrets::Secrets::new(&state, events.clone(), approvals.clone())),
        memory: Arc::new(seimei_core::memory::MemoryIndex::new(state.join("memory"), state.join("notes.md"))),
        ask: false,
    });

    // 1. Summon a standalone worker first (simulates priming a client descriptor cache).
    let plain = pool.summon(summon(&work, "plain", "!say ready", None)).await.unwrap();
    let plain_c = plain.clone();
    assert!(until(20, || plain_c.state() == "done").await, "{}", plain.state());
    let (from, ok) = turn(&plain, "!mcp", "done").await;
    assert!(ok, "{}", plain.state());
    let plain_mcp: Value = serde_json::from_str(&said(&plain, from)[0]).unwrap();
    let plain_url = plain_mcp.as_array().unwrap().iter().find(|m| m["name"] == "shikigami").unwrap()["url"]
        .as_str()
        .unwrap()
        .to_string();
    let plain_early = call_tool(&plain, "!early").await;
    let plain_tools: Vec<String> =
        plain_early["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert!(plain_tools.contains(&"ask".into()), "{plain_tools:?}");
    assert!(!plain_tools.contains(&"swarm_post".into()), "{plain_tools:?}");

    // 2. Create a swarm and add two members sharing the same multiplexed ACP process.
    let r = swarm(
        &tools,
        json!({"action": "create", "title": "cache-iso", "goal": "g", "cwd": work.display().to_string()}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let sid = swarms.all()[0].id.clone();
    let r = swarm(
        &tools,
        json!({
            "action": "add",
            "swarm_id": sid,
            "name": "res",
            "tasks": ["!say one", "!say two"],
            "harness": "acp:fake"
        }),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let members = swarms.get(&sid).unwrap().members;
    assert_eq!(members.len(), 2);
    let m1 = pool.get(&members[0].worker_id).unwrap();
    let m2 = pool.get(&members[1].worker_id).unwrap();
    let (m1c, m2c) = (m1.clone(), m2.clone());
    assert!(until(20, || m1c.state() == "done" && m2c.state() == "done").await);

    let (from1, ok1) = turn(&m1, "!mcp", "done").await;
    assert!(ok1, "{}", m1.state());
    let m1_mcp: Value = serde_json::from_str(&said(&m1, from1)[0]).unwrap();
    let m1_url = m1_mcp.as_array().unwrap().iter().find(|m| m["name"] == "shikigami").unwrap()["url"]
        .as_str()
        .unwrap()
        .to_string();
    let (from2, ok2) = turn(&m2, "!mcp", "done").await;
    assert!(ok2, "{}", m2.state());
    let m2_mcp: Value = serde_json::from_str(&said(&m2, from2)[0]).unwrap();
    let m2_url = m2_mcp.as_array().unwrap().iter().find(|m| m["name"] == "shikigami").unwrap()["url"]
        .as_str()
        .unwrap()
        .to_string();

    // Distinct scoped HTTP URL from standalone worker and between swarm peers, while sharing the swarm toolset hash.
    assert_ne!(m1_url, plain_url, "swarm URL must differ from standalone URL to prevent cache poisoning");
    assert_ne!(m1_url, m2_url, "each swarm member gets its own scope URL so shared MCP clients keep tokens apart");
    assert_eq!(
        m1_url.rsplit_once('-').map(|(_, h)| h),
        m2_url.rsplit_once('-').map(|(_, h)| h),
        "identical swarm toolsets share the same toolset hash suffix: {m1_url} vs {m2_url}"
    );

    // Early tools/list fetched during session/new returned swarm_post/swarm_read and withheld user-direct tools.
    let m1_early = call_tool(&m1, "!early").await;
    let m1_tools: Vec<String> =
        m1_early["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert!(m1_tools.contains(&"swarm_post".into()), "{m1_tools:?}");
    assert!(m1_tools.contains(&"swarm_read".into()), "{m1_tools:?}");
    for gone in ["ask", "show_image", "send_file", "show_artifact"] {
        assert!(!m1_tools.contains(&gone.into()), "{gone} must not be exposed during session/new: {m1_tools:?}");
    }

    pool.acp.close_all().await;
    server.abort();
    let _ = std::fs::remove_dir_all(&base_dir);
}

/// Proves ACP v1 configOptions propagate both model and effort on swarm add and live tune,
/// and worker thoughts emit `type: "update"` events to both the worker log and live SSE feed.
#[tokio::test(flavor = "multi_thread")]
async fn swarm_acp_config_options_propagate_model_effort_and_reasoning_events() {
    let base_dir = std::env::temp_dir().join(format!("seimei-swarm-cfg-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base_dir.join("state"), base_dir.join("work"), base_dir.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = work.canonicalize().unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
    let parts = Parts {
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins: plugins.clone(),
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let swarms = Swarms::open(&state.join("swarms.json"), events.clone());
    swarms.set_pool(&pool);
    let _ = pool.swarms.set(swarms.clone());
    let agent = Agent {
        command: root().join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![("FAKE_ACP_DIR".into(), fake.display().to_string()), ("FAKE_ACP_CONFIG_OPTIONS".into(), "1".into())],
        protocol: "acp".into(),
        model: Some("model-a".into()),
        models: vec!["model-a".into(), "model-b".into(), "model-c".into()],
        account_command: None,
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("fcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("apns")),
    );
    let tools = Arc::new(Tools {
        line: Default::default(),
        adopter: seimei_core::adopt::Adopter::new(pool.clone(), approvals.clone(), &state),
        watches: Arc::new(seimei_core::watches::Watches::new(&state.join("w.json"), push.clone(), Box::new(|_| {}))),
        files: pool.files.clone(),
        uploads: pool.uploads.clone(),
        artifacts: pool.artifacts.clone(),
        pool: pool.clone(),
        worker_events: Arc::new(seimei_core::metrics::WorkerEvents::new(events.clone())),
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, None)),
        cost: Arc::new(seimei_core::cost::Cost::new(&state)),
        push,
        secrets: Arc::new(seimei_core::secrets::Secrets::new(&state, events.clone(), approvals.clone())),
        memory: Arc::new(seimei_core::memory::MemoryIndex::new(state.join("memory"), state.join("notes.md"))),
        ask: false,
    });

    let mut live_sub = events.subscribe_client();
    let r = swarm(&tools, json!({"action": "create", "title": "cfg", "goal": "g", "cwd": work.display().to_string()}))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let sid = swarms.all()[0].id.clone();

    let r = swarm(
        &tools,
        json!({
            "action": "add",
            "swarm_id": sid,
            "name": "thinker",
            "task": "!thinksteps",
            "harness": "acp:fake",
            "model": "model-b",
            "effort": "xhigh"
        }),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let wid = swarms.get(&sid).unwrap().members[0].worker_id.clone();
    let w = pool.get(&wid).unwrap();
    let wc = w.clone();
    assert!(until(20, || wc.state() == "done").await, "{}", w.state());

    // Model switched to model-b and effort xhigh fitted to max on [low, high, max].
    let cfg = call_tool(&w, "!config").await;
    assert_eq!(cfg, json!({"model": "model-b", "thinking": "max"}));

    // Worker thought chunks were persisted as update events in the worker log.
    let updates: Vec<String> = w
        .log
        .after(0)
        .into_iter()
        .filter(|e| e["type"] == "update")
        .filter_map(|e| e["text"].as_str().map(String::from))
        .collect();
    assert_eq!(updates, vec!["Checking the files.", "Wrapping up."]);

    // Live SSE feed received matching `{"type": "w", "worker": wid, "ev": {"type": "update", ...}}` frames.
    let mut live_updates = vec![];
    while let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_millis(20), live_sub.recv()).await {
        if ev["type"] == "w"
            && ev["worker"] == json!(wid)
            && ev["ev"]["type"] == "update"
            && let Some(t) = ev["ev"]["text"].as_str()
        {
            live_updates.push(t.to_string());
        }
    }
    assert_eq!(live_updates, vec!["Checking the files.", "Wrapping up."]);

    // Live tune updates effort via session/set_config_option.
    w.tune(Some("low"), None, None, None, None, "test").await.unwrap();
    let cfg_after = call_tool(&w, "!config").await;
    assert_eq!(cfg_after, json!({"model": "model-b", "thinking": "low"}));

    let _ = std::fs::remove_dir_all(&base_dir);
}

/// Concurrent swarm members sharing a multiplexed HTTP MCP client that fingerprints servers by
/// (url, header_names) without header values must each get their own exact `board[].from` name.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_swarm_members_keep_exact_board_from_attribution() {
    let base_dir = std::env::temp_dir().join(format!("seimei-swarm-from-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base_dir.join("state"), base_dir.join("work"), base_dir.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = work.canonicalize().unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let (http_base, server) = start_http_mcp(plugins.clone(), approvals.clone()).await;
    plugins.set_http_base(http_base.clone());

    let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
    let parts = Parts {
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins: plugins.clone(),
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let swarms = Swarms::open(&state.join("swarms.json"), events.clone());
    swarms.set_pool(&pool);
    let _ = pool.swarms.set(swarms.clone());
    let agent = Agent {
        command: root().join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_HTTP".into(), "1".into()),
            ("FAKE_ACP_MUX".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("fcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("apns")),
    );
    let tools = Arc::new(Tools {
        line: Default::default(),
        adopter: seimei_core::adopt::Adopter::new(pool.clone(), approvals.clone(), &state),
        watches: Arc::new(seimei_core::watches::Watches::new(&state.join("w.json"), push.clone(), Box::new(|_| {}))),
        files: pool.files.clone(),
        uploads: pool.uploads.clone(),
        artifacts: pool.artifacts.clone(),
        pool: pool.clone(),
        worker_events: Arc::new(seimei_core::metrics::WorkerEvents::new(events.clone())),
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(&state, None)),
        cost: Arc::new(seimei_core::cost::Cost::new(&state)),
        push,
        secrets: Arc::new(seimei_core::secrets::Secrets::new(&state, events.clone(), approvals.clone())),
        memory: Arc::new(seimei_core::memory::MemoryIndex::new(state.join("memory"), state.join("notes.md"))),
        ask: false,
    });

    let r = swarm(
        &tools,
        json!({"action": "create", "title": "audit", "goal": "check", "cwd": work.display().to_string()}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let sid = swarms.all()[0].id.clone();

    let names = ["ux-1", "ux-2", "ux-3", "ux-4"];
    for name in names {
        let r = swarm(
            &tools,
            json!({"action": "add", "swarm_id": sid, "name": name, "task": "stand by", "harness": "acp:fake"}),
        )
        .await;
        assert_eq!(r["isError"], false, "{r}");
    }
    let members = swarms.get(&sid).unwrap().members;
    assert_eq!(members.len(), names.len());

    // Simulate a multiplexed client catalog that resolves auth headers by first matching (url, header_names)
    // fingerprint without header values: every member must still get its own URL and bearer token.
    let mut catalog: Vec<(String, Vec<String>, String)> = vec![];
    let mut member_urls: Vec<(String, String, Vec<String>)> = vec![];
    for m in &members {
        let entry = plugins.own_server(&m.name, Some(&m.worker_id));
        let url = entry["url"].as_str().unwrap().to_string();
        let headers_obj = entry["headers"].as_object().unwrap();
        let mut header_names: Vec<String> = headers_obj.keys().cloned().collect();
        header_names.sort();
        let tok = headers_obj["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
        catalog.push((url.clone(), header_names.clone(), tok));
        member_urls.push((m.name.clone(), url, header_names));
    }

    // Post concurrently from all four members using the catalog lookup + scoped HTTP MCP endpoint.
    let catalog = Arc::new(catalog);
    let mut handles = vec![];
    for (idx, (name, url, header_names)) in member_urls.into_iter().enumerate() {
        let catalog = catalog.clone();
        let plugins = plugins.clone();
        let approvals = approvals.clone();
        let base = http_base.clone();
        handles.push(tokio::spawn(async move {
            let tok = catalog
                .iter()
                .find(|(u, h, _)| *u == url && *h == header_names)
                .map(|(_, _, t)| t.clone())
                .expect("catalog entry");
            let scope = url.strip_prefix(&format!("{base}/_mcp/shikigami/")).expect("scoped url").to_string();
            let msg = json!({
                "jsonrpc": "2.0",
                "id": idx + 1,
                "method": "tools/call",
                "params": {"name": "swarm_post", "arguments": {"text": format!("{name} findings")}}
            });
            let res = plugins
                .handle_http_mcp_scoped("shikigami", Some(&scope), &tok, msg, &approvals)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(res["result"]["isError"], false, "{res}");
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    let final_swarm = swarms.get(&sid).unwrap();
    assert_eq!(final_swarm.board.len(), names.len());
    for post in &final_swarm.board {
        assert_eq!(
            post.text,
            format!("{} findings", post.from),
            "post #{} text {:?} was misattributed to {:?}",
            post.id,
            post.text,
            post.from
        );
    }
    let mut senders: Vec<&str> = final_swarm.board.iter().map(|p| p.from.as_str()).collect();
    senders.sort();
    assert_eq!(senders, names);

    // Cross-member token against another member's scoped URL must fail with Forbidden.
    let scope_0 = catalog[0].0.strip_prefix(&format!("{http_base}/_mcp/shikigami/")).unwrap();
    let wrong_tok = &catalog[1].2;
    let err = plugins
        .handle_http_mcp_scoped(
            "shikigami",
            Some(scope_0),
            wrong_tok,
            json!({"jsonrpc": "2.0", "id": 99, "method": "tools/list"}),
            &approvals,
        )
        .await;
    assert!(matches!(err, Err(seimei_core::plugins::McpError::Forbidden)), "{err:?}");

    server.abort();
    let _ = std::fs::remove_dir_all(&base_dir);
}
