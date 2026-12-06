//! The T3 Code plugin: dispatch coding threads, read progress, steer, interrupt and settle over T3 Code's MCP server.
//! Responding to a pending user question in a T3 Code thread asks the user with a card first.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use seimei_core::plugins::{Builtin, Factory, Fut, Session, int};
use seimei_core::t3_code::{
    Client, Config, DEFAULT_MAX_FILES, MAX_FILES_LIMIT, diff_summary, diff_summary_from_read, token_present,
};
use seimei_core::tools::text;
use seimei_core::util::{as_text, chars, truthy};

pub const PLUGIN: Factory = Factory {
    name: "t3code",
    what: "T3 Code: dispatch and follow coding threads across projects",
    needs: "a T3 Code server URL and a scoped session token",
    found: token_present,
    manifest: include_str!("../plugin.toml"),
    prompt: "",
    spec: include_str!("../tools.json"),
    hosted: false,
    make: |cfg, _| Ok(Arc::new(T3Code::new(cfg)?)),
};

const PROMPT: &str = include_str!("../prompt.md");
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_OUTPUT: usize = 30000;

pub struct T3Code {
    client: Client,
}

impl T3Code {
    pub fn new(cfg: &toml::Table) -> Result<Self, String> {
        let config = Config::from_table(cfg)?;
        let client = Client::new(&config)?;
        Ok(T3Code { client })
    }

    async fn projects(&self, a: &Value) -> Result<String, String> {
        let mut args = Map::new();
        if !a["limit"].is_null() {
            args.insert("limit".into(), json!(int(&a["limit"])?.clamp(1, 100)));
        }
        if !a["cursor"].is_null() {
            args.insert("cursor".into(), json!(int(&a["cursor"])?.max(0)));
        }
        let val = self.client.call_tool("t3_project_list", Value::Object(args), TIMEOUT).await?;
        let mut lines = vec![];
        for p in val["projects"].as_array().into_iter().flatten() {
            let id = as_text(&p["id"]);
            let title = as_text(&p["title"]);
            let root = as_text(&p["workspaceRoot"]);
            lines.push(format!("{title} ({id})  {root}"));
        }
        if lines.is_empty() {
            return Ok("No projects registered in T3 Code.".into());
        }
        if let Some(next) = val["nextCursor"].as_u64() {
            lines.push(format!("next cursor: {next}"));
        }
        Ok(lines.join("\n"))
    }

