//! Data export against a real `seimei serve --dev` (docs/security.md): one gzipped JSON Lines file, config secrets hidden, denied paths left out, and a note in the chat.

use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::access::{call, call_raw, login, post_json, start_with};

const TOKEN: &str = "sekrit-token-4417";
const PATH_KEY: &str = "k3y-in-the-path-0123456789";
const PG: &str = "pg-pass-4417";
const CAMEL: &str = "camel-token-4417";
const DB_PW: &str = "db-pw-4417";
const KEY_LINE: &str = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";

/// A chunked body joined back together.
pub(crate) fn unchunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let end = b.windows(2).position(|w| w == b"\r\n").expect("a chunk size");
        let size = std::str::from_utf8(&b[..end]).unwrap().split(';').next().unwrap().trim();
        let n = usize::from_str_radix(size, 16).unwrap();
        if n == 0 {
            return out;
        }
        out.extend_from_slice(&b[end + 2..end + 2 + n]);
        b = &b[end + 4 + n..];
    }
}

#[test]
fn export_hides_secrets_and_denied_files() {
    let config = format!(
        "[approvals]\ndeny_paths = [\"~/data/seimei/dev/style.md\"]\n\
         [plugins.scout]\nurl = \"http://127.0.0.1:9/mcp\"\nheaders = {{ Authorization = \"Bearer {TOKEN}\" }}\n\
         [plugins.deals]\nurl = \"http://127.0.0.1:9/{PATH_KEY}/mcp\"\n\
         env = {{ PGPASSWORD = \"{PG}\", accessToken = \"{CAMEL}\", DB = \"postgres://app:{DB_PW}@db.local/x\" }}\n"
    );
    let srv = start_with("export", &config);
    let p = srv.port;
    let state = srv.home.join("data/seimei/dev");
    std::fs::write(state.join("notes.md"), "buy oat milk\n").unwrap();
    std::fs::write(state.join("style.md"), "a denied file\n").unwrap();
    // A key in seimei's signing folder, and an agent that printed it: once with line numbers, once a line of it.
    let signing = srv.home.join("data/seimei/signing");
    std::fs::create_dir_all(&signing).unwrap();
    std::fs::write(
        signing.join("upload.pem"),
        format!("-----BEGIN PRIVATE KEY-----\n{KEY_LINE}\n-----END PRIVATE KEY-----\n"),
    )
    .unwrap();
    let cookie = login(p);
    let said = format!("the scout token is {TOKEN}, and {PATH_KEY} {PG} {CAMEL} {DB_PW}");
    let r = post_json(p, "/api/send", &[cookie.as_str()], &json!({"text": said}).to_string());
    assert_eq!(r.status, 200, "{}", r.body);
    let shown =
        [format!("1\t-----BEGIN PRIVATE KEY-----\n2\t{KEY_LINE}\n3\t-----END PRIVATE KEY-----"), KEY_LINE.into()];
    let mut log = std::fs::OpenOptions::new().append(true).open(state.join("events.jsonl")).unwrap();
    for text in shown {
        writeln!(log, "{}", json!({"id": 9000, "type": "tool_result", "text": text})).unwrap();
    }

    // HEAD answers without exporting, and another site cannot start one.
    let (status, head, body) = call_raw(p, "HEAD", "/api/export", &[cookie.as_str()], b"");
    assert!(status == 200 && body.is_empty() && head.to_lowercase().contains("application/gzip"), "{head}");
    for site in ["cross-site", "same-site"] {
        let r = call(p, "GET", "/api/export", &[cookie.as_str(), &format!("Sec-Fetch-Site: {site}")], b"");
        assert_eq!(r.status, 403, "{site}: {}", r.body);
    }

    let (status, head, body) =
        call_raw(p, "GET", "/api/export", &[cookie.as_str(), "Sec-Fetch-Site: same-origin"], b"");
    assert_eq!(status, 200, "{head}");
    let head = head.to_lowercase();
    assert!(head.contains("content-type: application/gzip"), "{head}");
    assert!(head.contains("attachment; filename=\"seimei-export-"), "{head}");
    let body = if head.contains("transfer-encoding: chunked") { unchunk(&body) } else { body };
    let mut text = String::new();
    flate2::read::GzDecoder::new(&body[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    assert_eq!(lines[0]["export"], "seimei", "the header comes first");
    for secret in [TOKEN, PATH_KEY, PG, CAMEL, DB_PW, KEY_LINE] {
        assert!(!text.contains(secret), "{secret} is hidden: {text}");
    }
    let said = lines.iter().find(|l| l["file"] == "events.jsonl" && l["line"]["type"] == "user").expect("the message");
    assert_eq!(said["line"]["text"], "the scout token is [hidden], and [hidden] [hidden] [hidden] [hidden]");
    assert!(lines.iter().any(|l| l["file"] == "notes.md" && l["text"] == "buy oat milk\n"), "{text}");
    assert!(!lines.iter().any(|l| l["file"] == "style.md"), "a denied path stays out: {text}");
    assert!(!lines.iter().any(|l| l["file"] == "auth.json"), "{text}");

    let events = std::fs::read_to_string(state.join("events.jsonl")).unwrap();
    let notes = events.lines().filter(|l| l.contains("Your data was exported from a browser.")).count();
    assert_eq!(notes, 1, "the chat notes the export, and not the HEAD or the refused ones: {events}");
    assert_eq!(call(p, "GET", "/api/export", &[], b"").status, 401);

    // A config that does not parse: no export, and the reply does not quote the line.
    std::fs::write(srv.home.join("cfg/seimei/config.toml"), "[voice\nkey = \"sk-quoted-secret\"\n").unwrap();
    let r = call(p, "GET", "/api/export", &[cookie.as_str()], b"");
    assert_eq!(r.status, 500, "{}", r.body);
    assert!(r.body.contains("config.toml does not parse") && !r.body.contains("sk-quoted"), "{}", r.body);
}
