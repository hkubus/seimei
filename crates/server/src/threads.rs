//! Project threads, watch rules and the files gallery: routes for persistent threads and drawer pages.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use seimei_core::dispatcher;
use seimei_core::quick::QuickRequest;
use seimei_core::threads::{CreateThread, ProjectThread, UpdateThread};
use seimei_core::util::{as_text, chars, flag};
use serde_json::{Value, json};

use crate::{
    ApiResult, App, MAX_FILES, MAX_IMAGES, blocking_json, body, commands, conflict, decode_images, event_log_page, ok,
    text,
};

type Shared = State<Arc<App>>;

fn thread_of(app: &App, id: &str) -> Result<Arc<ProjectThread>, Response> {
    app.threads.get(id).ok_or_else(|| text(StatusCode::NOT_FOUND, "404: Not Found"))
}

fn opt_str(b: &Value, k: &str) -> Option<String> {
    let s = as_text(&b[k]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn opt_u32(v: &Value) -> Result<Option<u32>, Response> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .and_then(|x| u32::try_from(x).ok())
            .filter(|&x| x >= 1)
            .map(Some)
            .ok_or_else(|| text(StatusCode::BAD_REQUEST, "worker_budget must be a positive integer")),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => s
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&x| x >= 1)
            .map(Some)
            .ok_or_else(|| text(StatusCode::BAD_REQUEST, "worker_budget must be a positive integer")),
        _ => Err(text(StatusCode::BAD_REQUEST, "worker_budget must be a positive integer")),
    }
}

fn norm_project_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Every project thread (open and archived, pinned and newest first), plus defaults, folders, and known projects.
pub async fn list(State(app): Shared) -> Response {
    let list = app.threads.list();
    let rows: Vec<Value> = list.iter().take(500).map(|t| app.threads.row(t)).collect();
    let mut active_keys: Vec<String> = vec![];
    let mut active_cwds: Vec<String> = vec![];
    let mut cwds: Vec<String> = vec![];
    for t in &list {
        let c = t.cwd();
        if !t.archived() {
            let pk = norm_project_key(&t.project());
            if !pk.is_empty() && !active_keys.contains(&pk) {
                active_keys.push(pk);
            }
            if !c.is_empty() && !active_cwds.contains(&c) {
                active_cwds.push(c.clone());
            }
        }
        if !c.is_empty() && !cwds.contains(&c) {
            cwds.push(c);
        }
    }
    for w in app.pool.newest_first().into_iter().take(20) {
        let c = w.rec().cwd;
        if !c.is_empty() && !cwds.contains(&c) {
            cwds.push(c);
        }
    }
    let def_cwd = app.threads.defaults().cwd.display().to_string();
    if !def_cwd.is_empty() && !cwds.contains(&def_cwd) {
        cwds.push(def_cwd.clone());
    }
    // Suggest projects from the task board and recent worker folders, deduped by normalized name and folder.
    let mut seen_keys: Vec<String> = vec![];
    let mut seen_cwds: Vec<String> = vec![];
    let mut projects: Vec<Value> = vec![];
    let mut push_proj = |name: String, cwd: Option<String>| {
        let clean = name.trim().to_string();
        let key = norm_project_key(&clean);
        if key.is_empty() || seen_keys.contains(&key) {
            return;
        }
        if let Some(c) = cwd.as_deref()
            && !c.is_empty()
            && seen_cwds.iter().any(|x| x == c)
        {
            return;
        }
        let has_thread = app.threads.find_by_project(&clean).is_some()
            || active_keys.contains(&key)
            || cwd.as_deref().is_some_and(|c| !c.is_empty() && active_cwds.iter().any(|x| x == c));
        seen_keys.push(key);
        if let Some(c) = cwd.as_deref()
            && !c.is_empty()
        {
            seen_cwds.push(c.to_string());
        }
        projects.push(json!({"name": clean, "cwd": cwd, "has_thread": has_thread}));
    };
    let board_projects: Vec<String> = app.board.lock().unwrap().snapshot()["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str().map(String::from))
        .collect();
    for pname in board_projects {
        let pkey = norm_project_key(&pname);
        let matched_cwd = list
            .iter()
            .find(|t| norm_project_key(&t.project()) == pkey)
            .map(|t| t.cwd())
            .filter(|c| !c.is_empty())
            .or_else(|| {
                cwds.iter()
                    .find(|c| {
                        std::path::Path::new(c)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|b| norm_project_key(b) == pkey)
                    })
                    .cloned()
            });
        push_proj(pname, matched_cwd);
    }
    for c in &cwds {
        if *c == def_cwd {
            continue;
        }
        let derived = seimei_core::threads::derive_project(c, "");
        if !derived.is_empty() {
            push_proj(derived, Some(c.clone()));
        }
    }
    ok(json!({
        "threads": rows,
        "defaults": app.threads.defaults().json(),
        "cwd": cwds.first().cloned().unwrap_or(def_cwd),
        "recent_cwds": cwds,
        "projects": projects,
    }))
}

