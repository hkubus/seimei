//! Reliable bottom-scroll helper for Latest button and iOS WebKit recovery (web/util.js), run by node with scroll_bottom.mjs.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[test]
fn scroll_to_bottom_recovers_on_ios_quirks() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scroll_bottom.mjs");
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("node is not installed: scroll_bottom.mjs skipped");
            return;
        }
        Err(e) => panic!("node: {e}"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
}
