//! Multi-step turn compaction metadata and busy-turn queue/steer routing on both the default harness and ACP.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::access::post_json;
use crate::dispatcher::{after, run_with_env, start_app, turn, until};
use crate::shikigami::fake_acp_agent;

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
    run_with_env("compact-quick", &[], true, &[], |base, state, work| {
        run_default(state, work, base.join("heard.jsonl"))
    });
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

    // Default busy send (no explicit mode) queues and runs as its own turn after the active task finishes.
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
    assert!(busy_state.get("quick_busy").is_none(), "quick_busy must be removed: {busy_state}");
    assert!(busy_state["turn_steps"].as_u64().unwrap_or(0) >= 1, "{busy_state}");
    assert!(busy_state["turn_started"].as_f64().unwrap_or(0.0) > 0.0, "{busy_state}");

    let def_res = send_api(port, json!({"text": "default busy follow-up", "cid": "cid-def"})).await;
    assert_eq!(def_res["ok"], json!(true));
    assert_eq!(def_res["mode"], json!("queue"));
    assert_eq!(def_res["event"]["type"], json!("user"));
    assert_eq!(def_res["event"]["id"], def_res["id"]);
    assert!(def_res["id"].as_i64().unwrap_or(0) > 0, "{def_res}");
    assert_eq!(def_res["event"]["cid"], json!("cid-def"));
    assert_eq!(def_res["event"]["queued"], json!(true));

    // Legacy mode: "parallel" from older clients also falls back cleanly to queue without error.
    let par_res =
        send_api(port, json!({"text": "legacy parallel follow-up", "mode": "parallel", "cid": "cid-par"})).await;
    assert_eq!(par_res["ok"], json!(true));
    assert_eq!(par_res["mode"], json!("queue"));
    assert_eq!(par_res["event"]["type"], json!("user"));
    assert_eq!(par_res["event"]["id"], par_res["id"]);
    assert_eq!(par_res["event"]["cid"], json!("cid-par"));
    assert_eq!(par_res["event"]["queued"], json!(true));
    assert!(par_res["event"].get("parallel").is_none(), "{par_res}");

    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["queued"] == json!(0)
                && evs.iter().any(|e| {
                    e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("legacy parallel follow-up")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );

    let evs = after(&srv, from);
    assert!(!evs.iter().any(|e| e["quick"] == json!(true)), "must never emit quick replies: {evs:?}");
    let slow_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let slow_final = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Long task finished.").unwrap();
    let slow_done =
        evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_user["id"]).expect("slow task turn_done");
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert_eq!(slow_done["tools"], json!(2));
    assert_eq!(slow_done["interim"], json!(1));
    assert_eq!(slow_done["steps"], json!(3));

    let def_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "default busy follow-up").unwrap();
    let def_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("default busy follow-up"))
        .unwrap();
    assert!(
        slow_done["id"].as_i64().unwrap() < def_reply["id"].as_i64().unwrap(),
        "default queued follow-up should run after slow task completes: {evs:?}"
    );
    assert_eq!(def_reply["re"], def_user["id"]);
    assert_eq!(def_reply["turn_id"], def_user["id"]);

    let par_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "legacy parallel follow-up").unwrap();
    let par_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("legacy parallel follow-up"))
        .unwrap();
    assert!(
        def_reply["id"].as_i64().unwrap() < par_reply["id"].as_i64().unwrap(),
        "legacy parallel follow-up should run in queue order after default follow-up: {evs:?}"
    );
    assert_eq!(par_reply["re"], par_user["id"]);
    assert_eq!(par_reply["turn_id"], par_user["id"]);

    // Legacy parallel mode while idle falls back to the main dispatcher.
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

    // Busy send while a dispatcher approval card is open routes to the dispatcher to settle the card.
    let from = srv.events.last_id();
    srv.dispatcher.send("!approve", &[], vec![], &[], None, None);
    assert!(until(10, || srv.approvals.dispatcher_open()).await);
    let appr_res = send_api(port, json!({"text": "skip that instead", "mode": "parallel"})).await;
    assert_eq!(appr_res["mode"], json!("dispatcher"));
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

    // Explicit steer mode delivers directly to the running dispatcher turn instead of queuing.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            after(&srv, from).iter().any(|e| e["type"] == "assistant" && e["text"] == "Halfway through the long task.")
        })
        .await
    );
    let steer_res = send_api(port, json!({"text": "use postgres instead", "mode": "steer", "cid": "cid-steer"})).await;
    assert_eq!(steer_res["ok"], json!(true));
    assert_eq!(steer_res["mode"], json!("dispatcher"));
    assert_eq!(steer_res["event"]["cid"], json!("cid-steer"));
    assert!(steer_res["event"].get("queued").is_none(), "steer must not mark queued: {steer_res}");
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && evs.iter().any(|e| {
                    e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("use postgres instead")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    let s_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "use postgres instead").unwrap();
    let s_reply = evs
        .iter()
        .find(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("use postgres instead"))
        .unwrap();
    assert_eq!(s_reply["re"], s_user["id"]);
    assert!(heard(&log).iter().any(|m| m.contains("use postgres instead")));

    // Historical events.jsonl lines containing legacy parallel/quick fields load cleanly.
    srv.events.add(json!({"type": "user", "text": "legacy q", "lane": "c", "parallel": true})).unwrap();
    srv.events.add(json!({"type": "assistant", "text": "legacy a", "lane": "c", "quick": true})).unwrap();
    let reloaded = seimei_core::events::EventLog::open(&state.join("events.jsonl")).expect("reopen events.jsonl");
    assert!(reloaded.after(0).iter().any(|e| e["text"] == "legacy q" && e["parallel"] == json!(true)));
    assert!(reloaded.after(0).iter().any(|e| e["text"] == "legacy a" && e["quick"] == json!(true)));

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
    run_with_env("compact-quick-acp", &["fake"], false, &[], |base, state, work| {
        run_acp(state, work, base.join("fake"))
    });
}

