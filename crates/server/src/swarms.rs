//! Swarms: the routes behind the swarm pages, next to the threads family.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use seimei_core::util::as_text;
use serde_json::{Value, json};

use crate::{ApiResult, App, body, conflict, ok, text};

type Shared = State<Arc<App>>;

fn swarm_of(app: &App, id: &str) -> Result<seimei_core::swarm::Swarm, Response> {
    app.swarms.find(id).ok_or_else(|| text(StatusCode::NOT_FOUND, "404: Not Found"))
}

/// Every swarm with its members' live states, newest last as swarms.json keeps them.
pub async fn list(State(app): Shared) -> Response {
    let rows: Vec<Value> = app.swarms.all().iter().map(|s| seimei_core::swarm::row(s, &app.pool)).collect();
    ok(json!({"swarms": rows}))
}

/// One swarm: its state, its board and its members' live states.
pub async fn get(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let s = swarm_of(&app, &id)?;
    Ok(ok(seimei_core::swarm::row(&s, &app.pool)))
}

/// A user's message to the swarm: posted as the coordinator, waking the @mentioned (or @all) idle members.
pub async fn post(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let s = swarm_of(&app, &id)?;
    let said = as_text(&b["text"]).trim().to_string();
    if said.is_empty() {
        return Err(text(StatusCode::BAD_REQUEST, "a post needs text"));
    }
    let mentions = seimei_core::swarm::collect_mentions(&s, &said, b["mentions"].as_array().map(Vec::as_slice));
    let (swarm, _) = app.swarms.post(&s.id, "coordinator", &said, mentions.clone()).map_err(conflict)?;
    let names = seimei_core::swarm::wake_targets(&swarm, &mentions, None);
    let note = format!(
        "[swarm \"{}\"] the coordinator posted: {}\nRead the board with swarm_read and answer if it is for you.",
        swarm.title, said
    );
    let woken = seimei_core::swarm::wake_idle(&swarm, &app.pool, &names, &note).await;
    Ok(ok(json!({"ok": true, "swarm": seimei_core::swarm::row(&swarm, &app.pool), "woken": woken})))
}

/// Pauses the swarm: no new board posts; its members keep running.
pub async fn pause(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let s = swarm_of(&app, &id)?;
    let s = app.swarms.set_status(&s.id, "paused").map_err(conflict)?;
    Ok(ok(seimei_core::swarm::row(&s, &app.pool)))
}

/// Resumes a paused swarm: running again, so the board takes posts.
pub async fn resume(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let s = swarm_of(&app, &id)?;
    let s = app.swarms.resume(&s.id).map_err(conflict)?;
    Ok(ok(seimei_core::swarm::row(&s, &app.pool)))
}

/// Stops every running member and marks the swarm stopped.
pub async fn stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let s = swarm_of(&app, &id)?;
    for m in &s.members {
        if let Some(w) = app.pool.get(&m.worker_id)
            && seimei_core::workers::stoppable(&w.state())
        {
            w.stop().await;
        }
    }
    let s = app.swarms.set_status(&s.id, "stopped").map_err(conflict)?;
    Ok(ok(seimei_core::swarm::row(&s, &app.pool)))
}

/// Closes the swarm; with remove_worktrees, also drops the members' worktree folders (branches stay).
pub async fn close(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let b = if bytes.is_empty() { Value::Null } else { body(&bytes)? };
    let s = swarm_of(&app, &id)?;
    if b["remove_worktrees"] == true {
        for m in &s.members {
            if let Some(w) = app.pool.get(&m.worker_id) {
                let _ = app.pool.remove_worktree(&w, false).await;
            }
        }
    }
    let s = app.swarms.remove(&s.id).map_err(conflict)?;
    Ok(ok(json!({"ok": true, "swarm": s.id, "title": s.title})))
}
