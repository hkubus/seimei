//! Memory against a real `seimei serve --dev`: a dispatcher turn keeps a version of notes.md under the user's message, and Restore brings an old one back as a new version.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::access::{call, login, post_json, start_with};

fn get(p: u16, cookie: &str, path: &str) -> Value {
    let r = call(p, "GET", path, &[cookie], b"");
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

/// notes.md's history once it has `n` changes.
fn history(p: u16, cookie: &str, n: usize) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let changes = get(p, cookie, "/api/memory/log?file=notes.md")["changes"].as_array().unwrap().clone();
        if changes.len() >= n {
            return changes;
        }
        assert!(Instant::now() < end, "no version after the turn: {changes:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_turn_keeps_a_version_and_restore_brings_it_back() {
    let srv = start_with("memory", "");
    let p = srv.port;
    let notes = srv.home.join("data/seimei/dev/notes.md");
    let cookie = login(p);
    let c = cookie.as_str();
    assert_eq!(get(p, c, "/api/memory")["files"][0], json!({"file": "notes.md", "text": null, "t": null}));

    std::fs::write(&notes, "- likes tea\n").unwrap();
    assert_eq!(post_json(p, "/api/send", &[c], &json!({"text": "remember the tea"}).to_string()).status, 200);
    let log = history(p, c, 1);
    assert_eq!(log[0]["message"], "After \"remember the tea\"");
    std::fs::write(&notes, "- likes coffee\n").unwrap();
    assert_eq!(post_json(p, "/api/send", &[c], &json!({"text": "coffee now"}).to_string()).status, 200);
    let log = history(p, c, 2);
    let diff = get(p, c, &format!("/api/memory/diff/{}?file=notes.md", log[0]["id"]));
    assert_eq!(diff["diff"], "@@ -1 +1 @@\n-- likes tea\n+- likes coffee\n");
    let now = get(p, c, "/api/memory");
    assert_eq!(now["files"][0], json!({"file": "notes.md", "text": "- likes coffee\n", "t": log[0]["t"]}));

    let r = post_json(p, "/api/memory/restore", &[c], &json!({"id": log[1]["id"], "file": "notes.md"}).to_string());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "- likes tea\n");
    let log = history(p, c, 3);
    assert!(log[0]["message"].as_str().unwrap().starts_with("Restored notes.md as of "), "{log:?}");
    let events = std::fs::read_to_string(srv.home.join("data/seimei/dev/events.jsonl")).unwrap();
    assert!(events.contains("Restored notes.md as of "), "the chat says so");

    let r = post_json(p, "/api/memory/restore", &[c], &json!({"id": log[1]["id"], "file": "auth.json"}).to_string());
    assert_eq!(r.status, 400, "{}", r.body);

    // notes.md made a link: Restore refuses, and what it points to stays as it was.
    let outside = srv.home.join("bashrc");
    std::fs::write(&outside, "export PATH=/bin\n").unwrap();
    std::fs::remove_file(&notes).unwrap();
    std::os::unix::fs::symlink(&outside, &notes).unwrap();
    let r = post_json(p, "/api/memory/restore", &[c], &json!({"id": log[2]["id"], "file": "notes.md"}).to_string());
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "export PATH=/bin\n");
    assert_eq!(get(p, c, "/api/memory")["files"][0]["text"], Value::Null, "the page does not show it");
    assert_eq!(call(p, "GET", "/api/memory", &[], b"").status, 401);
}
