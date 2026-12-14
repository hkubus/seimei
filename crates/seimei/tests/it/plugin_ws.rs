//! A plugin's socket for paired apps (GET /api/plugins/<name>/ws) on a real `seimei serve --dev` with the computer plugin:
//! only a paired app's bearer token gets one, frames go both ways, and unpairing the app cuts it.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, COOKIE, HeaderName};
use tokio_tungstenite::tungstenite::{self, Message};

use crate::access::{device_token, login, pair_phone, post_json, start_with};

fn request(port: u16, plugin: &str, header: Option<(HeaderName, &str)>) -> tungstenite::handshake::client::Request {
    let mut req = format!("ws://127.0.0.1:{port}/api/plugins/{plugin}/ws").into_client_request().unwrap();
    if let Some((k, v)) = header {
        req.headers_mut().insert(k, v.parse().unwrap());
    }
    req
}

/// The status and body of an upgrade the server refuses.
async fn refused(port: u16, plugin: &str, header: Option<(HeaderName, &str)>) -> (u16, String) {
    match tokio_tungstenite::connect_async(request(port, plugin, header)).await {
        Err(tungstenite::Error::Http(r)) => {
            (r.status().as_u16(), String::from_utf8_lossy(r.body().as_deref().unwrap_or_default()).into())
        }
        other => panic!("{plugin}: not refused: {:?}", other.map(|_| ())),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_paired_app_connects_to_a_plugin() {
    let srv = start_with("plugin-ws", "[plugins]\nenabled = [\"computer\", \"music\"]\n");
    let p = srv.port;
    let cookie = login(p);
    let (laptop, key) = pair_phone(p, &cookie, "laptop");
    let token = device_token(p, &laptop, &key);
    let browser = cookie.split_once(": ").unwrap().1.to_string();
    let as_cookie = format!("{}={token}", browser.split('=').next().unwrap());
    let bearer = format!("Bearer {token}");
    let only_apps = json!({"error": "only a paired app connects"}).to_string();

    assert_eq!(refused(p, "computer", None).await, (401, "Sign in required.".into()));
    assert_eq!(refused(p, "computer", Some((COOKIE, &browser))).await, (403, only_apps.clone()));
    assert_eq!(refused(p, "computer", Some((COOKIE, &as_cookie))).await, (403, only_apps));
    let none = json!({"error": "this plugin takes no connections"}).to_string();
    assert_eq!(refused(p, "music", Some((AUTHORIZATION, &bearer))).await, (404, none));
    let unknown = json!({"error": "no plugin radio"}).to_string();
    assert_eq!(refused(p, "radio", Some((AUTHORIZATION, &bearer))).await, (404, unknown));

    let (mut sock, _) =
        tokio_tungstenite::connect_async(request(p, "computer", Some((AUTHORIZATION, &bearer)))).await.unwrap();
    // The app's stop key stops seimei, which halts every computer: this one hears it back.
    sock.send(Message::text(json!({"event": "stop"}).to_string())).await.unwrap();
    let heard = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = sock.next().await {
            if let Message::Text(t) = msg {
                return serde_json::from_str::<Value>(&t).unwrap();
            }
        }
        Value::Null
    });
    assert_eq!(heard.await.unwrap(), json!({"event": "halt"}));

    let r = post_json(p, &format!("/api/devices/{laptop}/revoke"), &[cookie.as_str()], "{}");
    assert_eq!(r.status, 200, "{}", r.body);
    let closed = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok(msg)) = sock.next().await {
            if let Message::Close(_) = msg {
                break;
            }
        }
    });
    assert!(closed.await.is_ok(), "the socket outlived its app's pairing");
}
