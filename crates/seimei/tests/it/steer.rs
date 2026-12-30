//! A message sent into a shikigami's running turn: the turn it cuts short is no report, and the next turn answers it.

use std::path::PathBuf;

use seimei_core::workers::Summon;

use crate::dispatcher::{after, app, run_with_env, until};

#[test]
fn a_message_into_a_running_turn_is_answered() {
    run_with_env("steer", &[], true, &[], |_, state, work| run(state, work));
}

async fn run(state: PathBuf, work: PathBuf) {
    let app = app(&state, &work);
    let s = Summon {
        name: "builder".into(),
        task: "!work".into(),
        cwd: work.display().to_string(),
        context: "256k".into(),
        ..Summon::default()
    };
    let w = app.pool.summon(s).await.unwrap();
    let log = state.join(format!("workers/{}.jsonl", w.id));
    let calling = move || std::fs::read_to_string(&log).unwrap_or_default().contains("make -j16 render");
    assert!(until(20, calling).await, "the shikigami never reached its long call");

    // Its next turn speaks only after 7 s, longer than an idle process is kept.
    w.send("!late", None, vec![]).await.unwrap();
    assert!(
        until(30, || {
            w.state() != "running"
                && after(&app, 0)
                    .iter()
                    .any(|e| e["type"] == "worker" && e["worker"] == w.id.as_str() && e["event"] != "summoned")
        })
        .await,
        "{}",
        w.state()
    );
    let r = w.rec();
    assert_eq!((w.state().as_str(), r.result.as_str()), ("done", "Looked at the late message."));
    let reports: Vec<_> = after(&app, 0)
        .into_iter()
        .filter(|e| e["type"] == "worker" && e["worker"] == w.id.as_str() && e["event"] != "summoned")
        .collect();
    let events: Vec<_> = reports.iter().map(|e| (e["event"].as_str().unwrap(), e["text"].as_str().unwrap())).collect();
    assert_eq!(events, [("done", "Looked at the late message.")], "{reports:?}");
}
