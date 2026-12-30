//! Integration tests for the thread `icon` field over HTTP: create, patch (set and clear), sanitizing, and persistence.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Apns, Fcm, Push, WebPush};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("seimei-icontest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start_server(state: &Path, work: &Path) -> (Arc<seimei_server::App>, u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let push = Push::new(
        events.clone(),
        None,
        Fcm::new(state.join("nofcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
        Apns::new(state.join("noapns")),
    );
    let plugins = Arc::new(Plugins::load_at(&toml::Table::new(), state, "", &[]));
    let disp: toml::Table =
        format!("model = \"opus\"\ncwd = \"{}\"\nname = \"seimei-test\"\n", work.display()).parse().unwrap();
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events,
            auth: None,
            origins: HashSet::from([format!("http://localhost:{port}")]),
            web: Some(state.join("noweb")),
            state: state.into(),
            push,
            dispatcher: dispatcher::Config::new(&disp, "default", "test machine", true),
            shikigami: "default".into(),
            terminal: String::new(),
            plugins,
            asr: None,
            voice: seimei_core::voice::Config::from_toml(None),
            memory: seimei_core::memory::Config::default(),
            theme: Default::default(),
        })
        .unwrap(),
    );
    let handle = tokio::spawn({
        let app = app.clone();
        async move {
            let _ = axum::serve(listener, seimei_server::router(app)).await;
        }
    });
    (app, port, handle)
}

async fn http_json(port: u16, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n");
    if body.is_some() {
        req += &format!(
            "Origin: http://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        );
    }
    req += "\r\n";
    req += &payload;
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    let (head, body_str) = text.split_once("\r\n\r\n").expect("http response");
    let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let decoded = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body_str)
    } else {
        body_str.to_string()
    };
    let val: Value = serde_json::from_str(&decoded).unwrap_or_else(|e| panic!("bad json ({status}): {e}: {decoded}"));
    (status, val)
}

fn decode_chunked(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((len_hex, after)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(len_hex.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&after[..n]);
        rest = &after[n + 2..];
    }
    out
}

fn row<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(id))
        .unwrap_or_else(|| panic!("thread {id} missing from {list}"))
}

#[tokio::test]
async fn icon_create_patch_and_persistence() {
    let base = temp_dir("icon");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();

    // A pre-existing threads.json entry without an icon field must keep loading (backward compatible).
    std::fs::write(
        state.join("threads.json"),
        json!([{"id": "seed0001", "name": "Seeded", "project": "seeded", "created": 1.0, "updated": 1.0}]).to_string(),
    )
    .unwrap();

    let (app, port, handle) = start_server(&state, &work).await;

    // 1. The seeded thread lists with a null icon.
    let (status, list) = http_json(port, "GET", "/api/threads", None).await;
    assert_eq!(status, 200);
    assert_eq!(row(&list, "seed0001")["icon"], Value::Null);

    // 2. Create with an icon: stored trimmed, and capped at 32 Unicode scalar values.
    let (status, created) = http_json(
        port,
        "POST",
        "/api/threads",
        Some(&json!({"name": "Rocket", "project": "p-rocket", "icon": "  rocket  "})),
    )
    .await;
    assert_eq!(status, 200, "{created}");
    let rid = created["thread"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["thread"]["icon"], json!("rocket"));

    let long_icon = "x".repeat(40);
    let (status, created2) =
        http_json(port, "POST", "/api/threads", Some(&json!({"name": "Long", "project": "p-long", "icon": long_icon})))
            .await;
    assert_eq!(status, 200, "{created2}");
    assert_eq!(created2["thread"]["icon"].as_str().unwrap().chars().count(), 32);

    let emoji_icon = "🔥".repeat(40);
    let (status, created3) = http_json(
        port,
        "POST",
        "/api/threads",
        Some(&json!({"name": "Emoji", "project": "p-emoji", "icon": emoji_icon})),
    )
    .await;
    assert_eq!(status, 200, "{created3}");
    assert_eq!(created3["thread"]["icon"].as_str().unwrap().chars().count(), 32);

    // 3. Create without an icon stays null.
    let (status, created4) =
        http_json(port, "POST", "/api/threads", Some(&json!({"name": "Plain", "project": "p-plain"}))).await;
    assert_eq!(status, 200, "{created4}");
    assert_eq!(created4["thread"]["icon"], Value::Null);

    // 4. PATCH sets, replaces, and clears (empty string and null both clear).
    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": "bot"}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], json!("bot"));

    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": "  wrench  "}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], json!("wrench"));

    let (status, patched) = http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": ""}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], Value::Null);

    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": "flask"}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], json!("flask"));
    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": null}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], Value::Null);

    // A PATCH that omits icon leaves it untouched.
    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"icon": "server"}))).await;
    assert_eq!(status, 200, "{patched}");
    let (status, patched) =
        http_json(port, "PATCH", &format!("/api/threads/{rid}"), Some(&json!({"name": "Rocket Two"}))).await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["thread"]["icon"], json!("server"));

    // 5. Persistence: threads.json on disk carries the icon, and a restart reloads it.
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(state.join("threads.json")).unwrap()).unwrap();
    let saved_row = saved.as_array().unwrap().iter().find(|t| t["id"] == json!(rid)).unwrap();
    assert_eq!(saved_row["icon"], json!("server"));
    let seeded_saved = saved.as_array().unwrap().iter().find(|t| t["id"] == json!("seed0001")).unwrap();
    assert!(seeded_saved.get("icon").is_none(), "null icon is not written back: {seeded_saved}");

    handle.abort();
    drop(app);
    let (_app2, port2, handle2) = start_server(&state, &work).await;
    let (status, list) = http_json(port2, "GET", "/api/threads", None).await;
    assert_eq!(status, 200);
    assert_eq!(row(&list, &rid)["icon"], json!("server"));
    assert_eq!(row(&list, "seed0001")["icon"], Value::Null);

    handle2.abort();
    let _ = std::fs::remove_dir_all(&base);
}
