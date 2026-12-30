//! Integration tests for the thread `icon` field over HTTP: create, patch (set and clear), sanitizing, and persistence.

mod common;

use common::{http_json, start_server};
use serde_json::{Value, json};

fn temp_dir(name: &str) -> std::path::PathBuf {
    common::temp_dir("icontest", name)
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