/// Creates a new project thread immediately ready to chat (no initial message required).
pub async fn create(State(app): Shared, bytes: Bytes) -> ApiResult {
    let mut b = body(&bytes)?;
    let name = opt_str(&b, "name").unwrap_or_default();
    let project = opt_str(&b, "project");
    let cwd = opt_str(&b, "cwd");
    if name.is_empty() && project.is_none() && cwd.is_none() {
        return Err(text(StatusCode::BAD_REQUEST, "project, cwd, or name is required"));
    }
    let worker_budget = if b.get("worker_budget").is_some() { opt_u32(&b["worker_budget"])? } else { None };
    let req = CreateThread {
        name,
        project,
        cwd,
        harness: opt_str(&b, "harness"),
        model: opt_str(&b, "model"),
        effort: opt_str(&b, "effort"),
        mode: opt_str(&b, "mode"),
        instructions: opt_str(&b, "instructions"),
        goal: opt_str(&b, "goal"),
        icon: opt_str(&b, "icon"),
        worker_budget,
        spawned_by: None,
        pinned: flag(&b["pinned"]),
    };
    let t = app.threads.create(req).map_err(|e| {
        let code = if e.contains("already exists") { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
        text(code, &e)
    })?;
    let has_text = !as_text(&b["text"]).trim().is_empty();
    let has_images = b["images"].as_array().is_some_and(|a| !a.is_empty());
    let has_files = b["files"].as_array().is_some_and(|a| !a.is_empty());
    if has_text || has_images || has_files {
        let _ = send_to_thread(&app, &t, &mut b).await?;
    }
    Ok(ok(json!({"thread": app.threads.row(&t)})))
}

/// A project thread's row, live dispatcher state, and paginated event log (`?before=`, `?after=`, `?limit=`).
pub async fn history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let t = thread_of(&app, &id)?;
    let parse_id = |k: &str| {
        q.get(k).filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).and_then(|v| v.parse::<i64>().ok())
    };
    let limit = q.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(200).clamp(1, 1000);
    let (events, reset) = event_log_page(t.log.clone(), parse_id("before"), parse_id("after"), limit).await;
    let mut row = app.threads.row(&t);
    let t_ctx = t.clone();
    if let Ok(ctx) = tokio::task::spawn_blocking(move || t_ctx.context_pct()).await {
        row["context"] = json!(ctx);
    }
    let events: Vec<Value> = events.iter().map(|e| app.sized(e).into_owned()).collect();
    Ok(ok(json!({
        "thread": row,
        "state": t.dispatcher.state(),
        "events": events,
        "last": t.log.last_id(),
        "reset": reset,
    })))
}

