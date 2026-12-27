//! The swarm REST routes against a real dev server that finds a swarms.json at its start: the list, one
//! swarm, post, pause, stop and close, behind the same auth wall as every other route.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::access::{call, login, post_json};

#[test]
fn swarm_routes() {
    let home = std::env::temp_dir().join(format!("seimei-swarms-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    for d in ["cfg/seimei", "data/seimei/dev", "run", "claude"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    let swarm = json!([{
        "id": "abc123def456",
        "title": "demo",
        "goal": "fix the parser",
        "cwd": "/tmp",
        "status": "running",
        "members": [{"worker_id": "w1", "name": "scout-1", "role": "build", "workspace": "inherit", "branch": ""}],
        "board": [{"id": 1, "from": "scout-1", "text": "hello", "mentions": [], "ts": 1.0}],
        "hop_count": 1,
        "max_hops": 24,
        "created_at": 1.0,
        "updated_at": 1.0
    }])
    .to_string();
    std::fs::write(home.join("data/seimei/dev/swarms.json"), swarm).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(home.join("cfg/seimei/config.toml"), format!("[server]\nport = {}\n", port - 1)).unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let seimei = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_seimei"));
        c.env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_CONFIG_HOME", home.join("cfg"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .env("CLAUDE_CONFIG_DIR", home.join("claude"))
            .env("SEIMEI_CLAUDE", repo.join("tests/fakes/claude.py"));
        c
    };
    let mut pw = seimei()
        .args(["passwd", "--dev"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    pw.stdin.take().unwrap().write_all(b"correct horse battery\ncorrect horse battery\n").unwrap();
    assert!(pw.wait().unwrap().success(), "passwd");
    let mut child = seimei().arg("--dev").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < end, "the server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    let p = port;
    // The routes sit behind the login wall like the rest of the API.
    assert_eq!(call(p, "GET", "/api/swarms", &[], b"").status, 401);
    let cookie = login(p);

    // The list carries the seeded swarm with its member rolled up (the worker is gone: state "gone").
    let r = call(p, "GET", "/api/swarms", &[&cookie], b"");
    assert_eq!(r.status, 200, "{}", r.body);
    let list: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(list["swarms"].as_array().unwrap().len(), 1, "{}", r.body);
    assert_eq!(list["swarms"][0]["title"], "demo");
    assert_eq!(list["swarms"][0]["members"][0]["state"], "gone");
    assert_eq!(list["swarms"][0]["hop_count"], 1);

    // One swarm by id, and 404 for another.
    let r = call(p, "GET", "/api/swarms/abc123def456", &[&cookie], b"");
    assert_eq!(r.status, 200, "{}", r.body);
    let one: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(one["goal"], "fix the parser");
    assert_eq!(one["board"].as_array().unwrap().len(), 1);
    assert_eq!(call(p, "GET", "/api/swarms/nope", &[&cookie], b"").status, 404);

    // post: a coordinator post lands on the board; a member that is gone is not woken.
    let r = post_json(p, "/api/swarms/abc123def456/post", &[&cookie], "{\"text\": \"hi @scout-1\"}");
    assert_eq!(r.status, 200, "{}", r.body);
    let posted: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(posted["ok"], true);
    assert_eq!(posted["swarm"]["board"].as_array().unwrap().len(), 2);
    assert_eq!(posted["swarm"]["board"][1]["from"], "coordinator");
    assert_eq!(posted["swarm"]["hop_count"], 2);
    // An empty post is refused.
    assert_eq!(post_json(p, "/api/swarms/abc123def456/post", &[&cookie], "{\"text\": \"\"}").status, 400);

    // pause refuses new posts; resume takes them again; stop marks it stopped; close removes it.
    let r = post_json(p, "/api/swarms/abc123def456/pause", &[&cookie], "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    let paused: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(paused["status"], "paused");
    assert_eq!(post_json(p, "/api/swarms/abc123def456/post", &[&cookie], "{\"text\": \"again\"}").status, 409);
    // resume: a paused swarm runs again; a running one is a conflict.
    let r = post_json(p, "/api/swarms/abc123def456/resume", &[&cookie], "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    let resumed: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(resumed["status"], "running");
    assert_eq!(post_json(p, "/api/swarms/abc123def456/resume", &[&cookie], "{}").status, 409);
    assert_eq!(post_json(p, "/api/swarms/abc123def456/post", &[&cookie], "{\"text\": \"again\"}").status, 200);
    assert_eq!(post_json(p, "/api/swarms/nope/resume", &[&cookie], "{}").status, 404);
    let r = post_json(p, "/api/swarms/abc123def456/stop", &[&cookie], "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    let stopped: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(stopped["status"], "stopped");
    let r = post_json(p, "/api/swarms/abc123def456/close", &[&cookie], "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(call(p, "GET", "/api/swarms/abc123def456", &[&cookie], b"").status, 404);
    // The removal persisted: the file no longer holds the swarm.
    let left: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("data/seimei/dev/swarms.json")).unwrap()).unwrap();
    assert_eq!(left.as_array().unwrap().len(), 0);

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&home);
}
