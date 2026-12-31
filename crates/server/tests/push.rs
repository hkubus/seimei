//! Push against local fakes of Google's token and send endpoints, of APNs and of a UnifiedPush server: the rules (who gets what, when), FCM's JWT and messages, APNs requests, and Web Push sends a phone can read.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Version};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::rsa::Rsa;
use seimei_core::auth::Auth;
use seimei_core::events::EventLog;
use seimei_core::push::{Apns, Data, Fcm, Ntfy, NtfyConfig, Push, WebPush};
use seimei_core::util::{b64url, b64url_decode, now};
use serde_json::{Value, json};

#[derive(Default)]
struct Fake {
    tokens: Mutex<Vec<String>>,
    sent: Mutex<Vec<(String, Value)>>,
    gone: Mutex<HashSet<String>>,
    up: Mutex<Vec<(String, HeaderMap, Bytes)>>,
    apns: Mutex<Vec<(String, Version, HeaderMap, Bytes)>>,
    /// An iPhone's token -> the status and reason APNs answers it with instead of 200.
    apns_answers: Mutex<HashMap<String, (u16, &'static str)>>,
    ntfy: Mutex<Vec<(String, HeaderMap, String)>>,
    ntfy_status: Mutex<u16>,
}

async fn token(State(f): State<Arc<Fake>>, body: String) -> axum::Json<Value> {
    f.tokens.lock().unwrap().push(body);
    axum::Json(json!({"access_token": "at-1", "expires_in": 3600}))
}

async fn send(State(f): State<Arc<Fake>>, headers: HeaderMap, body: axum::Json<Value>) -> StatusCode {
    let t = body["message"]["token"].as_str().unwrap_or("").to_string();
    let auth = headers["authorization"].to_str().unwrap().to_string();
    f.sent.lock().unwrap().push((auth, body.0));
    if f.gone.lock().unwrap().contains(&t) { StatusCode::NOT_FOUND } else { StatusCode::OK }
}

async fn up(State(f): State<Arc<Fake>>, Path(which): Path<String>, headers: HeaderMap, body: Bytes) -> StatusCode {
    f.up.lock().unwrap().push((which.clone(), headers, body));
    if which == "old" { StatusCode::GONE } else { StatusCode::CREATED }
}

async fn apns(
    State(f): State<Arc<Fake>>,
    Path((base, token)): Path<(String, String)>,
    version: Version,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    f.apns.lock().unwrap().push((format!("/apns/{base}/3/device/{token}"), version, headers, body));
    match f.apns_answers.lock().unwrap().get(&token) {
        Some((status, reason)) => {
            (StatusCode::from_u16(*status).unwrap(), axum::Json(json!({"reason": reason}))).into_response()
        }
        None => StatusCode::OK.into_response(),
    }
}

async fn ntfy_route(
    State(f): State<Arc<Fake>>,
    Path(topic): Path<String>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    f.ntfy.lock().unwrap().push((topic, headers, body));
    let code = *f.ntfy_status.lock().unwrap();
    StatusCode::from_u16(if code == 0 { 200 } else { code }).unwrap()
}

async fn fake() -> (Arc<Fake>, SocketAddr) {
    let f = Arc::new(Fake::default());
    let app = Router::new()
        .route("/token", post(token))
        .route("/v1/projects/qa/messages:send", post(send))
        .route("/up/{which}", post(up))
        .route("/apns/{base}/3/device/{token}", post(apns))
        .route("/ntfy/{topic}", post(ntfy_route))
        .with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (f, addr)
}

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("seimei-pushtest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A throwaway service account pointing at the fake.
fn service_account(d: &std::path::Path, addr: SocketAddr) -> (std::path::PathBuf, PKey<openssl::pkey::Private>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let pem = String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let p = d.join("service-account.json");
    let sa = json!({"client_email": "qa@seimei.iam", "token_uri": format!("http://{addr}/token"), "project_id": "qa",
                    "private_key": pem});
    std::fs::write(&p, sa.to_string()).unwrap();
    (p, key)
}

fn p256() -> openssl::ec::EcGroup {
    openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap()
}

/// A paired phone's id.
fn pair(auth: &Auth, name: &str) -> String {
    let public = b64url(
        &PKey::from_ec_key(openssl::ec::EcKey::generate(&p256()).unwrap()).unwrap().public_key_to_der().unwrap(),
    );
    let (code, _) = auth.pair_code();
    auth.claim(&code, name, &public).unwrap()
}

/// Two phones with Firebase tokens: (A's id, B's id).
fn phones(auth: &Auth) -> (String, String) {
    let mut ids = vec![];
    for tok in ["tokA", "tokB"] {
        let dev = pair(auth, tok);
        auth.set_push(&dev, Some(json!(tok)));
        ids.push(dev);
    }
    (ids[0].clone(), ids[1].clone())
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

/// (token, data) of what went out since the last call.
fn took(f: &Fake) -> Vec<(String, Value)> {
    std::mem::take(&mut *f.sent.lock().unwrap())
        .into_iter()
        .map(|(_, m)| (m["message"]["token"].as_str().unwrap().to_string(), m["message"]["data"].clone()))
        .collect()
}

fn toks(out: &[(String, Value)]) -> Vec<&str> {
    let mut t: Vec<&str> = out.iter().map(|(t, _)| t.as_str()).collect();
    t.sort();
    t
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_who_gets_what_when() {
    let (f, addr) = fake().await;
    let d = dir("rules");
    let (sa, _) = service_account(&d, addr);
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::new(&d, "http://localhost:8417"));
    let (a, _b) = phones(&auth);
    let mut fcm = Fcm::new(sa);
    fcm.base = format!("http://{addr}");
    let p = Push::new(
        events.clone(),
        Some(auth.clone()),
        fcm,
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
    );
    tokio::spawn(p.clone().run());
    settle().await;

    // Phone A has the app open, B does not.
    let open_a = p.opened(Some(&a), Box::new(|| true));
    settle().await;
    let _ = events
        .add(json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "command", "target": "run a command",
                      "detail": "claude stop x"}));
    settle().await;
    let out = took(&f);
    assert_eq!(toks(&out), ["tokB"], "approval goes to closed phones only");
    assert_eq!((&out[0].1["alert"], &out[0].1["kind"]), (&json!("1"), &json!("approval")));
    // Up to 40 characters stays intact in the title; longer targets truncate cleanly with an ellipsis.
    assert_eq!(
        (&out[0].1["title"], &out[0].1["body"]),
        (&json!("meimei wants to run a command"), &json!("claude stop x"))
    );
    assert_eq!(
        (&out[0].1["tag"], &out[0].1["aid"]),
        (&json!("approval:a1"), &json!("a1")),
        "one notification per card"
    );
    assert!(out.iter().all(|(_, x)| x.as_object().unwrap().values().all(Value::is_string)), "all values are strings");
    let _ = events.add(json!({"type": "approval", "aid": "a2", "who": "lapdog", "action": "edit",
                      "target": "edit ~/Development/Projects/seimei/web/chat.js", "detail": "a diff"}));
    settle().await;
    let out = took(&f);
    assert_eq!(out.len(), 1, "a second card adds its own, the first stays");
    let n = &out[0].1;
    assert_eq!((&n["tag"], &n["group"], &n["alert"]), (&json!("approval:a2"), &json!("approvals"), &json!("1")));
    // A title past 40 characters truncates cleanly; the full target leads the body.
    assert_eq!(n["title"], "lapdog wants to edit ~/Development/Proj…");
    assert_eq!(n["body"], "edit ~/Development/Projects/seimei/web/chat.js\na diff");
    let _ = events.add(json!({"type": "approval", "aid": "a3", "who": "seimei", "action": "desktop",
                      "target": "read your clipboard", "detail": "the copied text"}));
    settle().await;
    let out = took(&f);
    assert_eq!(
        (&out[0].1["title"], &out[0].1["body"]),
        (&json!("meimei wants to read your clipboard"), &json!("the copied text")),
        "the title keeps the whole target when within 40 characters"
    );
    let _ = events.add(json!({"type": "approval_done", "aid": "a3", "outcome": "denied"}));
    settle().await;
    took(&f);
    let _ = events.add(json!({"type": "approval_done", "aid": "a1", "outcome": "approved"}));
    settle().await;
    let out = took(&f);
    assert_eq!(out.len(), 1);
    assert_eq!(
        (&out[0].1["tag"], &out[0].1["cancel"]),
        (&json!("approval:a1"), &json!("1")),
        "a settled card withdraws only its own"
    );
    let _ = events.add(json!({"type": "approval_done", "aid": "a2", "outcome": "denied"}));
    settle().await;
    let out = took(&f);
    assert_eq!(out.len(), 1);
    assert_eq!(
        (out[0].0.as_str(), &out[0].1["tag"], &out[0].1["cancel"]),
        ("tokB", &json!("approval:a2"), &json!("1")),
        "none left withdraws"
    );

    // Finished turns never push on their own.
    p.closed(Some(&a), open_a);
    let _ = events.add(json!({"type": "user", "text": "hi"}));
    let reply = events.add(json!({"type": "assistant", "text": "done: the build is green"})).unwrap();
    settle().await;
    assert!(took(&f).is_empty(), "a finished turn pushes nothing");

    for (level, chan) in [("silent", "quiet"), ("normal", "ping"), ("urgent", "urgent")] {
        let n = p.ping(&format!("t-{level}"), "b", level, None, false);
        settle().await;
        let out = took(&f);
        assert_eq!(n, 2);
        assert!(out.iter().all(|(_, x)| x["kind"] == chan && x["alert"] == if level == "silent" { "0" } else { "1" }));
    }
    p.ping("build", "step 1", "normal", Some("build"), false);
    settle().await;
    p.ping("build", "step 2", "normal", Some("build"), false);
    settle().await;
    let out = took(&f);
    assert!(out.iter().all(|(_, x)| x["tag"] == "k:build"), "keyed pings share a tag");
    let a_alerts: Vec<&Value> = out.iter().filter(|(t, _)| t == "tokA").map(|(_, x)| &x["alert"]).collect();
    assert_eq!(a_alerts, [&json!("1"), &json!("0")]);
    assert!(out.last().unwrap().1["body"].as_str().unwrap().contains("(2 pings)"));

    // Reply ready: skips only a phone showing the chat.
    let open_a = p.opened(Some(&a), Box::new(|| true));
    p.shows(Some(&a), "agents");
    let n = p.ping("seimei replied", "the build is green", "normal", None, true);
    settle().await;
    let out = took(&f);
    assert_eq!((toks(&out), n), (vec!["tokA", "tokB"], 2), "reply ready reaches an open phone off the chat");
    assert_eq!((&out[0].1["event"], &out[0].1["tag"]), (&json!(reply["id"].to_string()), &json!("reply")));
    p.shows(Some(&a), "chat");
    p.ping("seimei replied", "x", "normal", None, true);
    settle().await;
    assert_eq!(toks(&took(&f)), ["tokB"], "but not one showing the chat");
    p.ping("plain", "x", "normal", None, false);
    settle().await;
    assert_eq!(toks(&took(&f)), ["tokB"], "plain pings skip an open app");
    let pres: Vec<(Value, Value)> = p.presence().iter().map(|r| (r["open"].clone(), r["view"].clone())).collect();
    assert_eq!(pres, [(json!(true), json!("chat")), (json!(false), json!("chat"))]);
    p.closed(Some(&a), open_a);

    // Bundled while away, reset when the app opens.
    let id = p.opened(Some(&a), Box::new(|| true));
    p.closed(Some(&a), id);
    p.ping("apk is up", "0.4 on the page", "normal", None, false);
    settle().await;
    took(&f);
    p.ping("render done", "", "normal", None, false);
    settle().await;
    let out = took(&f);
    assert_eq!(
        (&out[0].1["title"], &out[0].1["body"]),
        (&json!("2 from meimei"), &json!("apk is up: 0.4 on the page\nrender done"))
    );
    let id = p.opened(Some(&a), Box::new(|| true));
    p.closed(Some(&a), id);
    p.ping("run finished", "x", "normal", None, false);
    settle().await;
    assert_eq!(took(&f)[0].1["title"], "run finished", "opening the app resets the bundle");

    // A stream that went away counts as closed at once.
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let al = alive.clone();
    p.opened(Some(&a), Box::new(move || al.load(std::sync::atomic::Ordering::SeqCst)));
    alive.store(false, std::sync::atomic::Ordering::SeqCst);
    f.gone.lock().unwrap().insert("tokB".into());
    p.ping("seimei: urgent", "disk is full", "urgent", None, false);
    settle().await;
    assert_eq!(toks(&took(&f)), ["tokA", "tokB"], "urgent to all closed phones");
    assert_eq!(auth.push_devices().len(), 1, "dead token dropped");
    p.opened(Some(&a), Box::new(|| true));
    p.ping("seimei: urgent", "again", "urgent", None, false);
    settle().await;
    assert!(took(&f).is_empty(), "nothing while the app is open");
    assert_eq!(f.tokens.lock().unwrap().len(), 1, "one access token for every send");

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test]
async fn fcm_signs_its_token_request_and_sends_data_messages() {
    let (f, addr) = fake().await;
    let d = dir("fcm");
    let (sa, key) = service_account(&d, addr);
    let mut fcm = Fcm::new(sa);
    fcm.base = format!("http://{addr}");
    let mut data = serde_json::Map::new();
    data.insert("kind".into(), json!("ping"));
    data.insert("tag".into(), json!("t1"));
    assert_eq!(fcm.send("tok1", &data, 600).await, "ok");
    assert_eq!(fcm.send("tok2", &data, 60).await, "ok");
    let form = f.tokens.lock().unwrap().clone();
    assert_eq!(form.len(), 1, "the access token is reused");
    let assertion = form[0].split('&').find_map(|kv| kv.strip_prefix("assertion=")).unwrap();
    assert!(form[0].contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer"));
    let parts: Vec<&str> = assertion.split('.').collect();
    let claims: Value = serde_json::from_slice(&b64url_decode(parts[1]).unwrap()).unwrap();
    assert_eq!(
        (claims["iss"].as_str(), claims["scope"].as_str()),
        (Some("qa@seimei.iam"), Some("https://www.googleapis.com/auth/firebase.messaging"))
    );
    assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 3600);
    let mut v = openssl::sign::Verifier::new(MessageDigest::sha256(), &key).unwrap();
    assert!(
        v.verify_oneshot(&b64url_decode(parts[2]).unwrap(), format!("{}.{}", parts[0], parts[1]).as_bytes()).unwrap()
    );
    let sent = f.sent.lock().unwrap().clone();
    assert_eq!(sent[0].0, "Bearer at-1");
    let m = &sent[0].1["message"];
    assert_eq!((m["token"].as_str(), &m["data"]), (Some("tok1"), &json!({"kind": "ping", "tag": "t1"})));
    assert_eq!(m["android"], json!({"priority": "high", "ttl": "600s", "collapse_key": "t1"}));
    f.gone.lock().unwrap().insert("tok3".into());
    assert_eq!(fcm.send("tok3", &data, 60).await, "gone");
    assert!(!Fcm::new(d.join("missing.json")).ready());
    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test]
async fn web_push_sends_what_the_phone_can_read() {
    let (f, addr) = fake().await;
    let d = dir("webpush");
    let wp = WebPush::new(d.join("vapid.pem"), "https://seimei.example").allow_loopback();
    let group = openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap();
    let phone = openssl::ec::EcKey::generate(&group).unwrap();
    let secret = b"0123456789abcdef";
    let sub = json!({"up": format!("http://localhost:{}/up/ok", addr.port()), "p256dh": b64url(&seimei_core::push::point(&phone)),
                     "auth": b64url(secret)});
    let mut data = serde_json::Map::new();
    for (k, v) in [("kind", "approval"), ("tag", "approval"), ("title", "seimei wants to x"), ("alert", "1")] {
        data.insert(k.into(), json!(v));
    }
    assert_eq!(wp.send(&sub, &data, 600).await, "ok");
    let (_, headers, body) = f.up.lock().unwrap()[0].clone();
    let h = |k: &str| headers[k].to_str().unwrap().to_string();
    assert_eq!((h("content-encoding"), h("ttl"), h("urgency")), ("aes128gcm".into(), "600".into(), "high".into()));
    let topic = h("topic");
    assert!(
        !topic.is_empty()
            && topic.len() <= 32
            && topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    let vapid = h("authorization");
    let (t, k) = vapid.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
    assert_eq!(k, wp.public());
    let claims: Value = serde_json::from_slice(&b64url_decode(t.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(
        (claims["aud"].as_str().unwrap(), claims["sub"].as_str().unwrap()),
        (format!("http://localhost:{}", addr.port()).as_str(), "https://seimei.example")
    );
    // The phone's side: the body decrypts to the same message.
    let plain = decrypt(&body, &phone, secret);
    assert_eq!(serde_json::from_slice::<Value>(&plain).unwrap(), Value::Object(data.clone()));
    let old =
        json!({"up": format!("http://localhost:{}/up/old", addr.port()), "p256dh": sub["p256dh"], "auth": sub["auth"]});
    assert_eq!(wp.send(&old, &data, 60).await, "gone");
    std::fs::remove_dir_all(&d).unwrap();
}

fn decrypt(body: &[u8], ua: &openssl::ec::EcKey<openssl::pkey::Private>, auth: &[u8]) -> Vec<u8> {
    use openssl::bn::BigNumContext;
    use openssl::ec::{EcGroup, EcKey, EcPoint};
    let group = EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap();
    let (salt, rest) = body.split_at(16);
    let idlen = rest[4] as usize;
    let as_public = &rest[5..5 + idlen];
    let sealed = &rest[5 + idlen..];
    let mut ctx = BigNumContext::new().unwrap();
    let peer = EcKey::from_public_key(&group, &EcPoint::from_bytes(&group, as_public, &mut ctx).unwrap()).unwrap();
    let mine = PKey::from_ec_key(ua.clone()).unwrap();
    let peer = PKey::from_ec_key(peer).unwrap();
    let mut der = openssl::derive::Deriver::new(&mine).unwrap();
    der.set_peer(&peer).unwrap();
    let ecdh = der.derive_to_vec().unwrap();
    let hk = |salt: &[u8], ikm: &[u8], info: &[u8], n: usize| {
        let mut c = openssl::pkey_ctx::PkeyCtx::new_id(openssl::pkey::Id::HKDF).unwrap();
        c.derive_init().unwrap();
        c.set_hkdf_md(openssl::md::Md::sha256()).unwrap();
        c.set_hkdf_salt(salt).unwrap();
        c.set_hkdf_key(ikm).unwrap();
        c.add_hkdf_info(info).unwrap();
        let mut out = vec![0; n];
        c.derive(Some(&mut out)).unwrap();
        out
    };
    let ikm = hk(auth, &ecdh, &[&b"WebPush: info\0"[..], &seimei_core::push::point(ua), as_public].concat(), 32);
    let cek = hk(salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
    let nonce = hk(salt, &ikm, b"Content-Encoding: nonce\0", 12);
    let (ct, tag) = sealed.split_at(sealed.len() - 16);
    let plain =
        openssl::symm::decrypt_aead(openssl::symm::Cipher::aes_128_gcm(), &cek, Some(&nonce), &[], ct, tag).unwrap();
    plain[..plain.len() - 1].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_gets_pushes_while_its_page_is_away() {
    let (f, addr) = fake().await;
    let d = dir("browser");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::new(&d, "http://localhost:8417"));
    let token = auth.new_session("password", "Firefox", None);
    let mut headers = HeaderMap::new();
    headers.insert("cookie", format!("{}={token}", auth.cookie).parse().unwrap());
    let b = auth.browser_of(&headers).unwrap();
    assert!(b.starts_with("b:"));
    let group = openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap();
    let ua = openssl::ec::EcKey::generate(&group).unwrap();
    let up = |which: &str| {
        json!({"up": format!("http://localhost:{}/up/{which}", addr.port()), "p256dh": b64url(&seimei_core::push::point(&ua)),
               "auth": b64url(b"0123456789abcdef")})
    };
    auth.set_browser_push(&b, Some(up("ok")));
    let p = Push::new(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x").allow_loopback(),
        Apns::new(d.join("apns")),
    );
    tokio::spawn(p.clone().run());
    settle().await;
    let card = |aid: &str| {
        json!({"type": "approval", "aid": aid, "who": "seimei", "action": "command",
                                  "target": "run a command", "detail": "ls"})
    };

    // On screen: nothing. Hidden: it is away and gets the card.
    let open = p.opened(Some(&b), Box::new(|| true));
    let _ = events.add(card("a1"));
    settle().await;
    assert!(f.up.lock().unwrap().is_empty(), "the page on screen gets no push");
    p.shows(Some(&b), "hidden");
    let _ = events.add(card("a2"));
    settle().await;
    let sent = std::mem::take(&mut *f.up.lock().unwrap());
    assert_eq!(sent.len(), 1, "a hidden page is away");
    let plain: Value = serde_json::from_slice(&decrypt(&sent[0].2, &ua, b"0123456789abcdef")).unwrap();
    assert_eq!(plain["tag"], "approval:a2");

    // A settled card takes its notification back on phones, never on a browser (it would show an empty one).
    p.closed(Some(&b), open);
    let _ = events.add(json!({"type": "approval_done", "aid": "a2", "decision": "allow"}));
    settle().await;
    assert!(f.up.lock().unwrap().is_empty(), "no take-back to a browser");

    // A push service that dropped the subscription ends it.
    auth.set_browser_push(&b, Some(up("old")));
    p.test(&b);
    settle().await;
    assert!(auth.push_devices().is_empty(), "the gone subscription is dropped");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Apple's key files for a made-up team in d/apns, and the key to check its JWTs with.
fn apns_keys(d: &std::path::Path) -> openssl::ec::EcKey<openssl::pkey::Private> {
    let key = openssl::ec::EcKey::generate(&p256()).unwrap();
    std::fs::create_dir_all(d.join("apns")).unwrap();
    std::fs::write(d.join("apns/key.p8"), PKey::from_ec_key(key.clone()).unwrap().private_key_to_pem_pkcs8().unwrap())
        .unwrap();
    let conf = json!({"team_id": "TEAM123456", "key_id": "KEY1234567", "topic": "com.example.seimei"});
    std::fs::write(d.join("apns/apns.json"), conf.to_string()).unwrap();
    key
}

/// An APNs sender whose production and sandbox endpoints are the fake.
fn apns_at(d: &std::path::Path, addr: SocketAddr) -> Apns {
    let mut a = Apns::new(d.join("apns"));
    a.base = format!("http://{addr}/apns/prod");
    a.sandbox = format!("http://{addr}/apns/sandbox");
    a
}

fn msg(v: Value) -> Data {
    let Value::Object(m) = v else { unreachable!() };
    m
}

/// (path, the headers asked for, body) of the one request APNs got since the last call.
fn took_apns(f: &Fake, keys: &[&str]) -> (String, Vec<String>, Value) {
    let mut got = std::mem::take(&mut *f.apns.lock().unwrap());
    assert_eq!(got.len(), 1);
    let (path, version, headers, body) = got.remove(0);
    assert_eq!(version, Version::HTTP_2, "APNs speaks only HTTP/2");
    assert!(body.len() <= 4096);
    let h = keys.iter().map(|k| headers[*k].to_str().unwrap().to_string()).collect();
    (path, h, serde_json::from_slice(&body).unwrap())
}

const HEADERS: [&str; 4] = ["apns-push-type", "apns-priority", "apns-collapse-id", "apns-topic"];

#[tokio::test]
async fn apns_sends_what_ios_shows() {
    let (f, addr) = fake().await;
    let d = dir("apns");
    let key = apns_keys(&d);
    let a = apns_at(&d, addr);
    let phone = json!({"apns": "ab01", "sandbox": false});
    let with_aps = |m: &Data, aps: Value| {
        let mut m = m.clone();
        m.insert("aps".into(), aps);
        Value::Object(m)
    };

    // A card: Allow and Deny on it, and it breaks through a Focus.
    let card = msg(json!({"kind": "approval", "tag": "approval:a1", "group": "approvals", "alert": "1", "tab": "chat",
                          "title": "seimei wants to run", "body": "ls", "aid": "a1", "perm": "1"}));
    assert_eq!(a.send(&phone, &card, 600).await, "ok");
    let t = now();
    let (path, h, body) = took_apns(&f, &[&HEADERS[..], &["apns-expiration", "authorization"]].concat());
    assert_eq!(path, "/apns/prod/3/device/ab01");
    assert_eq!(h[..4], ["alert", "10", "approval:a1", "com.example.seimei"]);
    assert!((h[4].parse::<f64>().unwrap() - (t + 600.0)).abs() < 5.0, "expires with the ttl: {}", h[4]);
    let aps = json!({"alert": {"title": "seimei wants to run", "body": "ls"}, "thread-id": "approvals",
                     "category": "approval", "sound": "default", "interruption-level": "time-sensitive"});
    assert_eq!(body, with_aps(&card, aps));
    let jwt = h[5].strip_prefix("bearer ").unwrap().to_string();

    // A reply, to a development build: the sandbox, and Reply on it.
    let reply = msg(json!({"kind": "ping", "tag": "reply", "title": "seimei replied", "body": "the build is green",
                           "alert": "1", "event": "42", "tab": "chat"}));
    assert_eq!(a.send(&json!({"apns": "ab02", "sandbox": true}), &reply, 3600).await, "ok");
    let (path, h, body) = took_apns(&f, &[&HEADERS[..], &["authorization"]].concat());
    assert_eq!(path, "/apns/sandbox/3/device/ab02");
    assert_eq!(h[..4], ["alert", "10", "reply", "com.example.seimei"]);
    let aps = json!({"alert": {"title": "seimei replied", "body": "the build is green"}, "thread-id": "ping",
                     "category": "reply", "sound": "default", "interruption-level": "active"});
    assert_eq!(body, with_aps(&reply, aps));
    assert_eq!(h[4], format!("bearer {jwt}"), "one JWT for every send");

    // A quiet ping: no sound, no buzz, low priority.
    let quiet =
        msg(json!({"kind": "quiet", "tag": "quiet", "title": "backup done", "body": "", "alert": "0", "tab": "chat"}));
    assert_eq!(a.send(&phone, &quiet, 3600).await, "ok");
    let (_, h, body) = took_apns(&f, &HEADERS);
    assert_eq!(h[..3], ["alert", "5", "quiet"]);
    let aps =
        json!({"alert": {"title": "backup done", "body": ""}, "thread-id": "quiet", "interruption-level": "passive"});
    assert_eq!(body, with_aps(&quiet, aps));

    // A take-back shows nothing: it wakes the app to remove the card's notification.
    let back = msg(json!({"kind": "approval", "tag": "approval:a1", "cancel": "1"}));
    assert_eq!(a.send(&phone, &back, 3600).await, "ok");
    let (_, h, body) = took_apns(&f, &HEADERS);
    assert_eq!(h[..3], ["background", "5", "approval:a1"]);
    assert_eq!(body, json!({"aps": {"content-available": 1}, "kind": "approval", "tag": "approval:a1", "cancel": "1"}));

    // A collapse id holds 64 bytes: a longer tag, or one that is not plain ASCII, goes as its hash.
    for tag in [format!("k:{}", "x".repeat(70)), "k:nightly build".into(), "k:ビルド".into()] {
        let ping = msg(json!({"kind": "ping", "tag": tag, "title": "t", "body": "b", "alert": "1"}));
        assert_eq!(a.send(&phone, &ping, 60).await, "ok");
        let (_, h, _) = took_apns(&f, &HEADERS);
        let hash: String = b64url(&openssl::sha::sha256(tag.as_bytes())).chars().take(32).collect();
        assert_eq!(h[2], hash, "{tag}");
    }

    // A long body in a wide script is cut to fit the 4096 bytes, the same in both places.
    let long = msg(json!({"kind": "ping", "tag": "ping", "title": "t", "body": "😀".repeat(900), "alert": "1"}));
    assert_eq!(a.send(&phone, &long, 60).await, "ok");
    let (_, _, body) = took_apns(&f, &[]);
    assert!(body["body"].as_str().unwrap().ends_with('…'));
    assert_eq!(body["aps"]["alert"]["body"], body["body"]);

    // The JWT is Apple's provider token, signed with the .p8 key.
    let parts: Vec<&str> = jwt.split('.').collect();
    let part = |i: usize| serde_json::from_slice::<Value>(&b64url_decode(parts[i]).unwrap()).unwrap();
    assert_eq!(part(0), json!({"alg": "ES256", "kid": "KEY1234567"}));
    assert_eq!(part(1)["iss"], "TEAM123456");
    assert!((part(1)["iat"].as_f64().unwrap() - t).abs() < 60.0);
    let sig = b64url_decode(parts[2]).unwrap();
    let sig = openssl::ecdsa::EcdsaSig::from_private_components(
        openssl::bn::BigNum::from_slice(&sig[..32]).unwrap(),
        openssl::bn::BigNum::from_slice(&sig[32..]).unwrap(),
    )
    .unwrap();
    assert!(sig.verify(&openssl::sha::sha256(format!("{}.{}", parts[0], parts[1]).as_bytes()), &key).unwrap());
    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn apns_drops_only_tokens_apple_no_longer_takes() {
    let (f, addr) = fake().await;
    let d = dir("apns-gone");
    apns_keys(&d);
    let a = apns_at(&d, addr);
    let ping = msg(json!({"kind": "ping", "tag": "ping", "title": "t", "body": "b", "alert": "1"}));
    let answers = [
        (410, "Unregistered", "gone"),
        (400, "BadDeviceToken", "gone"),
        (400, "Unregistered", "gone"),
        (400, "DeviceTokenNotForTopic", "gone"),
        (400, "BadCollapseId", "error"),
        (403, "ExpiredProviderToken", "error"),
        (429, "TooManyRequests", "error"),
        (500, "InternalServerError", "error"),
    ];
    for (i, (status, reason, out)) in answers.into_iter().enumerate() {
        let token = format!("cd{i:02}");
        f.apns_answers.lock().unwrap().insert(token.clone(), (status, reason));
        assert_eq!(a.send(&json!({"apns": token, "sandbox": false}), &ping, 60).await, out, "{status} {reason}");
    }
    f.apns.lock().unwrap().clear();
    assert!(a.ready());
    std::fs::remove_file(d.join("apns/apns.json")).unwrap();
    assert!(!a.ready(), "both files are needed");
    apns_keys(&d);

    // Through Push: an iPhone gets the card and its take-back, and a token Apple dropped ends the registration.
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::new(&d, "http://localhost:8417"));
    let iphone = pair(&auth, "iPhone");
    auth.set_push(&iphone, Some(json!({"apns": "ef01", "sandbox": false})));
    let p = Push::new(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        apns_at(&d, addr),
    );
    assert!(p.can_send(&json!({"apns": "ef01"})));
    tokio::spawn(p.clone().run());
    settle().await;
    let _ = events
        .add(json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "command", "target": "run a command",
                      "detail": "ls"}));
    settle().await;
    let (path, h, body) = took_apns(&f, &HEADERS);
    assert_eq!((path.as_str(), h[0].as_str()), ("/apns/prod/3/device/ef01", "alert"));
    assert_eq!((&body["aid"], &body["aps"]["category"]), (&json!("a1"), &json!("approval")));
    f.apns_answers.lock().unwrap().insert("ef01".into(), (410, "Unregistered"));
    let _ = events.add(json!({"type": "approval_done", "aid": "a1", "outcome": "approved"}));
    settle().await;
    let (_, h, _) = took_apns(&f, &HEADERS);
    assert_eq!(h[..2], ["background", "5"]);
    assert!(auth.push_devices().is_empty(), "the dropped token is dropped here too");
    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_pings_and_unfocused_desktop_windows_deliver_notifications() {
    let d = dir("desktop-focus");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::new(&d, "http://localhost:8417"));
    let desk = pair(&auth, "workstation");
    auth.set_push(&desk, Some(json!({"ws": seimei_core::push::secret_hash("s3cr3t")})));
    let p = Push::new(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
    );
    tokio::spawn(p.clone().run());
    settle().await;
    let (_ws_id, mut ws_rx) = p.stream.connect(&desk);
    let mut sse = events.subscribe_client();

    // Desktop is open and focused on chat: reply and approval pushes wait, but watch_ping still delivers and flashes.
    let _open = p.opened(Some(&desk), Box::new(|| true));
    assert!(p.is_open(&desk));
    assert_eq!(p.ping("seimei replied", "in chat", "normal", None, true), 0);
    let _ = events.add(json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "ls"}));
    settle().await;
    assert!(ws_rx.try_recv().is_err(), "focused desktop suppresses chat reply and approval pushes");

    let n = p.watch_ping("Build done", "all green", "normal", None, false);
    assert_eq!(n, 1, "watch_ping reaches open desktop");
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!((&frame["title"], &frame["body"]), (&json!("Build done"), &json!("all green")));
    let mut saw_notify = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), sse.recv()).await {
        if ev["type"] == "notify" {
            assert_eq!(
                (&ev["title"], &ev["body"], &ev["level"]),
                (&json!("Build done"), &json!("all green"), &json!("normal"))
            );
            saw_notify = true;
            break;
        }
    }
    assert!(saw_notify, "watch_ping emits an in-app notify flash event");