/// Updates a project thread's settings (`PATCH /api/threads/{id}`).
pub async fn update(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let Some(obj) = b.as_object() else {
        return Err(text(StatusCode::BAD_REQUEST, "expected JSON object"));
    };
    let mut patch = UpdateThread::default();
    if obj.contains_key("name") {
        patch.name = Some(as_text(&b["name"]));
    }
    if obj.contains_key("project") {
        patch.project = Some(as_text(&b["project"]));
    }
    if obj.contains_key("cwd") {
        patch.cwd = Some(as_text(&b["cwd"]));
    }
    if obj.contains_key("harness") {
        patch.harness = Some(as_text(&b["harness"]));
    }
    if obj.contains_key("model") {
        patch.model = Some(as_text(&b["model"]));
    }
    if let Some(v) = obj.get("effort") {
        let e = as_text(v).trim().to_string();
        patch.effort = Some((!v.is_null() && !e.is_empty()).then_some(e));
    }
    if obj.contains_key("mode") {
        patch.mode = Some(as_text(&b["mode"]));
    }
    if let Some(v) = obj.get("instructions") {
        let s = as_text(v).trim().to_string();
        patch.instructions = Some((!v.is_null() && !s.is_empty()).then_some(s));
    }
    if let Some(v) = obj.get("goal") {
        let s = as_text(v).trim().to_string();
        patch.goal = Some((!v.is_null() && !s.is_empty()).then_some(s));
    }
    if let Some(v) = obj.get("icon") {
        let s = as_text(v).trim().to_string();
        patch.icon = Some((!v.is_null() && !s.is_empty()).then_some(s));
    }
    if let Some(v) = obj.get("worker_budget") {
        patch.worker_budget = Some(opt_u32(v)?);
    }
    if let Some(v) = obj.get("pinned") {
        patch.pinned = Some(flag(v));
    }
    if let Some(v) = obj.get("archived") {
        patch.archived = Some(flag(v));
    }
    let t = app.threads.update(&id, patch).await.map_err(|e| {
        let code = if e.contains("already exists") { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
        text(code, &e)
    })?;
    Ok(ok(json!({"thread": app.threads.row(&t)})))
}

/// Sends a user message, slash command, or busy-turn parallel/queued prompt into a project thread.
pub async fn send(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let t = thread_of(&app, &id)?;
    let mut b = body(&bytes)?;
    drop(bytes);
    let resp = send_to_thread(&app, &t, &mut b).await?;
    Ok(ok(resp))
}

async fn send_to_thread(app: &Arc<App>, t: &Arc<ProjectThread>, b: &mut Value) -> Result<Value, Response> {
    let said = as_text(&b["text"]).trim().to_string();
    let take_list = |b: &mut Value, k: &str| match b[k].take() {
        Value::Null => Some(vec![]),
        Value::Array(a) => Some(a),
        _ => None,
    };
    let (Some(images), Some(attached)) = (take_list(b, "images"), take_list(b, "files")) else {
        return Err(text(
            StatusCode::BAD_REQUEST,
            &format!("text, up to {MAX_IMAGES} images or up to {MAX_FILES} files"),
        ));
    };
    if (said.is_empty() && images.is_empty() && attached.is_empty())
        || images.len() > MAX_IMAGES
        || attached.len() > MAX_FILES
    {
        return Err(text(
            StatusCode::BAD_REQUEST,
            &format!("text, up to {MAX_IMAGES} images or up to {MAX_FILES} files"),
        ));
    }
    let id_of = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
    let ids: Vec<String> = attached.iter().map(id_of).collect();
    let uploads = app.uploads.clone();
    let infos: Option<Vec<Value>> =
        tokio::task::spawn_blocking(move || ids.iter().map(|i| uploads.model_info(i)).collect()).await.ok().flatten();
    let Some(mut infos) = infos else { return Err(text(StatusCode::BAD_REQUEST, "unknown file")) };
    let (names, saved) = decode_images(app, images, &mut infos).await?;
    let cid = Some(chars(&as_text(&b["cid"]), 40)).filter(|c| !c.is_empty());

    // Unarchive automatically if the user writes to an archived thread.
    if t.archived() {
        let _ = app.threads.update(&t.id, UpdateThread { archived: Some(false), ..UpdateThread::default() }).await;
    }

    if names.is_empty()
        && infos.is_empty()
        && let Some((cmd_name, cmd_arg)) = commands::parse(&said)
    {
        let mut uev = json!({"type": "user", "text": said, "lane": "c"});
        if let Some(c) = cid.as_deref() {
            uev["cid"] = json!(c);
        }
        let user_ev = t.log.add(uev).map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
        let user_id = user_ev["id"].as_i64().unwrap_or(0);
        let reply_text = commands::run_thread(app, t, cmd_name, cmd_arg).await;
        let reply_ev = t
            .log
            .add(json!({
                "type": "assistant",
                "text": reply_text,
                "lane": "c",
                "re": user_id,
                "command": cmd_name,
            }))
            .map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
        app.threads.touch_activity(&t.id);
        return Ok(json!({
            "ok": true,
            "mode": "command",
            "command": cmd_name,
            "id": user_id,
            "event": app.sized(&user_ev),
            "reply": app.sized(&reply_ev),
        }));
    }

    let reply_id = match &b["reply"] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    let reply = match reply_id {
        Some(n) => {
            let log = t.log.clone();
            tokio::task::spawn_blocking(move || log.get(n))
                .await
                .ok()
                .flatten()
                .filter(|ev| !dispatcher::quoted(ev).0.is_empty())
        }
        None => None,
    };

    let mode = b["mode"].as_str().unwrap_or("");
    if t.dispatcher.busy() && !app.approvals.open_for(Some(&t.id)) {
        if mode.is_empty() || mode == "parallel" {
            let quick = app.quick.for_dispatcher(t.dispatcher.clone(), t.log.clone());
            let ev = quick.send(QuickRequest {
                text: said,
                names,
                images: saved,
                files: infos,
                cid,
                reply: reply.map(|e| (*e).clone()),
            });
            let id = ev["id"].as_i64().unwrap_or(0);
            let mode = if ev["parallel"].as_bool().unwrap_or(false) {
                "parallel"
            } else if ev["queued"].as_bool().unwrap_or(false) {
                "queue"
            } else {
                "dispatcher"
            };
            app.threads.touch_activity(&t.id);
            return Ok(json!({"ok": true, "mode": mode, "id": id, "event": app.sized(&ev)}));
        }
        if mode == "queue" {
            let ev = t.dispatcher.queue(&said, &names, saved, &infos, cid.as_deref(), reply.as_deref());
            let id = ev["id"].as_i64().unwrap_or(0);
            app.threads.touch_activity(&t.id);
            return Ok(json!({"ok": true, "mode": "queue", "id": id, "event": app.sized(&ev)}));
        }
    }

    app.approvals.chat_for(Some(&t.id));
    let ev = t.dispatcher.send(&said, &names, saved, &infos, cid.as_deref(), reply.as_deref());
    let id = ev["id"].as_i64().unwrap_or(0);
    app.threads.touch_activity(&t.id);
    Ok(json!({"ok": true, "mode": "dispatcher", "id": id, "event": app.sized(&ev)}))
}

pub async fn stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let t = thread_of(&app, &id)?;
    t.dispatcher.interrupt();
    Ok(ok(json!({"ok": true})))
}

