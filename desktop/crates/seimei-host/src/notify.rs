//! The push socket: the server's notifications for this computer, shown by the OS.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::Host;
use crate::device::{self, Error, Session, Socket};

#[derive(Deserialize)]
struct PushFrame<'a> {
    #[serde(default)]
    cancel: Option<&'a str>,
    #[serde(default)]
    title: Option<&'a str>,
    #[serde(default)]
    body: Option<&'a str>,
}

/// The title and body of a push, or None for one that only takes another back or has nothing to show.
pub fn note(frame: &str, brand: &str) -> Option<(String, String)> {
    let f: PushFrame<'_> = serde_json::from_str(frame).ok()?;
    if f.cancel.is_some_and(|s| s.trim() == "1") {
        return None;
    }
    let title = f.title.unwrap_or_default().trim();
    let body = f.body.unwrap_or_default().trim();
    if title.is_empty() && body.is_empty() {
        return None;
    }
    Some((if title.is_empty() { brand.into() } else { title.into() }, body.into()))
}

/// Keeps the push socket open while the pairing lasts. The server holds pushes while the page is open in the window.
pub async fn listen<H: Host>(desk: Arc<H>, session: Arc<Session>) {
    let url = device::ws_url(&session.server.base, "api/push/ws");
    let mut secret: Option<String> = None;
    let mut wait = 1;
    loop {
        if secret.is_none() {
            match session.post("api/devices/push", json!({"ws": true})).await {
                Ok(v) => secret = v["ws"].as_str().map(String::from),
                Err(Error::Unpaired) => return desk.forget(&session, &Error::Unpaired.to_string()),
                Err(e) => eprintln!("seimei: push registration failed: {e}"),
            }
        }
        if let Some(s) = &secret {
            match device::connect(&url, &format!("Push {} {s}", session.pairing.device)).await {
                Ok(ws) => {
                    wait = 1;
                    read(desk.as_ref(), ws).await;
                }
                Err(Error::Status(401, _)) => secret = None,
                Err(e) => eprintln!("seimei: push socket: {e}"),
            }
        }
        sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(60);
    }
}

/// The server pings every 45 s, so two minutes of silence means the socket is dead.
async fn read<H: Host>(desk: &H, mut ws: Socket) {
    loop {
        match timeout(Duration::from_secs(120), ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Some((title, body)) = note(&t, &desk.brand()) {
                    desk.notify(&title, &body);
                }
            }
            Ok(Some(Ok(Message::Close(_)) | Err(_)) | None) | Err(_) => return,
            Ok(Some(Ok(_))) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes() {
        let card = r#"{"kind": "approval", "tag": "approval:a1", "title": "Run a command", "body": "ls", "aid": "a1"}"#;
        assert_eq!(note(card, "meimei"), Some(("Run a command".into(), "ls".into())));
        assert_eq!(note(r#"{"kind": "approval", "tag": "approval:a1", "cancel": "1"}"#, "meimei"), None);
        assert_eq!(
            note(r#"{"tag": "quiet", "title": "", "body": "done"}"#, "meimei"),
            Some(("meimei".into(), "done".into()))
        );
        assert_eq!(
            note(r#"{"tag": "quiet", "title": "", "body": "done"}"#, "kuro"),
            Some(("kuro".into(), "done".into()))
        );
        assert_eq!(note(r#"{"kind": "adb", "tag": "adb", "id": "3"}"#, "meimei"), None);
        assert_eq!(note("not json", "meimei"), None);
    }
}
