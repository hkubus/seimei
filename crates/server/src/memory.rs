//! The Memory page's routes (docs/architecture.md): notes.md and style.md as they are, their history, each change's diff, and Restore.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use seimei_core::util::as_text;
use serde_json::{Value, json};

use crate::{App, body, json_status, ok};

type Shared = State<Arc<App>>;

/// Runs off the async threads (it reads the files, and a long file's diff takes a moment); Err is a 400 with the reason.
async fn blocking<T: Send + 'static>(run: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, Response> {
    let done = tokio::task::spawn_blocking(run).await.unwrap_or_else(|e| Err(e.to_string()));
    done.map_err(|e| json_status(StatusCode::BAD_REQUEST, json!({"error": e})))
}

/// Each file as it is now.
pub(crate) async fn files(State(app): Shared) -> Response {
    let m = app.memory.clone();
    let files = tokio::task::spawn_blocking(move || m.files()).await.unwrap_or_default();
    ok(json!({"files": files}))
}

pub(crate) async fn log(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let m = app.memory.clone();
    let file = q.get("file").cloned().unwrap_or_default();
    let changes = attempt!(blocking(move || m.log(&file)).await);
    ok(json!({"changes": changes}))
}

pub(crate) async fn diff(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let m = app.memory.clone();
    let file = q.get("file").cloned().unwrap_or_default();
    let diff = attempt!(blocking(move || m.diff(change(id.parse().ok())?, &file)).await);
    ok(json!({"diff": diff}))
}

/// Puts a file back as it was after a change; the chat says so and the dispatcher hears it with its next message.
pub(crate) async fn restore(State(app): Shared, bytes: Bytes) -> Response {
    let b: Value = attempt!(body(&bytes));
    let m = app.memory.clone();
    let file = as_text(&b["file"]);
    let f = file.clone();
    let Some((id, what)) = attempt!(blocking(move || m.restore(change(b["id"].as_u64())?, &f)).await) else {
        return ok(json!({"id": null}));
    };
    app.events.add(json!({"type": "system", "text": format!("{what}.")}));
    let line = format!(
        "The user restored {file} to an earlier version on the Memory page; read it again before relying on it."
    );
    app.dispatcher.note(&line, Some(&format!("memory:{file}")));
    ok(json!({"id": id}))
}

fn change(id: Option<u64>) -> Result<u64, String> {
    id.ok_or_else(|| "No such change".into())
}