    async fn threads(&self, a: &Value) -> Result<String, String> {
        let query = a["query"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let val = if let Some(q) = query {
            let mut args = json!({"query": q});
            if let Some(pid) = a["project_id"].as_str().filter(|s| !s.is_empty()) {
                args["projectId"] = json!(pid);
            }
            if !a["limit"].is_null() {
                args["limit"] = json!(int(&a["limit"])?.clamp(1, 100));
            }
            self.client.call_tool("t3_thread_search", args, TIMEOUT).await?
        } else {
            let mut args = json!({"allProjects": a["project_id"].is_null(), "includeSubagents": false});
            if let Some(pid) = a["project_id"].as_str().filter(|s| !s.is_empty()) {
                args["projectId"] = json!(pid);
                args["allProjects"] = json!(false);
            }
            if let Some(settled) = a["settled"].as_bool() {
                args["settled"] = json!(settled);
            }
            let limit = if a["limit"].is_null() { 25 } else { int(&a["limit"])?.clamp(1, 100) };
            args["limit"] = json!(limit);
            self.client.call_tool("t3_thread_list", args, TIMEOUT).await?
        };
        let list = val["threads"].as_array().or_else(|| val["results"].as_array());
        let mut lines = vec![];
        for t in list.into_iter().flatten() {
            let tid = as_text(&t["threadId"]);
            let title = as_text(&t["title"]);
            let status = as_text(&t["status"]);
            let model = as_text(&t["model"]);
            let settled = if t["settled"] == true { " [settled]" } else { "" };
            lines.push(format!("{tid}  [{status}]{settled}  {title} ({model})"));
        }
        if lines.is_empty() {
            return Ok("No matching T3 Code threads.".into());
        }
        Ok(lines.join("\n"))
    }

    async fn models(&self, a: &Value) -> Result<String, String> {
        let mut args = Map::new();
        if let Some(s) = a["search"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            args.insert("search".into(), json!(s));
        }
        let val = self.client.call_tool("orchestrator_capabilities", Value::Object(args), TIMEOUT).await?;
        Ok(format_json(&val))
    }

    async fn launch(&self, a: &Value) -> Result<String, String> {
        let title = a["title"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("title is required")?;
        let message = a["message"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("message is required")?;
        let mut args = json!({"title": title, "message": message});
        if truthy(&a["scratch"]) {
            args["scratch"] = json!(true);
        } else if let Some(pid) = a["project_id"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            args["projectId"] = json!(pid);
        }
        if truthy(&a["worktree"]) {
            let mut ws = json!({"type": "worktree"});
            if let Some(base) = a["base_ref"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                ws["baseRef"] = json!(base);
            }
            if let Some(branch) = a["branch"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                ws["branch"] = json!(branch);
            }
            if let Some(origin) = a["start_from_origin"].as_bool() {
                ws["startFromOrigin"] = json!(origin);
            }
            args["workspaceStrategy"] = ws;
        }
        if let Some(model) = a["model"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let mut ms = json!({"model": model});
            if let Some(provider) = a["provider"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                ms["provider"] = json!(provider);
            }
            args["modelSelection"] = ms;
        }
        if let Some(mode) = a["interaction_mode"].as_str().filter(|m| *m == "default" || *m == "plan") {
            args["interactionMode"] = json!(mode);
        }
        let val = self.client.call_tool("t3_thread_launch", args, Duration::from_secs(30)).await?;
        let tid = val["threadId"].as_str().or_else(|| val["thread"]["threadId"].as_str()).unwrap_or("");
        let link = val["link"].as_str().or_else(|| val["thread"]["link"].as_str()).unwrap_or("");
        if !tid.is_empty() {
            let mut out = format!("Launched T3 Code thread {tid}: {title}");
            if !link.is_empty() {
                out.push_str(&format!("\n{link}"));
            }
            return Ok(out);
        }
        Ok(format_json(&val))
    }

    async fn read(&self, a: &Value) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let view = a["view"].as_str().filter(|v| *v == "messages" || *v == "activity").unwrap_or("messages");
        let limit = if a["limit"].is_null() { 20 } else { int(&a["limit"])?.clamp(1, 100) };
        let max_chars = if a["max_chars"].is_null() { 4000 } else { int(&a["max_chars"])?.clamp(200, 20000) };
        let include_diff = if a["include_diff"].is_null() {
            false
        } else {
            a["include_diff"].as_bool().ok_or("include_diff must be a boolean")?
        };
        let max_files = if a["max_files"].is_null() {
            DEFAULT_MAX_FILES
        } else {
            int(&a["max_files"])?.clamp(1, MAX_FILES_LIMIT as i64) as usize
        };
        let mut args = json!({
            "threadId": tid,
            "view": view,
            "limit": limit,
            "maxCharsPerItem": max_chars,
        });
        if !a["after_position"].is_null() {
            args["afterPosition"] = json!(int(&a["after_position"])?.max(-1));
        }
        let val = self.client.call_tool("t3_thread_read", args, TIMEOUT).await?;
        let t = &val["thread"];
        let branch_part = t["branch"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|b| format!(", branch: {b}"))
            .unwrap_or_default();
        let mut out = format!(
            "Thread {} [{}] (model: {}, items: {}, pending: {}{branch_part})\n[untrusted thread content below]\n",
            as_text(&t["title"]),
            as_text(&t["status"]),
            as_text(&t["model"]),
            t["itemCount"].as_u64().unwrap_or(0),
            t["pendingRequestCount"].as_u64().unwrap_or(0),
        );
        if include_diff {
            let summary = if view == "activity" {
                Ok(diff_summary_from_read(&self.client, &val, tid, max_files, None, TIMEOUT).await)
            } else {
                diff_summary(&self.client, tid, max_files, None, TIMEOUT).await
            };
            match summary {
                Ok(diff) => out.push_str(&format!("\n{}\n", diff.format_compact())),
                Err(err) => out.push_str(&format!("\nDiff summary unavailable: {err}\n")),
            }
        }
        for item in val["items"].as_array().into_iter().flatten() {
            let pos = item["position"].as_u64().unwrap_or(0);
            let kind = as_text(&item["type"]);
            let txt = item["text"].as_str().unwrap_or("").trim();
            if txt.is_empty() {
                continue;
            }
            out.push_str(&format!("\n#{pos} [{kind}]:\n{txt}\n"));
        }
        Ok(truncate(&out))
    }

    async fn diff(&self, a: &Value) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let max_files = if a["max_files"].is_null() {
            DEFAULT_MAX_FILES
        } else {
            int(&a["max_files"])?.clamp(1, MAX_FILES_LIMIT as i64) as usize
        };
        let base_ref = a["base_ref"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let format = if a["format"].is_null() {
            "text"
        } else {
            a["format"].as_str().filter(|f| *f == "text" || *f == "json").ok_or("format must be text or json")?
        };
        let summary = diff_summary(&self.client, tid, max_files, base_ref, TIMEOUT).await?;
        if format == "json" {
            let val = serde_json::to_value(&summary).map_err(|e| format!("t3_diff: serialize: {e}"))?;
            return Ok(format_json(&val));
        }
        Ok(truncate(&format!("[untrusted thread content below]\n{}", summary.format_compact())))
    }

    async fn send(&self, a: &Value) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let message = req_str(a, "message")?;
        let mode =
            a["mode"].as_str().filter(|m| matches!(*m, "auto" | "queue" | "steer" | "restart")).unwrap_or("auto");
        let val = self
            .client
            .call_tool("t3_thread_send", json!({"threadId": tid, "message": message, "mode": mode}), TIMEOUT)
            .await?;
        let run = val["runId"].as_str().unwrap_or("");
        if run.is_empty() {
            Ok(format!("Sent to T3 Code thread {tid} ({mode})."))
        } else {
            Ok(format!("Sent to T3 Code thread {tid} ({mode}, run {run})."))
        }
    }

    async fn interrupt(&self, a: &Value) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let mut args = json!({"threadId": tid});
        if let Some(reason) = a["reason"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            args["reason"] = json!(reason);
        }
        self.client.call_tool("t3_thread_interrupt", args, TIMEOUT).await?;
        Ok(format!("Interrupted T3 Code thread {tid}."))
    }

