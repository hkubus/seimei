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
        offer: Default::default(),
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
        worktree: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message: vec![],
        max_peer_turns: None,
        swarm,
        swarm_member: None,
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
    let spec = seimei_core::tools::shikigami_spec(false, plain.rec().swarm.is_some());
    let names: Vec<&str> = spec["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(!names.contains(&"swarm_post"), "{names:?}");
    let spec = seimei_core::tools::shikigami_spec(false, wa.rec().swarm.is_some());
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
    let names: Vec<String> = got["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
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
    assert!(s.board.iter().any(|p| p.text.contains("blue or green") && p.mentions.contains(&"coordinator".to_string())), "{:?}", s.board);
    assert!(wa.state() != "asking", "a member never sits in the asking state for the user");
    let got = call_tool(&wa, "!call shikigami show_image {\"path\": \"/etc/hostname\"}").await;
    assert_eq!(got["isError"], true, "show_image is refused for a member: {got}");
    // No user-facing card or file event reached the chat log from any of that.
    let fresh: Vec<Value> = rig.events.after(0).into_iter().skip(before).map(|e| (*e).clone()).collect();
    assert!(
        !fresh.iter().any(|e| e["type"] == "image" || e["type"] == "file" || e["type"] == "artifact"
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
    let names: Vec<String> = got["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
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