async fn run_acp(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let (srv, port, http) = start_app(&state, &work, "harness = \"acp:fake\"").await;
    let agent = fake_acp_agent(&fake, &[("FAKE_ACP_MUX", "1")]);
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

    // Busy ACP sends default to queue, and legacy parallel mode falls back to queue cleanly.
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
    let acp_def = send_api(port, json!({"text": "acp default busy"})).await;
    assert_eq!(acp_def["mode"], json!("queue"));
    assert_eq!(acp_def["event"]["queued"], json!(true));
    let acp_par = send_api(port, json!({"text": "acp legacy parallel", "mode": "parallel"})).await;
    assert_eq!(acp_par["mode"], json!("queue"));
    assert_eq!(acp_par["event"]["queued"], json!(true));

    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && srv.dispatcher.state()["queued"] == json!(0)
                && evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.")
                && evs.iter().any(|e| {
                    e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("acp legacy parallel")
                })
        })
        .await,
        "{:?}",
        after(&srv, from)
    );
    let evs = after(&srv, from);
    assert!(!evs.iter().any(|e| e["quick"] == json!(true)), "ACP must never emit quick replies: {evs:?}");
    let slow_final = evs.iter().find(|e| e["type"] == "assistant" && e["text"] == "Slow task complete.").unwrap();
    let slow_user = evs.iter().find(|e| e["type"] == "user" && e["text"] == "!slowtask").unwrap();
    let slow_done = evs.iter().find(|e| e["type"] == "turn_done" && e["turn_id"] == slow_user["id"]).unwrap();
    assert_eq!(slow_done["final_id"], slow_final["id"]);
    assert_eq!(slow_done["tools"], json!(2));
    assert_eq!(slow_done["interim"], json!(1));
    assert_eq!(slow_done["steps"], json!(3));

    // Explicit steer mode on ACP delivers directly to the dispatcher.
    let from = srv.events.last_id();
    srv.dispatcher.send("!slowtask", &[], vec![], &[], None, None);
    assert!(
        until(10, || {
            srv.dispatcher.busy()
                && after(&srv, from).iter().any(|e| e["type"] == "tool_result" && e["tool_id"] == "call_st1")
        })
        .await
    );
    let acp_steer = send_api(port, json!({"text": "acp steer now", "mode": "steer"})).await;
    assert_eq!(acp_steer["mode"], json!("dispatcher"));
    assert!(acp_steer["event"].get("queued").is_none());
    assert!(
        until(15, || {
            let evs = after(&srv, from);
            !srv.dispatcher.busy()
                && evs
                    .iter()
                    .any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("acp steer now"))
        })
        .await,
        "{:?}",
        after(&srv, from)
    );

    // Give spawned session/close a moment before tearing down the runtime.
    tokio::time::sleep(Duration::from_millis(50)).await;
    disp.abort();
    http.abort();
}

#[test]
fn watch_isolation_and_quiet_ok_on_steerable_acp() {
    run_with_env("watch-steerable-acp", &["fake"], false, &[], |base, state, work| {
        run_steerable_acp_watch(state, work, base.join("fake"))
    });
}

async fn run_steerable_acp_watch(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let (srv, _port, http) = start_app(&state, &work, "harness = \"acp:steer\"").await;
    let agent = fake_acp_agent(&fake, &[("FAKE_ACP_STEER", "1")]);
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
    run_with_env("episode-rollover", &[], true, &[], |base, state, work| {
        run_episode_rollover(state, work, base.join("heard.jsonl"))
    });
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
    assert!(notice.get("episode").is_none());
    assert!(!state.join("episodes.json").exists(), "episodes.json must not be created after /new");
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
    assert!(!state.join("episodes.json").exists(), "prompt-change rollover must not write episodes.json");

    tokio::time::timeout(Duration::from_secs(10), srv2.dispatcher.close()).await.unwrap();
    let _ = disp2.await;
    http2.abort();
}
