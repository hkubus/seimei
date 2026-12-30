//! What the shikigami tests on fake agents share (acp_worker.rs, codex_worker.rs, and seimei's integration tests).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seimei_core::approvals::Approvals;
use seimei_core::audit::Audit;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::tasks::Board;
use seimei_core::usage::Usage;
use seimei_core::workers::{Agent, Parts, Worker};
use serde_json::Value;

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

pub fn pool_parts(state: &Path, plugins: Arc<Plugins>) -> (Arc<EventLog>, Arc<Approvals>, Arc<Mutex<Board>>, Parts) {
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let board = Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone()))));
    let parts = Parts {
        events: events.clone(),
        board: board.clone(),
        usage: Arc::new(Usage::new(state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(state)),
        terminal: String::new(),
        plugins,
    };
    (events, approvals, board, parts)
}

pub fn fake_acp_agent(fake: &Path, extra_env: &[(&str, &str)]) -> Agent {
    let mut env = vec![
        ("FAKE_ACP_DIR".into(), fake.display().to_string()),
        ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
    ];
    for (k, v) in extra_env {
        env.push(((*k).into(), (*v).into()));
    }
    Agent {
        command: root().join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env,
        protocol: "acp".into(),
        ..Agent::default()
    }
}

pub fn spawn_decider(
    events: Arc<EventLog>,
    approvals: Arc<Approvals>,
    delay_ms: u64,
    decide: impl Fn(&Value) -> bool + Send + 'static,
) -> Arc<Mutex<Vec<Value>>> {
    let cards = Arc::new(Mutex::new(Vec::<Value>::new()));
    let got = cards.clone();
    tokio::spawn(async move {
        let mut q = events.subscribe();
        while let Some(e) = q.recv().await {
            if e["type"] == "approval" && e["aid"].is_string() {
                got.lock().unwrap().push((*e).clone());
                let yes = decide(&e);
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                approvals.decide(e["aid"].as_str().unwrap(), yes, None, None);
            }
        }
    });
    cards
}

pub async fn until(secs: u64, f: impl Fn() -> bool) -> bool {
    for _ in 0..secs * 20 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f()
}

pub fn log(w: &Worker) -> Vec<Value> {
    w.log.after(0).iter().map(|e| (**e).clone()).collect()
}

/// The assistant texts after the n-th event.
pub fn said(w: &Worker, from: usize) -> Vec<String> {
    log(w)[from..]
        .iter()
        .filter(|e| e["type"] == "assistant")
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect()
}

/// Send and wait until it settles in state.
pub async fn turn(w: &Arc<Worker>, text: &str, state: &str) -> (usize, bool) {
    let from = log(w).len();
    w.send(text, None, vec![]).await.unwrap();
    let w2 = w.clone();
    let settled = until(20, || w2.state() == state && log(&w2).len() > from + 1).await;
    (from, settled)
}
