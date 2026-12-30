//! Shared HTTP server harness for standalone seimei-server integration tests.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Apns, Fcm, Push, WebPush};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub fn temp_dir(prefix: &str, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("seimei-{prefix}-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub async fn start_server(state: &Path, work: &Path) -> (Arc<seimei_server::App>, u16, tokio::task::JoinHandle<()>) {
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

pub async fn http_json(port: u16, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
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