/// The user saw the thread up to this event of its log.
pub async fn seen(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    app.threads.seen(&id, b["last"].as_i64().unwrap_or(0));
    Ok(ok(json!({"ok": true})))
}

/// The user switches the thread's model or effort (thin wrapper over `PATCH /api/threads/{id}`).
pub async fn tune(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let model = opt_str(&b, "model");
    let effort = opt_str(&b, "effort");
    if model.is_none() && effort.is_none() {
        return Err(text(StatusCode::BAD_REQUEST, "model or effort"));
    }
    let patch = UpdateThread { model, effort: effort.map(Some), ..UpdateThread::default() };
    let t = app.threads.update(&id, patch).await.map_err(|e| {
        let code = if e.contains("already exists") { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
        text(code, &e)
    })?;
    Ok(ok(app.threads.row(&t)))
}

/// The user switches the thread's permission mode.
pub async fn mode(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let m = as_text(&b["mode"]).trim().to_string();
    let patch = UpdateThread { mode: Some(m), ..UpdateThread::default() };
    let t = app.threads.update(&id, patch).await.map_err(|e| {
        let code = if e.contains("already exists") { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
        text(code, &e)
    })?;
    Ok(ok(app.threads.row(&t)))
}

/// Compacts the thread's context on demand.
pub async fn compact(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let t = thread_of(&app, &id)?;
    let msg = t.dispatcher.compact().await.map_err(conflict)?;
    Ok(ok(json!({"ok": true, "text": msg})))
}

/// Starts a fresh harness session for this thread with recap and recent messages (`/new`).
pub async fn rollover(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let t = thread_of(&app, &id)?;
    let msg = t.dispatcher.rollover().await.map_err(conflict)?;
    Ok(ok(json!({"ok": true, "text": msg})))
}

/// One project thread's run metrics, for the Thread Settings/Details sheet.
pub async fn metrics(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    Ok(blocking_json(move || json!({"metrics": app.thread_metrics(&id)})).await)
}

/// Permanently deletes a project thread and its log, reassigning live owned work to Main.
pub async fn delete(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    app.threads.delete(&id).await.map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(ok(json!({"ok": true})))
}

pub async fn rename(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let patch = UpdateThread { name: Some(as_text(&b["name"])), ..UpdateThread::default() };
    let t = app.threads.update(&id, patch).await.map_err(|e| {
        let code = if e.contains("already exists") { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
        text(code, &e)
    })?;
    Ok(ok(app.threads.row(&t)))
}

pub async fn archive(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let _ = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let archived = flag(&b["archived"]);
    let patch = UpdateThread { archived: Some(archived), ..UpdateThread::default() };
    let t = app.threads.update(&id, patch).await.map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    Ok(ok(json!({"archived": t.archived(), "thread": app.threads.row(&t)})))
}

/// The armed watch rules, one row each.
pub async fn watches(State(app): Shared) -> Response {
    ok(json!({"watches": app.watches.rows()}))
}

/// The user removes a watch rule; its owning thread (or Main) hears it at its next turn.
pub async fn watch_remove(State(app): Shared, UrlPath(id): UrlPath<String>) -> Response {
    let owner = app.watches.owner_of(&id);
    let row = app.watches.rows().into_iter().find(|r| r["id"] == json!(id));
    if !app.watches.remove(&id) {
        return text(StatusCode::NOT_FOUND, "404: Not Found");
    }
    let what = row.map(|r| as_text(&r["title"])).unwrap_or_default();
    let line = format!("the user removed the watch rule {id} ({})", chars(&what, 200));
    app.pool.notify_for(owner.as_deref(), &line, false, None);
    ok(json!({"ok": true}))
}

/// Gallery rows this page holds at most.
const GALLERY: usize = 600;

/// Every picture and file shown or sent across Main and open project threads, newest first.
pub async fn gallery(State(app): Shared) -> Response {
    let items = tokio::task::spawn_blocking(move || gallery_items(&app)).await.unwrap_or_default();
    ok(json!({"items": items}))
}

fn gallery_items(app: &super::App) -> Vec<Value> {
    let mut items = vec![];
    let has_media_key = |line: &[u8]| {
        line.windows(7).any(|w| w == b"\"image\"" || w == b"\"files\"")
            || line.windows(6).any(|w| w == b"\"file\"")
            || line.windows(8).any(|w| w == b"\"images\"")
    };
    let mut collect = |log: &seimei_core::events::EventLog, thread: Option<(&str, &str)>, limit: usize| {
        let mut got = 0usize;
        log.for_each_line_rev(|line| {
            if got >= limit {
                return false;
            }
            if !has_media_key(line) {
                return true;
            }
            let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
            let from = match (ev["type"].as_str(), ev["from"].as_str()) {
                (Some("user"), _) => "you",
                (_, Some("seimei") | None) => thread.map_or(app.brand.as_str(), |(_, name)| name),
                (_, Some(f)) => f,
            };
            let mut base = json!({"event": ev["id"], "t": ev["t"], "from": from, "caption": ev["caption"]});
            if let Some((tid, tname)) = thread {
                base["thread"] = json!(tid);
                base["thread_name"] = json!(tname);
            }
            let mut add = |extra: Value| {
                let mut item = base.clone();
                for (k, v) in extra.as_object().into_iter().flatten() {
                    item[k] = v.clone();
                }
                items.push(item);
                got += 1;
            };
            match ev["type"].as_str() {
                Some("image") => {
                    let dims = app.files.dims(ev["file"].as_str().unwrap_or(""));
                    add(json!({"type": "image", "file": ev["file"], "size": dims}));
                }
                Some("file") => add(json!({
                    "type": "file",
                    "file": ev["file"],
                    "name": ev["name"],
                    "bytes": ev["size"],
                    "kind": ev["kind"],
                })),
                Some("user") => {
                    for f in ev["files"].as_array().into_iter().flatten().rev() {
                        add(json!({
                            "type": "file",
                            "file": f["id"],
                            "name": f["name"],
                            "bytes": f["size"],
                            "kind": f["kind"],
                        }));
                    }
                    for name in ev["images"].as_array().into_iter().flatten().rev() {
                        let dims = app.files.dims(name.as_str().unwrap_or(""));
                        add(json!({"type": "image", "file": name, "size": dims}));
                    }
                }
                _ => {}
            }
            got < limit
        });
    };
    collect(&app.events, None, GALLERY);
    for t in app.threads.list() {
        if t.archived() {
            continue;
        }
        let name = t.name();
        collect(&t.log, Some((&t.id, &name)), 100);
    }
    items.sort_by(|a, b| b["t"].as_f64().unwrap_or(0.0).total_cmp(&a["t"].as_f64().unwrap_or(0.0)));
    items.truncate(GALLERY);
    items
}