    async fn settle(&self, a: &Value) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let settled =
            if a["settled"].is_null() { true } else { a["settled"].as_bool().ok_or("settled must be a boolean")? };
        let action = if settled { "settle" } else { "unsettle" };
        self.client.call_tool("t3_thread_organize", json!({"threadId": tid, "action": action}), TIMEOUT).await?;
        if settled {
            Ok(format!("Settled T3 Code thread {tid}."))
        } else {
            Ok(format!("Unsettled T3 Code thread {tid}."))
        }
    }

    async fn pending(&self, a: &Value, session: &dyn Session) -> Result<String, String> {
        let tid = req_str(a, "thread_id")?;
        let action = req_str(a, "action")?;
        if !matches!(action, "list" | "read" | "respond") {
            return Err("action must be list, read or respond".into());
        }
        let mut args = json!({"threadId": tid, "action": action});
        if action == "read" || action == "respond" {
            let rid = req_str(a, "request_id")?;
            args["requestId"] = json!(rid);
        }
        if action == "respond" {
            if !a["answers"].is_object() {
                return Err("answers must be an object when action is respond".into());
            }
            let detail = format!(
                "Thread: {tid}\nRequest: {}\nAnswers: {}",
                req_str(a, "request_id")?,
                chars(&a["answers"].to_string(), 1500),
            );
            let card = json!({
                "action": "plugin",
                "target": format!("answer T3 Code question on {tid}"),
                "detail": detail,
            });
            let outcome = session.card(card).await.map_err(|e| format!("T3 Code was not called: {e}"))?;
            if outcome != "approved" {
                return Err(format!("T3 Code was not called: the card was {outcome}."));
            }
            args["answers"] = a["answers"].clone();
        }
        let val = self.client.call_tool("t3_pending_request", args, TIMEOUT).await?;
        Ok(format_json(&val))
    }
}

