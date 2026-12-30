//! A shikigami's updates and texts between its tool calls: its log keeps them in order, so its page can split the tool groups at each.

use std::path::PathBuf;

use seimei_core::workers::Summon;
use serde_json::Value;

use crate::dispatcher::{app, run_with_env, until};

#[test]
fn updates_and_texts_stay_between_the_tool_calls() {
    run_with_env("interim", &[], true, &[], |_, state, work| run(state, work));
}

async fn run(state: PathBuf, work: PathBuf) {
    let app = app(&state, &work);
    let s = Summon {
        name: "renamer".into(),
        task: "!updates".into(),
        cwd: work.display().to_string(),
        context: "256k".into(),
        ..Summon::default()
    };
    let w = app.pool.summon(s).await.unwrap();
    let w2 = w.clone();
    assert!(until(30, move || w2.state() == "done").await, "{}", w.state());
    let log = std::fs::read_to_string(state.join(format!("workers/{}.jsonl", w.id))).unwrap();
    let events: Vec<Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let got: Vec<(&str, &str)> = (events.iter())
        .filter(|e| matches!(e["type"].as_str(), Some("tool" | "assistant" | "update")))
        .map(|e| (e["type"].as_str().unwrap(), e["summary"].as_str().or(e["text"].as_str()).unwrap_or("")))
        .collect();
    assert_eq!(
        got,
        [
            ("update", "Checking which frames are there."),
            ("tool", "ls frames"),
            ("tool", "ls old"),
            ("assistant", "Renaming them:"),
            ("tool", "mv a b"),
            ("assistant", "Renamed."),
        ],
        "{events:?}"
    );
}