    // Unfocused desktop window (e.g. another monitor or workspace) counts as away, so approvals and replies deliver.
    p.set_focused(Some(&desk), false);
    assert!(!p.is_open(&desk));
    assert_eq!(p.presence()[0]["open"], json!(false));
    assert!(p.presence()[0]["left"].is_f64(), "unfocus records when the user left");

    let _ = events.add(json!({"type": "approval", "aid": "a2", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "cargo test"}));
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!(frame["tag"], "approval:a2");

    assert_eq!(p.ping("seimei replied", "ready", "normal", None, true), 1);
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!((&frame["tag"], &frame["body"]), (&json!("reply"), &json!("ready")));

    // Refocusing restores open state on the previous view and suppresses chat replies again.
    p.set_focused(Some(&desk), true);
    assert!(p.is_open(&desk));
    assert_eq!(p.ping("seimei replied", "back on chat", "normal", None, true), 0);
    settle().await;
    assert!(ws_rx.try_recv().is_err());

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_brand_flows_into_push_titles_bundles_and_approvals() {
    let d = dir("custom-brand");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::with_brand(&d, "http://localhost:8417", "kuro"));
    let phone = pair(&auth, "pixel");
    auth.set_push(&phone, Some(json!({"ws": seimei_core::push::secret_hash("s3cr3t")})));
    let p = Push::with_brand(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
        "kuro",
    );
    tokio::spawn(p.clone().run());
    settle().await;
    let (_ws_id, mut ws_rx) = p.stream.connect(&phone);

