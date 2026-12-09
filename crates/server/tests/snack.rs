//! Snackbar auto-dismiss and action/dismiss button behavior (web/util.js), run by node with snack.mjs.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[test]
fn snackbar_dismisses_cleanly() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snack.mjs");
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("node is not installed: snack.mjs skipped");
            return;
        }
        Err(e) => panic!("node: {e}"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
}
