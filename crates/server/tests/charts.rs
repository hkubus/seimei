//! tests/cases/charts.json against the page's chart and Markdown code (web/chart.js, web/md.js), run by node with charts.mjs.
//! The app's ChartTest.kt runs the same file, so the two read every chart block and formula alike.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[test]
fn chart_cases_on_the_page() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/charts.mjs");
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        // The suite runs without node; the cases then run only in the app's tests.
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("node is not installed: charts.json skipped for the page");
            return;
        }
        Err(e) => panic!("node: {e}"),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
}