    // Test push uses the configured brand.
    p.test(&phone);
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!((&frame["title"], &frame["body"]), (&json!("kuro"), &json!("Notifications work.")));

    // Empty ping title falls back to the configured brand; a second ping bundles under "<n> from <brand>".
    assert_eq!(p.ping("", "first", "normal", None, false), 1);
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!((&frame["title"], &frame["body"]), (&json!("kuro"), &json!("first")));

    assert_eq!(p.ping("build", "green", "normal", None, false), 1);
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!(frame["title"], "2 from kuro");

    // Approval from internal speaker "seimei" displays the configured brand.
    let _ = events.add(json!({"type": "approval", "aid": "a9", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "ls"}));
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!((&frame["title"], &frame["body"]), (&json!("kuro wants to run a command"), &json!("ls")));
    std::fs::remove_dir_all(&d).unwrap();
}

fn took_ntfy(f: &Fake) -> Vec<(String, HeaderMap, String)> {
    std::mem::take(&mut *f.ntfy.lock().unwrap())
}

#[tokio::test]
async fn ntfy_sends_headers_auth_and_handles_errors() {
    let (f, addr) = fake().await;
    let d = dir("ntfy-direct");
    let tok_path = d.join("ntfy-token");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file =
            std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tok_path).unwrap();
        file.write_all(b"  tk_live_test_token\n").unwrap();
    }
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: "seimei-alerts".into(),
        token_file: Some(tok_path.clone()),
        click_url: Some("https://seimei.example".into()),
        enabled: true,
    });
    assert!(ntfy.ready());

    // Approval card -> priority 4, approval tags, Bearer auth, Click URL.
    let card = msg(json!({"kind": "approval", "tag": "approval:a1", "aid": "a1", "alert": "1",
                          "title": "kuro wants to run", "body": "cargo test"}));
    assert_eq!(ntfy.send(&card, "kuro").await, "ok");
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    let (topic, headers, body) = &got[0];
    let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    assert_eq!(topic, "seimei-alerts");
    assert_eq!(h("title"), "kuro wants to run");
    assert_eq!(h("priority"), "4");
    assert_eq!(h("tags"), "bell,approval");
    assert_eq!(h("click"), "https://seimei.example");
    assert_eq!(h("authorization"), "Bearer tk_live_test_token");
    assert_eq!(body, "cargo test");

    // Non-ASCII title encodes safely in the Title header; UTF-8 body goes raw.
    let utf8 = msg(json!({"kind": "ping", "alert": "1", "title": "デプロイ完了", "body": "すべて成功"}));
    assert_eq!(ntfy.send(&utf8, "kuro").await, "ok");
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    let title_hdr = got[0].1.get("title").unwrap().to_str().unwrap();
    assert!(title_hdr.starts_with("=?utf-8?B?") && title_hdr.ends_with("?="));
    assert_eq!(got[0].2, "すべて成功");

    // Server error returns "error" without panicking.
    *f.ntfy_status.lock().unwrap() = 503;
    assert_eq!(ntfy.send(&card, "kuro").await, "error");
    took_ntfy(&f);
    *f.ntfy_status.lock().unwrap() = 200;

    // Missing token_file fails closed without sending an unauthenticated request.
    std::fs::remove_file(&tok_path).unwrap();
    assert_eq!(ntfy.send(&card, "kuro").await, "error");
    assert!(took_ntfy(&f).is_empty(), "never send unauthenticated when token_file is unreadable");

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn push_delivers_to_ntfy_with_presence_and_non_blocking_errors() {
    let (f, addr) = fake().await;
    let d = dir("ntfy-push");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::with_brand(&d, "https://seimei.example", "kuro"));
    let phone = pair(&auth, "iphone-no-apns");
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: "ios-topic".into(),
        token_file: None,
        click_url: Some("https://seimei.example".into()),
        enabled: true,
    });
    let p = Push::with_ntfy(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
        ntfy,
        "kuro",
    );
    tokio::spawn(p.clone().run());
    settle().await;

    // With no native push device registered and app closed, ntfy receives approvals, questions, pings and counts as 1.
    let _ = events.add(json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "git status"}));
    settle().await;
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["title"], "kuro wants to run a command");
    assert_eq!(got[0].1["priority"], "4");
    assert_eq!(got[0].1["tags"], "bell,approval");
    assert_eq!(got[0].2, "git status");

    // Settled card cancel does NOT send a noisy notification to ntfy.
    let _ = events.add(json!({"type": "approval_done", "aid": "a1", "outcome": "approved"}));
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "cancel take-backs never go to ntfy");

    // Question card -> priority 4, question tag.
    let _ = events.add(json!({"type": "approval", "aid": "q1", "who": "seimei", "action": "question",
                      "detail": "Deploy to staging?"}));
    settle().await;
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["title"], "kuro asked a question");
    assert_eq!(got[0].1["priority"], "4");
    assert_eq!(got[0].1["tags"], "question,approval");
    assert_eq!(got[0].2, "Deploy to staging?");

    // Notification levels map to ntfy priorities 2 / 3 / 4 and count as 1 target even with no registered phone push.
    for (level, want_prio) in [("silent", "2"), ("normal", "3"), ("urgent", "4")] {
        let n = p.ping(&format!("lvl-{level}"), "hello", level, None, false);
        assert_eq!(n, 1);
        settle().await;
        let got = took_ntfy(&f);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1["priority"], want_prio);
        assert_eq!(got[0].1["title"], format!("kuro: lvl-{level}"));
    }

    // While user has the app open and focused on chat, reply and regular pings skip ntfy, but watch_ping and test still send.
    let open = p.opened(Some(&phone), Box::new(|| true));
    assert_eq!(p.ping("replied", "in chat", "normal", None, true), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "reply ping skips ntfy while viewing chat");

    assert_eq!(p.watch_ping("CI green", "all checks passed", "normal", None, false), 1);
    settle().await;
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["title"], "kuro: CI green");
    assert_eq!(got[0].1["priority"], "3");

    p.test(&phone);
    settle().await;
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["title"], "kuro");
    assert_eq!(got[0].1["tags"], "white_check_mark,test");
    assert_eq!(got[0].2, "Notifications work.");

    // Switching off chat (e.g. agents tab) allows reply pings to reach ntfy.
    p.shows(Some(&phone), "agents");
    assert_eq!(p.ping("replied", "build finished", "normal", None, true), 1);
    settle().await;
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["tags"], "speech_balloon");

    // Device-targeted internal wake (Push::to) never goes to ntfy.
    p.closed(Some(&phone), open);
    p.to(std::slice::from_ref(&phone), json!({"kind": "adb", "tag": "adb", "id": "1"}), 60);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "Push::to never goes to ntfy");

    // An ntfy failure never blocks other push channels (e.g. WS stream).
    let desk = pair(&auth, "workstation");
    auth.set_push(&desk, Some(json!({"ws": seimei_core::push::secret_hash("s3cr3t")})));
    let (_ws_id, mut ws_rx) = p.stream.connect(&desk);
    *f.ntfy_status.lock().unwrap() = 500;
    assert_eq!(p.ping("still works", "ws gets it", "urgent", None, false), 2);
    settle().await;
    let frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!(frame["body"], "ws gets it");
    took_ntfy(&f);

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_notify_suppresses_duplicate_reply_push_and_exact_dups_are_dropped() {
    let (f, addr) = fake().await;
    let d = dir("ntfy-dedup");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::with_brand(&d, "https://seimei.example", "kuro"));
    let _phone = pair(&auth, "iphone-no-apns");
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: "ios-dedup".into(),
        token_file: None,
        click_url: Some("https://seimei.example".into()),
        enabled: true,
    });
    let p = Push::with_ntfy(
        events,
        Some(auth),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
        ntfy,
        "kuro",
    );

    // A project thread calls notify during a user turn, then emits its chat reply: only 1 push goes out.
    p.begin_thread_turn("t1");
    assert_eq!(p.ping_for(Some("t1"), "scout", "item sold", "normal", None, true), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);
    assert_eq!(p.thread("t1", "scout", "item sold on OLX"), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "on_reply auto-push is skipped after notify in same turn");

    // A fresh user turn clears the per-turn guard; only the first reply block pushes.
    p.begin_thread_turn("t1");
    assert_eq!(p.thread("t1", "scout", "first block"), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);
    assert_eq!(p.thread("t1", "scout", "second replaced block"), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "second reply block in same turn never double-pushes");

    // Back-to-back identical non-approval pushes within the dedup window are dropped, while distinct ones go through.
    assert_eq!(p.watch_ping("CI green", "all checks passed", "normal", Some("ci"), false), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);
    assert_eq!(p.ping_for(Some("t2"), "same", "exact body", "normal", None, true), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);
    assert_eq!(p.ping_for(Some("t2"), "same", "exact body", "normal", None, true), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "identical back-to-back ping is dropped");

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test]
async fn ntfy_emits_seimei_app_click_header_with_thread_target() {
    let (f, addr) = fake().await;
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: "ios-deep".into(),
        token_file: None,
        click_url: Some("seimei://chat".into()),
        enabled: true,
    });

    let main_ping = msg(json!({"kind": "ping", "alert": "1", "title": "done", "body": "all green", "tab": "chat"}));
    assert_eq!(ntfy.send(&main_ping, "kuro").await, "ok");
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.get("click").unwrap().to_str().unwrap(), "seimei://chat");

    let thread_ping = msg(json!({"kind": "ping", "alert": "1", "title": "scout", "body": "sold",
                                 "thread": "338b0d0c", "tab": "chat"}));
    assert_eq!(ntfy.send(&thread_ping, "kuro").await, "ok");
    let got = took_ntfy(&f);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.get("click").unwrap().to_str().unwrap(), "seimei://chat?thread=338b0d0c");
}

