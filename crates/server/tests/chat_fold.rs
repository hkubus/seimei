//! Trajectory reply folding and fold-continuity rules in the web UI (web/chat.js), run by node with chat_fold.mjs.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[test]
fn chat_fold_on_the_page() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/chat_fold.mjs");
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("node is not installed: chat_fold.mjs skipped");
            return;
        }
        Err(e) => panic!("node: {e}"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
}