fn req_str<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a[key].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| format!("{key} is required"))
}

fn truncate(s: &str) -> String {
    if s.chars().count() <= MAX_OUTPUT { s.to_string() } else { format!("{}\n[...]", chars(s, MAX_OUTPUT)) }
}

fn format_json(v: &Value) -> String {
    let raw = serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string());
    truncate(&raw)
}

impl Builtin for T3Code {
    fn prompt(&self, _about: &str) -> Option<String> {
        Some(PROMPT.replace("{url}", self.client.url()))
    }

    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value> {
        Box::pin(async move {
            let res = match tool {
                "t3_projects" => self.projects(args).await,
                "t3_threads" => self.threads(args).await,
                "t3_models" => self.models(args).await,
                "t3_launch" => self.launch(args).await,
                "t3_read" => self.read(args).await,
                "t3_diff" => self.diff(args).await,
                "t3_send" => self.send(args).await,
                "t3_interrupt" => self.interrupt(args).await,
                "t3_settle" => self.settle(args).await,
                "t3_pending" => self.pending(args, session).await,
                other => Err(format!("unknown tool: {other}")),
            };
            match res {
                Ok(out) => text(&out, false),
                Err(err) => text(&err, true),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakeSession {
        outcome: &'static str,
        asked: AtomicBool,
    }

    impl Session for FakeSession {
        fn state(&self) -> &Path {
            Path::new("/tmp")
        }

        fn card(&self, _what: Value) -> Fut<'_, Result<String, String>> {
            self.asked.store(true, Ordering::SeqCst);
            let out = self.outcome.to_string();
            Box::pin(async move { Ok(out) })
        }
    }

    fn mock_server(expected_calls: usize) -> (String, std::thread::JoinHandle<Vec<(String, Value)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut calls = vec![];
            for _ in 0..(expected_calls + 2) {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let rpc: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = rpc["method"].as_str().unwrap_or("");
                let (status, resp_body) = match method {
                    "initialize" => (
                        "200 OK",
                        json!({"jsonrpc": "2.0", "id": rpc["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {}}}).to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/call" => {
                        let name = rpc["params"]["name"].as_str().unwrap_or("").to_string();
                        let args = rpc["params"]["arguments"].clone();
                        calls.push((name.clone(), args.clone()));
                        let inner = match name.as_str() {
                            "t3_project_list" => json!({"projects": [{"id": "p1", "title": "seimei", "workspaceRoot": "/repo/seimei"}]}),
                            "t3_thread_launch" => json!({"threadId": "th-42", "link": "[Fix](t3-thread://v2/e/th-42)"}),
                            "t3_thread_read" => {
                                let view = args["view"].as_str().unwrap_or("messages");
                                let mut items = vec![json!({
                                    "position": 1,
                                    "type": "assistant_message",
                                    "text": "Done updating web view.",
                                    "updatedAt": "2026-12-06T00:00:00Z"
                                })];
                                if view == "activity" {
                                    items.push(json!({
                                        "position": 2,
                                        "itemId": "cp-1",
                                        "type": "checkpoint",
                                        "status": "completed",
                                        "text": r#"[{"path":"crates/core/src/t3_code.rs","kind":"modified","additions":30,"deletions":4},{"path":"web/agents.js","kind":"modified","additions":18,"deletions":2},{"path":"ios/Seimei/AgentsView.swift","kind":"modified","additions":25,"deletions":0}]"#,
                                        "updatedAt": "2026-12-06T00:00:01Z"
                                    }));
                                }
                                json!({
                                    "thread": {
                                        "threadId": "th-42",
                                        "title": "Compact review summary",
                                        "status": "completed",
                                        "model": "test-model",
                                        "branch": "feat/review-summary",
                                        "worktreePath": "/remote-only/worktree/does-not-exist",
                                        "itemCount": 2,
                                        "pendingRequestCount": 0,
                                        "pullRequests": [{"number": 14, "state": "open", "url": "https://example.com/pr/14"}]
                                    },
                                    "items": items
                                })
                            }
                            "t3_thread_organize" => json!({"ok": true}),
                            "t3_pending_request" => json!({"ok": true}),
                            _ => json!({"ok": true}),
                        };
                        (
                            "200 OK",
                            json!({"jsonrpc": "2.0", "id": rpc["id"], "result": {"content": [{"type": "text", "text": inner.to_string()}]}}).to_string(),
                        )
                    }
                    _ => ("400 Bad Request", String::new()),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nMcp-Session-Id: s1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
            calls
        });
        (format!("http://{addr}/mcp"), handle)
    }

    fn plugin_for(url: &str) -> T3Code {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("seimei-t3-test-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tok = dir.join("token");
        std::fs::write(&tok, "tok-123\n").unwrap();
        let mut tbl = toml::Table::new();
        tbl.insert("url".into(), toml::Value::String(url.into()));
        tbl.insert("token_file".into(), toml::Value::String(tok.display().to_string()));
        T3Code::new(&tbl).unwrap()
    }

    #[tokio::test]
    async fn launch_and_projects_round_trip() {
        let (url, handle) = mock_server(2);
        let plugin = plugin_for(&url);
        let sess = FakeSession { outcome: "approved", asked: AtomicBool::new(false) };

        let projs = plugin.call("t3_projects", &json!({}), &sess).await;
        assert_eq!(projs["isError"], false);
        assert!(projs["content"][0]["text"].as_str().unwrap().contains("seimei (p1)"));

        let launched = plugin
            .call(
                "t3_launch",
                &json!({"project_id": "p1", "title": "Fix tests", "message": "Fix failing tests", "worktree": true}),
                &sess,
            )
            .await;
        assert_eq!(launched["isError"], false);
        assert!(launched["content"][0]["text"].as_str().unwrap().contains("th-42"));
        handle.join().unwrap();
    }

    #[tokio::test]
    async fn pending_respond_requires_card_approval() {
        let plugin = plugin_for("http://127.0.0.1:1/mcp");
        let sess = FakeSession { outcome: "denied", asked: AtomicBool::new(false) };
        let res = plugin
            .call(
                "t3_pending",
                &json!({"thread_id": "th-1", "action": "respond", "request_id": "r1", "answers": {"q": "yes"}}),
                &sess,
            )
            .await;
        assert!(sess.asked.load(Ordering::SeqCst));
        assert_eq!(res["isError"], true);
        assert!(res["content"][0]["text"].as_str().unwrap().contains("denied"));
    }

    #[tokio::test]
    async fn settle_and_unsettle_call_thread_organize() {
        let (url, handle) = mock_server(2);
        let plugin = plugin_for(&url);
        let sess = FakeSession { outcome: "denied", asked: AtomicBool::new(false) };

        let settled = plugin.call("t3_settle", &json!({"thread_id": "th-42"}), &sess).await;
        assert_eq!(settled["isError"], false);
        assert_eq!(settled["content"][0]["text"], "Settled T3 Code thread th-42.");
        assert!(!sess.asked.load(Ordering::SeqCst));

        let unsettled = plugin.call("t3_settle", &json!({"thread_id": "th-42", "settled": false}), &sess).await;
        assert_eq!(unsettled["isError"], false);
        assert_eq!(unsettled["content"][0]["text"], "Unsettled T3 Code thread th-42.");

        let calls = handle.join().unwrap();
        assert_eq!(
            calls,
            vec![
                ("t3_thread_organize".into(), json!({"threadId": "th-42", "action": "settle"})),
                ("t3_thread_organize".into(), json!({"threadId": "th-42", "action": "unsettle"})),
            ]
        );
    }

    #[tokio::test]
    async fn settle_validates_inputs() {
        let plugin = plugin_for("http://127.0.0.1:1/mcp");
        let sess = FakeSession { outcome: "approved", asked: AtomicBool::new(false) };

        let missing = plugin.call("t3_settle", &json!({}), &sess).await;
        assert_eq!(missing["isError"], true);
        assert!(missing["content"][0]["text"].as_str().unwrap().contains("thread_id is required"));

        let bad_flag = plugin.call("t3_settle", &json!({"thread_id": "th-1", "settled": "false"}), &sess).await;
        assert_eq!(bad_flag["isError"], true);
        assert!(bad_flag["content"][0]["text"].as_str().unwrap().contains("settled must be a boolean"));
    }

    #[tokio::test]
    async fn diff_returns_compact_text_and_json_with_ui_detection() {
        let (url, handle) = mock_server(2);
        let plugin = plugin_for(&url);
        let sess = FakeSession { outcome: "denied", asked: AtomicBool::new(false) };

        let text_res = plugin.call("t3_diff", &json!({"thread_id": "th-42", "max_files": 2}), &sess).await;
        assert_eq!(text_res["isError"], false);
        let body = text_res["content"][0]["text"].as_str().unwrap();
        assert!(body.contains("Branch: feat/review-summary"));
        assert!(body.contains("Totals: 3 files (+73/-6) [source: checkpoint]"));
        assert!(body.contains("ui_files_changed (2): ios/Seimei/AgentsView.swift, web/agents.js"));
        assert!(body.contains("... and 1 more file"));

        let json_res = plugin.call("t3_diff", &json!({"thread_id": "th-42", "format": "json"}), &sess).await;
        assert_eq!(json_res["isError"], false);
        let parsed: Value = serde_json::from_str(json_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["branch"], "feat/review-summary");
        assert_eq!(parsed["total_files"], 3);
        assert_eq!(parsed["total_additions"], 73);
        assert_eq!(parsed["total_deletions"], 6);
        assert_eq!(parsed["ui_files_changed"], json!(["ios/Seimei/AgentsView.swift", "web/agents.js"]));
        handle.join().unwrap();
    }

    #[tokio::test]
    async fn read_with_include_diff_reuses_activity_or_fetches_summary() {
        let (url, handle) = mock_server(3);
        let plugin = plugin_for(&url);
        let sess = FakeSession { outcome: "denied", asked: AtomicBool::new(false) };

        // view = "activity" + include_diff reuses the single t3_thread_read call.
        let act = plugin
            .call("t3_read", &json!({"thread_id": "th-42", "view": "activity", "include_diff": true}), &sess)
            .await;
        assert_eq!(act["isError"], false);
        let act_text = act["content"][0]["text"].as_str().unwrap();
        assert!(act_text.contains("branch: feat/review-summary"));
        assert!(act_text.contains("Totals: 3 files (+73/-6) [source: checkpoint]"));
        assert!(act_text.contains("ui_files_changed (2): ios/Seimei/AgentsView.swift, web/agents.js"));

        // view = "messages" + include_diff makes a second call for activity diff stats.
        let msg =
            plugin.call("t3_read", &json!({"thread_id": "th-42", "include_diff": true, "max_files": 1}), &sess).await;
        assert_eq!(msg["isError"], false);
        let msg_text = msg["content"][0]["text"].as_str().unwrap();
        assert!(msg_text.contains("... and 2 more files"));
        assert!(msg_text.contains("Done updating web view."));

        let calls = handle.join().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].1["view"], "activity");
        assert_eq!(calls[1].1["view"], "messages");
        assert_eq!(calls[2].1["view"], "activity");
    }

    #[tokio::test]
    async fn diff_and_read_validate_inputs() {
        let plugin = plugin_for("http://127.0.0.1:1/mcp");
        let sess = FakeSession { outcome: "approved", asked: AtomicBool::new(false) };

        let bad_fmt = plugin.call("t3_diff", &json!({"thread_id": "th-1", "format": "xml"}), &sess).await;
        assert_eq!(bad_fmt["isError"], true);
        assert!(bad_fmt["content"][0]["text"].as_str().unwrap().contains("format must be text or json"));

        let bad_flag = plugin.call("t3_read", &json!({"thread_id": "th-1", "include_diff": "yes"}), &sess).await;
        assert_eq!(bad_flag["isError"], true);
        assert!(bad_flag["content"][0]["text"].as_str().unwrap().contains("include_diff must be a boolean"));
    }
}