#[tokio::test(flavor = "multi_thread")]
async fn pc_originated_turns_suppress_reply_and_thread_pushes_even_when_closed() {
    let (f, addr) = fake().await;
    let d = dir("pc-origin");
    let events = Arc::new(EventLog::open(&d.join("e.jsonl")).unwrap());
    let auth = Arc::new(Auth::with_brand(&d, "https://seimei.example", "kuro"));
    let phone = pair(&auth, "pixel");
    auth.set_push(&phone, Some(json!({"ws": seimei_core::push::secret_hash("s3cr3t")})));
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: "pc-origin-topic".into(),
        token_file: None,
        click_url: Some("https://seimei.example".into()),
        enabled: true,
    });
    let p = Push::with_ntfy(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(d.join("none.json")),
        WebPush::new(d.join("vapid.pem"), "x"),
        Apns::new(d.join("apns")),
        ntfy,
        "kuro",
    );
    tokio::spawn(p.clone().run());
    settle().await;
    let (_ws_id, mut ws_rx) = p.stream.connect(&phone);

    // Simulate desktop client opening, sending a turn, then closing before the reply lands.
    let desk_tok = auth.new_session("password", "seimei-desktop/0.2.0", None);
    let mut desk_hdrs = HeaderMap::new();
    desk_hdrs.insert("cookie", format!("{}={desk_tok}", auth.cookie).parse().unwrap());
    let desk_id = auth.client_of(&desk_hdrs).unwrap();
    let open_id = p.opened(Some(&desk_id), Box::new(|| true));
    p.begin_turn(None, true);
    p.begin_turn(Some("t1"), true);
    p.closed(Some(&desk_id), open_id);
    assert!(!p.is_open(&desk_id), "desktop is closed before replies arrive");

    // Reply notification on Main and auto/notify replies on thread t1 are suppressed even though desktop is closed.
    assert_eq!(p.ping("kuro replied", "main answer", "normal", None, true), 0);
    assert_eq!(p.thread("t1", "scout", "thread answer"), 0);
    assert_eq!(p.ping_for(Some("t1"), "scout", "thread notify reply", "normal", None, true), 0);
    settle().await;
    assert!(ws_rx.try_recv().is_err(), "paired phone must not get reply pushes for PC turns");
    assert!(took_ntfy(&f).is_empty(), "ntfy must not get reply pushes for PC turns");

    // Non-reply notifications (reply=false), watch pings, and approval cards still fire while closed.
    assert_eq!(p.ping("disk alert", "95% full", "urgent", None, false), 2);
    settle().await;
    assert!(ws_rx.try_recv().is_ok(), "non-reply ping reaches phone");
    assert_eq!(took_ntfy(&f).len(), 1, "non-reply ping reaches ntfy");

    assert_eq!(p.ping_for(Some("t1"), "worker done", "finished build", "normal", None, false), 2);
    settle().await;
    assert!(ws_rx.try_recv().is_ok(), "non-reply thread ping reaches phone");
    assert_eq!(took_ntfy(&f).len(), 1, "non-reply thread ping reaches ntfy");

    let _ = events.add(json!({"type": "approval", "aid": "a-pc-1", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "git push"}));
    settle().await;
    let approval_frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!(approval_frame["tag"], "approval:a-pc-1");
    assert_eq!(took_ntfy(&f).len(), 1, "approval card still reaches ntfy when closed");

    // A separate thread started from phone still pushes normally while t1 is suppressed.
    p.begin_turn(Some("t2"), false);
    assert_eq!(p.thread("t2", "mobile-thread", "hello from phone turn"), 2);
    settle().await;
    let t2_frame: Value = serde_json::from_str(&ws_rx.try_recv().unwrap()).unwrap();
    assert_eq!(t2_frame["tag"], "thread:t2");
    assert_eq!(took_ntfy(&f).len(), 1);

    // Next turn from phone on Main and t1 resumes reply pushes normally.
    p.begin_turn(None, false);
    p.begin_turn(Some("t1"), false);
    assert_eq!(p.ping("kuro replied", "phone main answer", "normal", None, true), 2);
    assert_eq!(p.thread("t1", "scout", "phone thread answer"), 2);
    settle().await;
    assert!(ws_rx.try_recv().is_ok());
    assert!(ws_rx.try_recv().is_ok());
    assert_eq!(took_ntfy(&f).len(), 2);

    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn http_cookie_presence_and_pc_notify_tool_behavior() {
    use seimei_core::dispatcher;
    use seimei_core::plugins::Plugins;

    let (f, fake_addr) = fake().await;
    let base = dir("http-presence");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");

    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let auth = Arc::new(Auth::with_brand(&state, &origin, "kuro"));
    auth.set_password("supersecret1");
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{fake_addr}/ntfy"),
        topic: "cookie-presence".into(),
        token_file: None,
        click_url: Some(origin.clone()),
        enabled: true,
    });
    let push = Push::with_ntfy(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(state.join("nofcm.json")),
        WebPush::new(state.join("vapid.pem"), &origin),
        Apns::new(state.join("noapns")),
        ntfy,
        "kuro",
    );
    tokio::spawn(push.clone().run());
    let plugins = Arc::new(Plugins::load_at(&toml::Table::new(), &state, "", &[]));
    let disp: toml::Table =
        format!("model = \"opus\"\ncwd = \"{}\"\nname = \"seimei-test\"\n", work.display()).parse().unwrap();
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events: events.clone(),
            auth: Some(auth.clone()),
            origins: HashSet::from([origin.clone()]),
            web: Some(state.join("noweb")),
            state: state.clone(),
            push: push.clone(),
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
    let server_handle = tokio::spawn({
        let app = app.clone();
        async move {
            let _ = axum::serve(listener, seimei_server::router(app)).await;
        }
    });

    async fn raw_post(port: u16, path: &str, headers: &[(&str, &str)], body: &Value) -> (u16, String, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let payload = body.to_string();
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            payload.len()
        );
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        req += "\r\n";
        req += &payload;
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, resp_body) = text.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head.to_string(), resp_body.to_string())
    }

    async fn open_sse(port: u16, headers: &[(&str, &str)]) -> tokio::net::TcpStream {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut req =
            format!("GET /api/stream?after=0 HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: text/event-stream\r\n");
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        req += "\r\n";
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = [0u8; 512];
        let n = s.read(&mut buf).await.unwrap();
        let head = String::from_utf8_lossy(&buf[..n]);
        assert!(head.starts_with("HTTP/1.1 200"), "unexpected SSE response: {head}");
        s
    }

    // 1. Cookie-authenticated GPUI desktop login.
    let (status, head, _) = raw_post(
        port,
        "/api/auth/password",
        &[("User-Agent", "seimei-desktop/0.2.0"), ("X-Seimei-Client", "desktop")],
        &json!({"password": "supersecret1"}),
    )
    .await;
    assert_eq!(status, 200);
    let cookie = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("set-cookie").then(|| v.trim().split(';').next().unwrap().to_string())
        })
        .expect("set-cookie header");
    let mut cookie_hdrs = HeaderMap::new();
    cookie_hdrs.insert("cookie", cookie.parse().unwrap());
    let browser_id = auth.client_of(&cookie_hdrs).expect("cookie resolves to b:<hash>");
    assert!(browser_id.starts_with("b:"));

    // 2. Opening /api/stream with the cookie marks the desktop session open and suppresses ntfy.
    let sse_stream =
        open_sse(port, &[("Cookie", &cookie), ("User-Agent", "seimei-desktop/0.2.0"), ("X-Seimei-Client", "desktop")])
            .await;
    settle().await;
    assert!(push.is_open(&browser_id), "cookie SSE stream must mark desktop open");
    assert_eq!(push.ping("kuro replied", "in chat", "normal", None, true), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty(), "focused cookie desktop on chat suppresses ntfy");

    // 3. POST /api/presence updates view and focus for the cookie session.
    let (status, _, _) = raw_post(
        port,
        "/api/presence",
        &[("Cookie", &cookie), ("User-Agent", "seimei-desktop/0.2.0"), ("X-Seimei-Client", "desktop")],
        &json!({"view": "agents", "focused": true}),
    )
    .await;
    assert_eq!(status, 200);
    assert!(push.is_open(&browser_id));
    // Off-chat view allows reply ping on Main to reach ntfy, while approval stays suppressed (window still open).
    assert_eq!(push.ping("kuro replied", "switched to agents", "normal", None, true), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);

    let (status, _, _) =
        raw_post(port, "/api/presence", &[("Cookie", &cookie)], &json!({"view": "chat", "focused": false})).await;
    assert_eq!(status, 200);
    assert!(!push.is_open(&browser_id), "unfocused cookie desktop counts as away");
    let _ = events.add(json!({"type": "approval", "aid": "a-unfocus", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "ls"}));
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1, "unfocused cookie desktop allows approval push to ntfy");

    // 4. mcp__seimei__notify(reply=true) reports honest PC suppression text when a turn originated from PC.
    push.begin_turn(None, true);
    let resp = app
        .dispatcher
        .tools()
        .clone()
        .handle_for(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "notify",
                    "arguments": {"title": "kuro replied", "body": "all done", "reply": true}
                }
            }),
            None,
        )
        .await
        .unwrap();
    let msg_text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(msg_text.contains("0 phone(s)") && msg_text.contains("PC"), "got: {msg_text}");
    settle().await;
    assert!(took_ntfy(&f).is_empty());

    // Non-reply notify tool call still sends even during a PC turn while unfocused.
    let resp2 = app
        .dispatcher
        .tools()
        .clone()
        .handle_for(
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "notify",
                    "arguments": {"title": "Watch alert", "body": "deploy finished", "reply": false}
                }
            }),
            None,
        )
        .await
        .unwrap();
    let msg_text2 = resp2["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(msg_text2.contains("Sent to 1 phone(s)"), "got: {msg_text2}");
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);

    drop(sse_stream);
    server_handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn http_nologin_presence_tracks_desktop_stream_and_focus() {
    use seimei_core::dispatcher;
    use seimei_core::plugins::Plugins;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (f, fake_addr) = fake().await;
    let base = dir("http-nologin-presence");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");

    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let ntfy = Ntfy::new(NtfyConfig {
        url: format!("http://{fake_addr}/ntfy"),
        topic: "nologin-presence".into(),
        token_file: None,
        click_url: Some(origin.clone()),
        enabled: true,
    });
    let push = Push::with_ntfy(
        events.clone(),
        None,
        Fcm::new(state.join("nofcm.json")),
        WebPush::new(state.join("vapid.pem"), &origin),
        Apns::new(state.join("noapns")),
        ntfy,
        "kuro",
    );
    let plugins = Arc::new(Plugins::load_at(&toml::Table::new(), &state, "", &[]));
    let disp: toml::Table =
        format!("model = \"opus\"\ncwd = \"{}\"\nname = \"seimei-test\"\n", work.display()).parse().unwrap();
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events,
            auth: None,
            origins: HashSet::from([origin.clone()]),
            web: Some(state.join("noweb")),
            state: state.clone(),
            push: push.clone(),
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
    let server_handle = tokio::spawn({
        let app = app.clone();
        async move {
            let _ = axum::serve(listener, seimei_server::router(app)).await;
        }
    });

    // Open SSE stream as desktop in no-login mode.
    let mut sse = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!(
        "GET /api/stream?after=0 HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: text/event-stream\r\nX-Seimei-Client: desktop\r\n\r\n"
    );
    sse.write_all(req.as_bytes()).await.unwrap();
    let mut buf = [0u8; 512];
    let n = sse.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    settle().await;
    assert!(push.is_open("anon:pc"));
    assert_eq!(push.ping("kuro replied", "in chat", "normal", None, true), 0);
    settle().await;
    assert!(took_ntfy(&f).is_empty());

    // Unfocus via /api/presence -> ntfy resumes.
    let mut post = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let body = json!({"view": "chat", "focused": false}).to_string();
    let req = format!(
        "POST /api/presence HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: {origin}\r\nX-Seimei-Client: desktop\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    post.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    post.read_to_end(&mut raw).await.unwrap();
    assert!(String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 200"));
    assert!(!push.is_open("anon:pc"));
    assert_eq!(push.ping("kuro replied", "away now", "normal", None, true), 1);
    settle().await;
    assert_eq!(took_ntfy(&f).len(), 1);

    drop(sse);
    server_handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}
