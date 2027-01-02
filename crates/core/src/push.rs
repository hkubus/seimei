//! Phone notifications: approval cards waiting (withdrawn once decided) and the dispatcher's pings, which skip a phone with the app open.
//! Messages are data-only, so the app builds every notification itself. On an iPhone, iOS shows it from the "aps" part seimei adds.
//!
//! A phone is reached the way its app registered: Firebase Cloud Messaging, APNs, UnifiedPush (Web Push, RFC 8291 and VAPID), the background websocket, or an optional ntfy topic.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::HeaderMap;
use openssl::bn::BigNumContext;
use openssl::derive::Deriver;
use openssl::ec::{EcGroup, EcKey, EcPoint, PointConversionForm};
use openssl::ecdsa::EcdsaSig;
use openssl::hash::MessageDigest;
use openssl::md::Md;
use openssl::nid::Nid;
use openssl::pkey::{Id, PKey, Private};
use openssl::pkey_ctx::PkeyCtx;
use openssl::sign::Signer;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::auth::Auth;
use crate::events::EventLog;
use crate::util::{b64url, b64url_decode, chars, now, random_bytes, read_json, same, sha256_hex};

/// Ping level -> the app's notification channel.
pub const LEVELS: [(&str, &str); 3] = [("silent", "quiet"), ("normal", "ping"), ("urgent", "urgent")];
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// Web Push carries at most 4096 bytes; encryption adds 103 (header and tag).
pub const MAX_PLAIN: usize = 3993;
/// The most an APNs payload may hold.
const MAX_APNS: usize = 4096;

/// One push as the phone gets it: flat string fields (kind, title, body, tag, tab, ...).
pub type Data = Map<String, Value>;

fn level_channel(level: &str) -> &'static str {
    LEVELS.iter().find(|(l, _)| *l == level).map(|(_, c)| *c).unwrap_or("ping")
}

fn p256() -> EcGroup {
    EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("P-256")
}

/// The uncompressed P-256 public point (65 bytes), the form Web Push uses for keys.
pub fn point(key: &EcKey<impl openssl::pkey::HasPublic>) -> Vec<u8> {
    let mut ctx = BigNumContext::new().expect("bn");
    key.public_key().to_bytes(&p256(), PointConversionForm::UNCOMPRESSED, &mut ctx).expect("point")
}

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut ctx = PkeyCtx::new_id(Id::HKDF).expect("hkdf");
    ctx.derive_init().unwrap();
    ctx.set_hkdf_md(Md::sha256()).unwrap();
    ctx.set_hkdf_salt(salt).unwrap();
    ctx.set_hkdf_key(ikm).unwrap();
    ctx.add_hkdf_info(info).unwrap();
    let mut out = vec![0; len];
    ctx.derive(Some(&mut out)).unwrap();
    out
}

/// A Web Push message body (RFC 8291, aes128gcm, one record) only the phone holding ua_public's key can read.
/// The server key and salt are fresh each time unless given (tests use RFC 8291's example).
pub fn encrypt(
    data: &[u8],
    ua_public: &[u8],
    auth_secret: &[u8],
    as_private: Option<EcKey<Private>>,
    salt: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let as_private = as_private.unwrap_or_else(|| EcKey::generate(&p256()).expect("key"));
    let salt = salt.map(<[u8]>::to_vec).unwrap_or_else(|| random_bytes(16));
    let as_public = point(&as_private);
    let mut ctx = BigNumContext::new().expect("bn");
    let ua_point = EcPoint::from_bytes(&p256(), ua_public, &mut ctx).map_err(|_| "not a P-256 point")?;
    let ua_key = PKey::from_ec_key(EcKey::from_public_key(&p256(), &ua_point).map_err(|e| e.to_string())?).unwrap();
    let mine = PKey::from_ec_key(as_private).unwrap();
    let mut d = Deriver::new(&mine).map_err(|e| e.to_string())?;
    d.set_peer(&ua_key).map_err(|e| e.to_string())?;
    let ecdh = d.derive_to_vec().map_err(|e| e.to_string())?;
    let ikm = hkdf(auth_secret, &ecdh, &[b"WebPush: info\0", ua_public, &as_public].concat(), 32);
    let cek = hkdf(&salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
    let nonce = hkdf(&salt, &ikm, b"Content-Encoding: nonce\0", 12);
    // 0x02 marks the last (only) record, with no padding after it.
    let mut tag = [0u8; 16];
    let plain = [data, b"\x02"].concat();
    let sealed =
        openssl::symm::encrypt_aead(openssl::symm::Cipher::aes_128_gcm(), &cek, Some(&nonce), &[], &plain, &mut tag)
            .map_err(|e| e.to_string())?;
    let mut out = salt;
    out.extend(4096u32.to_be_bytes());
    out.push(as_public.len() as u8);
    out.extend(as_public);
    out.extend(sealed);
    out.extend(tag);
    Ok(out)
}

/// The message as UTF-8 JSON, its body shortened when a long one in a wide script would not fit.
pub fn fit(data: &Data) -> Vec<u8> {
    shorten(data, MAX_PLAIN, |d| serde_json::to_vec(d).unwrap())
}

/// `encode` of the message, its body cut until the result is at most `max` bytes or the body is too short to cut.
fn shorten(data: &Data, max: usize, encode: impl Fn(&Data) -> Vec<u8>) -> Vec<u8> {
    let mut data = data.clone();
    let mut out = encode(&data);
    while out.len() > max {
        let Some(body) = data.get("body").and_then(Value::as_str).filter(|b| !b.is_empty()) else { break };
        let n = body.chars().count();
        let short = format!("{}…", chars(body, n * 4 / 5).trim_end());
        if short == body {
            break;
        }
        data.insert("body".into(), json!(short));
        out = encode(&data);
    }
    out
}

/// A JWT's ES256 signature: raw r||s, 32 bytes each, as JOSE wants it.
fn es256(input: &str, key: &EcKey<Private>) -> String {
    let sig = EcdsaSig::sign(&openssl::sha::sha256(input.as_bytes()), key).expect("sign");
    b64url(&[sig.r().to_vec_padded(32).unwrap(), sig.s().to_vec_padded(32).unwrap()].concat())
}

/// A short url-safe stand-in for a tag as a collapse key: 32 characters of its hash.
fn tag_hash(tag: &str) -> String {
    b64url(&openssl::sha::sha256(tag.as_bytes())).chars().take(32).collect()
}

/// Whether an HTTP request originated from a desktop app or desktop web browser rather than a phone or unknown caller.
/// Unknown or missing headers default to false so tests and CLI callers keep notifications enabled.
pub fn is_pc_client(headers: &HeaderMap) -> bool {
    if let Some(client) = headers.get("x-seimei-client").and_then(|v| v.to_str().ok()).map(str::trim) {
        if client.eq_ignore_ascii_case("desktop") || client.eq_ignore_ascii_case("pc") {
            return true;
        }
        if client.eq_ignore_ascii_case("mobile")
            || client.eq_ignore_ascii_case("phone")
            || client.eq_ignore_ascii_case("ios")
            || client.eq_ignore_ascii_case("android")
        {
            return false;
        }
    }
    let Some(ua) = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty())
    else {
        return false;
    };
    let lower = ua.to_ascii_lowercase();
    if lower.starts_with("seimei-desktop") {
        return true;
    }
    const MOBILE_MARKERS: &[&str] = &[
        "iphone",
        "ipad",
        "ipod",
        "android",
        "mobile",
        "seimei-ios",
        "seimei-android",
        "cfnetwork",
        "darwin",
        "okhttp",
        "dalvik",
    ];
    if MOBILE_MARKERS.iter().any(|m| lower.contains(m)) {
        return false;
    }
    lower.contains("mozilla/5.0")
        && (lower.contains("linux")
            || lower.contains("windows")
            || lower.contains("macintosh")
            || lower.contains("x11")
            || lower.contains("cros"))
}

/// A push app's endpoint: https, or http on loopback when `allow_loopback` is enabled (tests).
pub fn valid_endpoint_with(endpoint: &str, allow_loopback: bool) -> bool {
    let Ok(u) = url::Url::parse(endpoint) else { return false };
    match u.scheme() {
        "https" => u.host_str().is_some_and(|h| !h.is_empty()),
        "http" if allow_loopback => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]" | "::1")),
        _ => false,
    }
}

/// A push app's endpoint: https in production; tests may pass loopback http via `WebPush::allow_loopback`.
pub fn valid_endpoint(endpoint: &str) -> bool {
    valid_endpoint_with(endpoint, cfg!(test))
}

/// What auth.json keeps of a background stream's secret: only its hash.
pub fn secret_hash(secret: &str) -> String {
    sha256_hex(secret.as_bytes())
}

const PUSH_TIMEOUT: Duration = Duration::from_secs(20);
/// DNS resolution for a push endpoint must not hang a fanout.
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded retries for transient APNs failures, after the first try.
const APNS_RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(250), Duration::from_secs(1)];
const NTFY_TIMEOUT: Duration = Duration::from_secs(8);
/// Suppresses identical non-approval pushes fired back-to-back within this window.
const DEDUP_WINDOW: f64 = 10.0;

/// FCM HTTP v1 with a service account: a signed JWT buys an hour-long access token.
pub struct Fcm {
    key_path: PathBuf,
    pub base: String,
    token: Mutex<(String, f64)>,
}

impl Fcm {
    pub fn new(key_path: PathBuf) -> Fcm {
        Fcm { key_path, base: "https://fcm.googleapis.com".into(), token: Mutex::new((String::new(), 0.0)) }
    }

    /// False without a service account file: FCM phones get nothing then.
    pub fn ready(&self) -> bool {
        self.key_path.exists()
    }

    async fn access(&self, key: &Value) -> Result<String, String> {
        {
            let t = self.token.lock().unwrap();
            if !t.0.is_empty() && now() < t.1 - 60.0 {
                return Ok(t.0.clone());
            }
        }
        let t = now() as i64;
        let field = |k: &str| key[k].as_str().map(String::from).ok_or(format!("the key has no {k}"));
        let token_uri = field("token_uri")?;
        let head = b64url(br#"{"alg": "RS256", "typ": "JWT"}"#);
        let claims = b64url(
            json!({"iss": field("client_email")?, "scope": SCOPE, "aud": token_uri, "iat": t, "exp": t + 3600})
                .to_string()
                .as_bytes(),
        );
        let pk = PKey::private_key_from_pem(field("private_key")?.as_bytes()).map_err(|e| e.to_string())?;
        let mut s = Signer::new(MessageDigest::sha256(), &pk).map_err(|e| e.to_string())?;
        let sig = s.sign_oneshot_to_vec(format!("{head}.{claims}").as_bytes()).map_err(|e| e.to_string())?;
        let assertion = format!("{head}.{claims}.{}", b64url(&sig));
        let r = crate::util::http_client()
            .post(&token_uri)
            .timeout(PUSH_TIMEOUT)
            .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", &assertion)])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let body: Value = r.json().await.map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("token: {status} {}", body["error"]));
        }
        let access = body["access_token"].as_str().ok_or("token: no access_token")?.to_string();
        *self.token.lock().unwrap() = (access.clone(), t as f64 + body["expires_in"].as_f64().unwrap_or(3600.0));
        Ok(access)
    }

    /// "ok", "gone" when the phone's token is no longer valid, or "error".
    pub async fn send(&self, device_token: &str, data: &Data, ttl: u64) -> &'static str {
        let res = async {
            let key = read_json(&self.key_path).ok_or("no service account key")?;
            let access = self.access(&key).await?;
            let msg = json!({"message": {"token": device_token, "data": data,
                             "android": {"priority": "high", "ttl": format!("{ttl}s"), "collapse_key": data["tag"]}}});
            let url = format!("{}/v1/projects/{}/messages:send", self.base, key["project_id"].as_str().unwrap_or(""));
            let r = crate::util::http_client()
                .post(url)
                .timeout(PUSH_TIMEOUT)
                .json(&msg)
                .bearer_auth(access)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = r.status().as_u16();
            if status == 200 {
                return Ok("ok");
            }
            let body = r.text().await.unwrap_or_default();
            if status == 404 || body.contains("UNREGISTERED") {
                return Ok("gone");
            }
            Err(format!("{status} {}", chars(&body, 300)))
        }
        .await;
        res.unwrap_or_else(|e: String| {
            eprintln!("WARNING seimei.push: fcm send: {e}");
            "error"
        })
    }
}

/// Apple's push service for the iPhone app, with the token-based key from the developer account.
/// `apns/key.p8` is that key, and `apns/apns.json` names it: {"team_id", "key_id", "topic": the app's bundle id}.
pub struct Apns {
    dir: PathBuf,
    pub base: String,
    /// Where development builds of the app are reached: their tokens are only good there.
    pub sandbox: String,
    /// (team and key id, the JWT, when it was made).
    jwt: Mutex<(String, String, f64)>,
    http: std::sync::OnceLock<reqwest::Client>,
}

impl Apns {
    pub fn new(dir: PathBuf) -> Apns {
        Apns {
            dir,
            base: "https://api.push.apple.com".into(),
            sandbox: "https://api.sandbox.push.apple.com".into(),
            jwt: Mutex::new((String::new(), String::new(), 0.0)),
            http: std::sync::OnceLock::new(),
        }
    }

    fn client(&self) -> &reqwest::Client {
        self.http.get_or_init(|| {
            // APNs speaks only HTTP/2: TLS offers just h2 by ALPN, and a plain-http test server gets it by prior knowledge.
            reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .http2_prior_knowledge()
                .http2_keep_alive_interval(Duration::from_secs(30))
                .http2_keep_alive_while_idle(true)
                .build()
                .expect("an HTTP client")
        })
    }

    /// False until both files are there: iPhones get nothing then.
    pub fn ready(&self) -> bool {
        self.dir.join("apns.json").exists() && self.dir.join("key.p8").exists()
    }

    /// Apple refuses a token older than an hour, and new ones more often than every 20 minutes.
    fn jwt(&self, team: &str, key_id: &str) -> Result<String, String> {
        let who = format!("{team} {key_id}");
        {
            let t = self.jwt.lock().unwrap();
            if t.0 == who && now() < t.2 + 40.0 * 60.0 {
                return Ok(t.1.clone());
            }
        }
        let pem = std::fs::read(self.dir.join("key.p8")).map_err(|e| format!("key.p8: {e}"))?;
        let key = PKey::private_key_from_pem(&pem).and_then(|p| p.ec_key()).map_err(|e| format!("key.p8: {e}"))?;
        let t = now();
        let head = b64url(json!({"alg": "ES256", "kid": key_id}).to_string().as_bytes());
        let claims = b64url(json!({"iss": team, "iat": t as i64}).to_string().as_bytes());
        let input = format!("{head}.{claims}");
        let jwt = format!("{input}.{}", es256(&input, &key));
        *self.jwt.lock().unwrap() = (who, jwt.clone(), t);
        Ok(jwt)
    }

    /// "ok", "gone" when Apple no longer takes the iPhone's token, or "error".
    pub async fn send(&self, rec: &Value, data: &Data, ttl: u64) -> &'static str {
        let res = async {
            let conf = read_json(&self.dir.join("apns.json")).ok_or("no apns.json")?;
            let field = |k: &str| conf[k].as_str().map(String::from).ok_or(format!("apns.json has no {k}"));
            let jwt = self.jwt(&field("team_id")?, &field("key_id")?)?;
            let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
            let cancel = s("cancel") == "1";
            let tag = s("tag");
            // A collapse id holds at most 64 bytes; the hash also keeps any other tag a plain header value.
            let collapse = if tag.len() <= 64 && tag.bytes().all(|b| b.is_ascii_graphic()) {
                tag.to_string()
            } else {
                tag_hash(tag)
            };
            let base = if rec["sandbox"] == true { &self.sandbox } else { &self.base };
            let url = format!("{base}/3/device/{}", rec["apns"].as_str().unwrap_or(""));
            let body = shorten(data, MAX_APNS, |d| serde_json::to_vec(&apns_payload(d)).unwrap());
            let topic = field("topic")?;
            let expiration = (now() as u64 + ttl).to_string();
            let mut delay = 0usize;
            loop {
                let r = self
                    .client()
                    .post(&url)
                    .header("authorization", format!("bearer {jwt}"))
                    .header("apns-topic", &topic)
                    .header("apns-push-type", if cancel { "background" } else { "alert" })
                    .header("apns-priority", if cancel || s("alert") == "0" { "5" } else { "10" })
                    .header("apns-expiration", &expiration)
                    .header("apns-collapse-id", &collapse)
                    .header("content-type", "application/json")
                    .body(body.clone())
                    .send()
                    .await;
                let r = match r {
                    Ok(r) => r,
                    Err(_e) if delay < APNS_RETRY_DELAYS.len() => {
                        tokio::time::sleep(APNS_RETRY_DELAYS[delay]).await;
                        delay += 1;
                        continue;
                    }
                    Err(e) => return Err(e.to_string()),
                };
                let status = r.status().as_u16();
                if status == 200 {
                    return Ok("ok");
                }
                let body: Value = r.json().await.unwrap_or_default();
                let reason = body["reason"].as_str().unwrap_or("");
                if status == 410
                    || (status == 400 && matches!(reason, "BadDeviceToken" | "Unregistered" | "DeviceTokenNotForTopic"))
                {
                    return Ok("gone");
                }
                if status >= 500 && delay < APNS_RETRY_DELAYS.len() {
                    tokio::time::sleep(APNS_RETRY_DELAYS[delay]).await;
                    delay += 1;
                    continue;
                }
                return Err(format!("{status} {reason}"));
            }
        }
        .await;
        res.unwrap_or_else(|e: String| {
            eprintln!("WARNING seimei.push: apns send: {e}");
            "error"
        })
    }
}

/// What an iPhone gets: the message's fields for the app, beside the "aps" that tells iOS how to show it.
/// A take-back shows nothing: it wakes the app, which removes the notification with that tag.
fn apns_payload(data: &Data) -> Value {
    let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    if s("cancel") == "1" {
        return json!({"aps": {"content-available": 1}, "kind": s("kind"), "tag": s("tag"), "cancel": "1"});
    }
    let thread = [s("group"), s("kind"), s("tag")].into_iter().find(|v| !v.is_empty()).unwrap_or("");
    let mut aps = json!({"alert": {"title": s("title"), "body": s("body")}, "thread-id": thread});
    // The app's categories hold the actions: Allow and Deny on a card, Reply on a reply.
    if !s("aid").is_empty() {
        aps["category"] = json!("approval");
    } else if s("tag") == "reply" || s("tag").starts_with("thread:") {
        aps["category"] = json!("reply");
    }
    if s("alert") == "1" {
        aps["sound"] = json!("default");
    }
    aps["interruption-level"] = json!(match (s("kind"), s("alert")) {
        ("approval" | "urgent", _) => "time-sensitive",
        (_, "0") => "passive",
        _ => "active",
    });
    let mut out = data.clone();
    out.insert("aps".into(), aps);
    Value::Object(out)
}

/// UnifiedPush through each phone's push app: Web Push with VAPID. The key is made once and kept in state.
pub struct WebPush {
    key_path: PathBuf,
    /// VAPID's sub: who to tell if the sends misbehave (the server's own address).
    contact: String,
    key: Mutex<Option<EcKey<Private>>>,
    pub_key: std::sync::OnceLock<String>,
    jwts: Mutex<HashMap<String, (String, f64)>>,
    allow_loopback: bool,
    http: std::sync::OnceLock<reqwest::Client>,
}

/// Resolves Web Push endpoints while refusing private and loopback addresses and bounding DNS time.
struct SafeResolver {
    allow_loopback: bool,
}

impl reqwest::dns::Resolve for SafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        let allow_loopback = self.allow_loopback;
        Box::pin(async move {
            let lookup_host = host.clone();
            let resolved = tokio::time::timeout(DNS_TIMEOUT, async move {
                match tokio::net::lookup_host((lookup_host.as_str(), 0)).await {
                    Ok(addrs) => Ok::<Vec<std::net::SocketAddr>, std::io::Error>(addrs.collect()),
                    Err(e) => Err(e),
                }
            })
            .await;
            let addrs: Vec<std::net::SocketAddr> = match resolved {
                Ok(Ok(addrs)) => addrs,
                Ok(Err(e)) => return Err(Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
                Err(_) => {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("resolve {host}: timed out"),
                    )) as Box<dyn std::error::Error + Send + Sync>);
                }
            };
            if addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{host} did not resolve"),
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            if !allow_loopback && addrs.iter().any(|a| crate::voice::web::private(a.ip())) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("push endpoint {host} resolves to a private or loopback address"),
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            let addrs: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(addrs)
        })
    }
}

/// Maximum cached VAPID JWT origins so distinct endpoints cannot grow memory without bound.
const MAX_VAPID_JWTS: usize = 256;

impl WebPush {
    pub fn new(key_path: PathBuf, contact: &str) -> WebPush {
        let contact = if contact.starts_with("https:") || contact.starts_with("mailto:") {
            contact.to_string()
        } else {
            "mailto:seimei@localhost".into()
        };
        WebPush {
            key_path,
            contact,
            key: Mutex::new(None),
            pub_key: std::sync::OnceLock::new(),
            jwts: Mutex::new(HashMap::new()),
            allow_loopback: false,
            http: std::sync::OnceLock::new(),
        }
    }

    /// Opt in to loopback HTTP push endpoints for integration tests against local fakes.
    pub fn allow_loopback(mut self) -> WebPush {
        self.allow_loopback = true;
        self
    }

    /// Whether `endpoint` is permitted for this WebPush instance.
    pub fn valid_endpoint(&self, endpoint: &str) -> bool {
        valid_endpoint_with(endpoint, self.allow_loopback)
    }

    fn client(&self) -> &reqwest::Client {
        self.http.get_or_init(|| {
            reqwest::Client::builder()
                .timeout(PUSH_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(SafeResolver { allow_loopback: self.allow_loopback })
                .build()
                .expect("a web push client")
        })
    }

    /// The VAPID key, made and saved (0600) on first use. A file that does not parse is kept as .bad, so the new key outlives a restart.
    pub fn key(&self) -> EcKey<Private> {
        let mut k = self.key.lock().unwrap();
        if k.is_none() {
            let pem = std::fs::read(&self.key_path).ok();
            let loaded =
                (pem.as_deref()).and_then(|pem| PKey::private_key_from_pem(pem).ok()).and_then(|p| p.ec_key().ok());
            if pem.is_some() && loaded.is_none() {
                eprintln!("seimei: {} does not parse; kept as .bad, and a new key is made", self.key_path.display());
                let _ = std::fs::rename(&self.key_path, self.key_path.with_extension("pem.bad"));
            }
            *k = Some(loaded.unwrap_or_else(|| {
                let fresh = EcKey::generate(&p256()).expect("key");
                let pem = PKey::from_ec_key(fresh.clone()).unwrap().private_key_to_pem_pkcs8().unwrap();
                if let Some(dir) = self.key_path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Ok(mut f) =
                    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&self.key_path)
                {
                    let _ = f.write_all(&pem);
                }
                fresh
            }));
        }
        k.clone().unwrap()
    }

    /// The VAPID public key, as the app hands it to its push app when registering.
    pub fn public(&self) -> String {
        self.pub_key.get_or_init(|| b64url(&point(&self.key()))).clone()
    }

    fn jwt(&self, audience: &str) -> String {
        let t = now();
        if let Some((jwt, exp)) = self.jwts.lock().unwrap().get(audience)
            && t < exp - 3600.0
        {
            return jwt.clone();
        }
        let exp = t as i64 + 12 * 3600;
        let head = b64url(br#"{"typ": "JWT", "alg": "ES256"}"#);
        let claims = b64url(json!({"aud": audience, "exp": exp, "sub": self.contact}).to_string().as_bytes());
        let input = format!("{head}.{claims}");
        let jwt = format!("{input}.{}", es256(&input, &self.key()));
        let mut cache = self.jwts.lock().unwrap();
        cache.retain(|_, (_, e)| t < *e - 3600.0);
        if cache.len() >= MAX_VAPID_JWTS && !cache.contains_key(audience) {
            cache.clear();
        }
        cache.insert(audience.into(), (jwt.clone(), exp as f64));
        jwt
    }

    /// "ok", "gone" when the push app dropped this endpoint, or "error".
    pub async fn send(&self, sub: &Value, data: &Data, ttl: u64) -> &'static str {
        let res = async {
            let field = |k: &str| sub[k].as_str().ok_or(format!("no {k}"));
            let endpoint = field("up")?;
            if !self.valid_endpoint(endpoint) {
                return Err("push endpoint is not allowed".into());
            }
            let body = encrypt(
                &fit(data),
                &b64url_decode(field("p256dh")?).ok_or("p256dh")?,
                &b64url_decode(field("auth")?).ok_or("auth")?,
                None,
                None,
            )?;
            let u = url::Url::parse(endpoint).map_err(|e| e.to_string())?;
            let host = u.host_str().ok_or("no host")?.trim_matches(['[', ']']).to_string();
            // IP literals may bypass the DNS resolver, so refuse private ones before sending.
            if !self.allow_loopback
                && let Ok(ip) = host.parse::<std::net::IpAddr>()
                && crate::voice::web::private(ip)
            {
                return Err(format!("push endpoint {host} resolves to a private or loopback address"));
            }
            let audience = u.origin().ascii_serialization();
            let urgent = matches!(data.get("kind").and_then(Value::as_str), Some("approval" | "urgent"));
            let tag = data.get("tag").and_then(Value::as_str).unwrap_or("");
            // A later message on the same topic replaces one still waiting (Topic allows 32 url-safe chars).
            let topic = tag_hash(tag);
            let r = self
                .client()
                .post(endpoint)
                .timeout(PUSH_TIMEOUT)
                .header("Content-Encoding", "aes128gcm")
                .header("Content-Type", "application/octet-stream")
                .header("TTL", ttl.to_string())
                .header("Urgency", if urgent { "high" } else { "normal" })
                .header("Topic", topic)
                .header("Authorization", format!("vapid t={}, k={}", self.jwt(&audience), self.public()))
                .body(body)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            match r.status().as_u16() {
                200 | 201 | 202 | 204 => Ok("ok"),
                404 | 410 => Ok("gone"),
                s => Err(format!("{s} {}", chars(&r.text().await.unwrap_or_default(), 300))),
            }
        }
        .await;
        res.unwrap_or_else(|e: String| {
            eprintln!("WARNING seimei.push: web push: {e}");
            "error"
        })
    }
}

/// `[ntfy]` in config.toml.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NtfyConfig {
    pub url: String,
    pub topic: String,
    pub token_file: Option<PathBuf>,
    pub click_url: Option<String>,
    pub enabled: bool,
}

impl NtfyConfig {
    /// Parses `[ntfy]` from config.toml; `default_click_url` is `[server] origin` when configured.
    pub fn from_toml(t: Option<&toml::Value>, default_click_url: Option<&str>) -> Result<Option<NtfyConfig>, String> {
        let Some(t) = t else { return Ok(None) };
        let enabled = t.get("enabled").and_then(|v| v.as_bool());
        if enabled == Some(false) {
            return Ok(None);
        }
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
        let raw_url = s("url");
        let raw_topic = s("topic").trim_matches('/');
        if raw_url.is_empty() && raw_topic.is_empty() && enabled.is_none() {
            return Ok(None);
        }
        if raw_url.is_empty() {
            return Err("[ntfy] url is required when ntfy is enabled".into());
        }
        if raw_topic.is_empty() {
            return Err("[ntfy] topic is required when ntfy is enabled".into());
        }
        let url = validate_http_url(raw_url).ok_or("[ntfy] url must be an http:// or https:// address")?;
        if raw_topic.contains('/')
            || raw_topic.chars().any(|c| c.is_whitespace() || c.is_control() || c == '?' || c == '#')
        {
            return Err("[ntfy] topic must be a single path segment without spaces or query characters".into());
        }
        let token_file =
            Some(s("token_file")).filter(|p| !p.is_empty()).map(|p| PathBuf::from(crate::paths::expand(p)));
        let click_url = match t.get("click_url").and_then(|v| v.as_str()) {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        validate_click_url(trimmed)
                            .ok_or("[ntfy] click_url must be an http://, https://, or custom app:// URL")?,
                    )
                }
            }
            None => default_click_url.and_then(|u| validate_click_url(u.trim())),
        };
        Ok(Some(NtfyConfig {
            url: url.trim_end_matches('/').to_string(),
            topic: raw_topic.to_string(),
            token_file,
            click_url,
            enabled: true,
        }))
    }
}

/// The fields sent to an ntfy server for one notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NtfyMessage {
    pub endpoint: String,
    pub title: String,
    pub title_header: String,
    pub body: String,
    pub priority: u8,
    pub tags: String,
    pub click: Option<String>,
}

/// Outbound notifications to an ntfy topic over HTTP, for devices without APNs or FCM.
pub struct Ntfy {
    config: Option<NtfyConfig>,
}

impl Ntfy {
    pub fn disabled() -> Ntfy {
        Ntfy { config: None }
    }

    pub fn new(config: NtfyConfig) -> Ntfy {
        if config.enabled
            && let Some(path) = &config.token_file
        {
            check_token_perms(path);
        }
        Ntfy { config: Some(config) }
    }

    pub fn from_toml(t: Option<&toml::Value>, default_click_url: Option<&str>) -> Ntfy {
        match NtfyConfig::from_toml(t, default_click_url) {
            Ok(Some(cfg)) => Ntfy::new(cfg),
            Ok(None) => Ntfy::disabled(),
            Err(e) => {
                eprintln!("WARNING seimei.push: {e}; ntfy disabled");
                Ntfy::disabled()
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.enabled && !c.url.is_empty() && !c.topic.is_empty())
    }

    pub fn config(&self) -> Option<&NtfyConfig> {
        self.config.as_ref()
    }

    /// Maps a push payload to ntfy headers and body; returns None when disabled or for cancel take-backs.
    pub fn build_message(&self, data: &Data, brand: &str) -> Option<NtfyMessage> {
        let cfg = self.config.as_ref().filter(|c| c.enabled && !c.url.is_empty() && !c.topic.is_empty())?;
        if data.contains_key("cancel") {
            return None;
        }
        let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
        let brand = crate::brand::normalize(Some(brand));
        let raw_title = single_line(s("title").trim());
        let raw_body = s("body").trim();
        // ntfy replaces an empty HTTP body with "triggered", so a title-only ping moves the title into the body.
        let (title, body) = if raw_body.is_empty() {
            let body_text = if raw_title.is_empty() { brand.clone() } else { chars(&raw_title, 3000) };
            (brand, body_text)
        } else {
            let t = if raw_title.is_empty() {
                brand
            } else if contains_brand(&raw_title, &brand) {
                chars(&raw_title, 120)
            } else {
                chars(&format!("{brand}: {raw_title}"), 120)
            };
            (t, chars(raw_body, 3000))
        };
        let title_header = encode_header_utf8(&title);
        let click = cfg.click_url.as_deref().map(|base| ntfy_click_url(base, data));
        Some(NtfyMessage {
            endpoint: format!("{}/{}", cfg.url.trim_end_matches('/'), cfg.topic),
            title,
            title_header,
            body,
            priority: ntfy_priority(data),
            tags: ntfy_tags(data).into(),
            click,
        })
    }

    /// "ok" when ntfy accepted the notification, or "error".
    pub async fn send(&self, data: &Data, brand: &str) -> &'static str {
        let Some(cfg) = self.config.as_ref().filter(|c| c.enabled) else {
            return "error";
        };
        let Some(msg) = self.build_message(data, brand) else {
            return "ok";
        };
        let res = async {
            let mut req = crate::util::http_client()
                .post(&msg.endpoint)
                .timeout(NTFY_TIMEOUT)
                .header("Content-Type", "text/plain; charset=utf-8")
                .header("Title", &msg.title_header)
                .header("Priority", msg.priority.to_string())
                .header("Tags", &msg.tags);
            if let Some(click) = &msg.click {
                req = req.header("Click", click);
            }
            if let Some(path) = &cfg.token_file {
                let token = read_ntfy_token(path)?;
                req = req.bearer_auth(token);
            }
            // Strip the URL from transport errors so a secret topic name is never written to logs.
            let r = req.body(msg.body).send().await.map_err(|e| e.without_url().to_string())?;
            let status = r.status().as_u16();
            if (200..300).contains(&status) {
                return Ok("ok");
            }
            let body = r.text().await.unwrap_or_default();
            Err(format!("{status} {}", chars(&body, 300)))
        }
        .await;
        res.unwrap_or_else(|e: String| {
            eprintln!("WARNING seimei.push: ntfy send: {e}");
            "error"
        })
    }
}

/// Maps seimei notification kinds and alert flags to ntfy priorities (2 low, 3 default, 4 high).
pub fn ntfy_priority(data: &Data) -> u8 {
    let kind = data.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "approval" | "urgent" => 4,
        "quiet" => 2,
        _ if is_zero(data.get("alert")) => 2,
        _ => 3,
    }
}

/// Maps seimei notification kinds to ntfy tag shortcodes.
pub fn ntfy_tags(data: &Data) -> &'static str {
    let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    if is_one(data.get("test")) {
        return "white_check_mark,test";
    }
    match s("kind") {
        "approval" if !s("aid").is_empty() => "bell,approval",
        "approval" => "question,approval",
        "urgent" => "warning,urgent",
        "quiet" => "no_bell",
        _ if s("tag") == "reply" || s("tag").starts_with("thread:") => "speech_balloon",
        _ => "bell",
    }
}

fn is_zero(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(s)) if s == "0") || matches!(v, Some(Value::Number(n)) if n.as_i64() == Some(0))
}

fn is_one(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(s)) if s == "1") || matches!(v, Some(Value::Number(n)) if n.as_i64() == Some(1))
}

const DISALLOWED_CLICK_SCHEMES: &[&str] =
    &["javascript", "data", "file", "vbscript", "blob", "about", "mailto", "tel", "sms", "ftp", "ws", "wss"];

fn validate_http_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let u = url::Url::parse(raw).ok()?;
    if matches!(u.scheme(), "http" | "https") && u.host().is_some() { Some(raw.to_string()) } else { None }
}

/// Validates `[ntfy] click_url`: allows `http://`, `https://`, and safe custom app deep-link schemes like `seimei://`.
fn validate_click_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let u = url::Url::parse(raw).ok()?;
    let scheme = u.scheme();
    if matches!(scheme, "http" | "https") {
        return u.host().is_some().then(|| raw.to_string());
    }
    if DISALLOWED_CLICK_SCHEMES.contains(&scheme) {
        return None;
    }
    // Custom app deep links must use authority syntax (e.g. `seimei://chat` or `seimei://`).
    let prefix = format!("{scheme}://");
    (raw.len() >= prefix.len() && raw[..prefix.len()].eq_ignore_ascii_case(&prefix)).then(|| raw.to_string())
}

/// Builds the per-notification ntfy Click URL, targeting a project thread when present.
fn ntfy_click_url(base: &str, data: &Data) -> String {
    let thread = data.get("thread").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let tab = data.get("tab").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let Ok(mut u) = url::Url::parse(base) else { return base.to_string() };
    let scheme = u.scheme();
    if scheme.eq_ignore_ascii_case("seimei") {
        if u.query().is_some() || u.fragment().is_some() {
            return base.to_string();
        }
        let host = u.host_str().unwrap_or("");
        if let Some(tid) = thread {
            if host.is_empty() || host.eq_ignore_ascii_case("chat") {
                let mut target = url::Url::parse("seimei://chat").expect("valid seimei url");
                target.query_pairs_mut().append_pair("thread", tid);
                return target.into();
            }
            return base.to_string();
        }
        if host.is_empty() {
            return if tab == Some("agents") { "seimei://agents".into() } else { "seimei://chat".into() };
        }
        return base.to_string();
    }
    if matches!(scheme, "http" | "https")
        && let Some(tid) = thread
        && u.fragment().is_none()
    {
        let encoded: String = url::form_urlencoded::byte_serialize(tid.as_bytes()).collect();
        u.set_fragment(Some(&format!("thread={encoded}")));
        return u.into();
    }
    base.to_string()
}

fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect()
}

fn contains_brand(title: &str, brand: &str) -> bool {
    title.to_lowercase().contains(&brand.to_lowercase())
}

/// Encodes non-ASCII titles as RFC 2047 UTF-8 Base64 so HTTP header values stay valid ASCII.
fn encode_header_utf8(s: &str) -> String {
    let clean = single_line(s);
    if clean.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        clean
    } else {
        use base64::Engine;
        format!("=?utf-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(clean.as_bytes()))
    }
}

fn check_token_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.permissions().mode() & 0o077 != 0
        {
            eprintln!(
                "WARNING seimei.push: ntfy token_file {} is readable by others; chmod 600 recommended",
                path.display()
            );
        }
    }
}

/// Reads and trims a Bearer token from disk without exposing the secret in error messages.
fn read_ntfy_token(path: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("token_file {}: {e}", path.display()))?;
    let tok = raw.trim().to_string();
    if tok.is_empty() {
        return Err(format!("token_file {} is empty", path.display()));
    }
    if tok.bytes().any(|b| !(0x21..=0x7E).contains(&b)) {
        return Err(format!("token_file {} contains invalid header characters", path.display()));
    }
    Ok(tok)
}

/// The background connection: phones without a push app keep a websocket open (the app's foreground service) and get the same messages on it.
/// What comes while one is away waits, newest per tag, until its ttl runs out.
#[derive(Default)]
pub struct Stream {
    inner: Mutex<StreamInner>,
}

/// Bounded per-socket queue for `/api/push/ws` so a stalled client drops instead of growing memory.
const STREAM_QUEUE: usize = 128;

#[derive(Default)]
struct StreamInner {
    next: u64,
    live: HashMap<String, Vec<(u64, mpsc::Sender<String>)>>,
    waiting: HashMap<String, Vec<(String, f64, Data)>>,
}

impl Stream {
    /// A phone's websocket opened: what waited for it comes first.
    pub fn connect(&self, dev: &str) -> (u64, mpsc::Receiver<String>) {
        let mut g = self.inner.lock().unwrap();
        let (tx, rx) = mpsc::channel(STREAM_QUEUE);
        let t = now();
        for (_, exp, data) in g.waiting.remove(dev).unwrap_or_default() {
            if exp > t {
                let _ = tx.try_send(Value::Object(data).to_string());
            }
        }
        g.next += 1;
        let id = g.next;
        g.live.entry(dev.into()).or_default().push((id, tx));
        (id, rx)
    }

    pub fn disconnect(&self, dev: &str, id: u64) {
        if let Some(socks) = self.inner.lock().unwrap().live.get_mut(dev) {
            socks.retain(|(i, _)| *i != id);
        }
    }

    /// Sends to the phone's open sockets, or queues it for ttl seconds until one connects; a newer push with the same tag replaces a queued one.
    pub fn send(&self, dev: &str, data: &Data, ttl: u64) -> &'static str {
        let mut g = self.inner.lock().unwrap();
        let live = g.live.get_mut(dev).filter(|s| !s.is_empty());
        match live {
            Some(socks) => {
                let text = Value::Object(data.clone()).to_string();
                socks.retain(|(_, tx)| tx.try_send(text.clone()).is_ok());
            }
            None => {
                let tag = data.get("tag").and_then(Value::as_str).unwrap_or("").to_string();
                let w = g.waiting.entry(dev.into()).or_default();
                let t0 = now();
                w.retain(|(t, exp, _)| *t != tag && *exp > t0);
                w.push((tag, now() + ttl as f64, data.clone()));
            }
        }
        "ok"
    }

    /// The phone stopped using the stream (or was unpaired): its sockets close.
    pub fn drop_device(&self, dev: &str) {
        let mut g = self.inner.lock().unwrap();
        g.waiting.remove(dev);
        g.live.remove(dev);
    }

    /// Closes every open background push stream, for graceful server shutdown.
    pub fn close_all(&self) {
        self.inner.lock().unwrap().live.clear();
    }

    pub fn live_devices(&self) -> Vec<String> {
        self.inner.lock().unwrap().live.iter().filter(|(_, s)| !s.is_empty()).map(|(d, _)| d.clone()).collect()
    }

    /// The tags queued for a phone without an open socket.
    #[cfg(test)]
    pub fn waiting(&self, dev: &str) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .waiting
            .get(dev)
            .map(|w| w.iter().map(|(t, _, _)| t.clone()).collect())
            .unwrap_or_default()
    }
}

/// Whether one of a phone's event streams is still connected.
pub type Alive = Box<dyn Fn() -> bool + Send + Sync>;

/// Routes events to the phones' notifications while their app or page is away, and takes them back once seen.
pub struct Push {
    events: Arc<EventLog>,
    auth: Option<Arc<Auth>>,
    brand: String,
    pub fcm: Fcm,
    pub webpush: WebPush,
    pub apns: Apns,
    pub ntfy: Ntfy,
    pub stream: Stream,
    st: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    /// device -> its open event streams.
    open: HashMap<String, Vec<(u64, Alive)>>,
    left: HashMap<String, f64>,
    /// device -> what its app shows: "chat", another tab, or "page" (an agent's page).
    view: HashMap<String, String>,
    /// Devices with an open stream whose window is currently unfocused.
    unfocused: HashSet<String>,
    approvals: Vec<(String, Value)>,
    /// Cards with a notification out (approval:<aid>): withdrawn one by one as they settle.
    shown_approvals: Vec<String>,
    /// The dispatcher's latest message, for "reply ready".
    last_reply: Option<i64>,
    /// Unkeyed pings per level since the user last had the app open; a new one shows them all.
    pings: HashMap<String, Vec<(String, String)>>,
    /// Collapse key -> pings on it since the app was last open.
    keyed: HashMap<String, u32>,
    /// Project threads that already sent a push during their current user turn.
    thread_pushed_turn: HashSet<String>,
    /// Whether the active Main turn originated from a PC client.
    main_turn_from_pc: bool,
    /// Project threads whose active turn originated from a PC client.
    thread_turn_from_pc: HashSet<String>,
    /// Recent non-approval push fingerprints -> timestamp, to drop back-to-back duplicates.
    recent_pushes: HashMap<(String, String, String, String), f64>,
}

impl State {
    /// Whether the app is on screen and focused: a closed stream, hidden tab or unfocused window counts as away.
    fn is_open(&mut self, dev: &str) -> bool {
        let Some(streams) = self.open.get_mut(dev) else { return false };
        let had = !streams.is_empty();
        streams.retain(|(_, alive)| alive());
        if had && streams.is_empty() {
            self.left.insert(dev.into(), now());
        }
        !streams.is_empty() && self.view.get(dev).is_none_or(|v| v != "hidden") && !self.unfocused.contains(dev)
    }

    fn on_view(&mut self, dev: &str, want: &str) -> bool {
        self.is_open(dev) && self.view.get(dev).map(String::as_str).unwrap_or("chat") == want
    }

    fn any_open(&mut self) -> bool {
        let devs: Vec<String> = self.open.keys().cloned().collect();
        let mut any = false;
        for d in devs {
            if self.is_open(&d) {
                any = true;
            }
        }
        any
    }

    fn any_on_view(&mut self, want: &str) -> bool {
        let devs: Vec<String> = self.open.keys().cloned().collect();
        let mut any = false;
        for d in devs {
            if self.on_view(&d, want) {
                any = true;
            }
        }
        any
    }
}

#[derive(Clone)]
enum Only {
    /// Phones without the app open.
    Closed,
    /// Phones not showing the given view ("chat" or "thread:<id>").
    OffView(String),
    All,
}

impl Push {
    pub fn new(events: Arc<EventLog>, auth: Option<Arc<Auth>>, fcm: Fcm, webpush: WebPush, apns: Apns) -> Arc<Push> {
        Self::with_ntfy(events, auth, fcm, webpush, apns, Ntfy::disabled(), crate::brand::DEFAULT)
    }

    pub fn with_brand(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        webpush: WebPush,
        apns: Apns,
        brand: &str,
    ) -> Arc<Push> {
        Self::with_ntfy(events, auth, fcm, webpush, apns, Ntfy::disabled(), brand)
    }

    pub fn with_ntfy(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        webpush: WebPush,
        apns: Apns,
        ntfy: Ntfy,
        brand: &str,
    ) -> Arc<Push> {
        Arc::new(Push {
            events,
            auth,
            brand: crate::brand::normalize(Some(brand)),
            fcm,
            webpush,
            apns,
            ntfy,
            stream: Stream::default(),
            st: Mutex::default(),
        })
    }

    pub fn brand(&self) -> &str {
        &self.brand
    }

    // ---------- which phones have the app open ----------

    /// An event stream opened; returns its handle for closed().
    pub fn opened(&self, dev: Option<&str>, alive: Alive) -> u64 {
        let mut s = self.st.lock().unwrap();
        s.next += 1;
        let id = s.next;
        if let Some(d) = dev {
            s.open.entry(d.into()).or_default().push((id, alive));
            // A page that opens is on screen until it says otherwise.
            s.view.remove(d);
            s.unfocused.remove(d);
            s.pings.clear();
            s.keyed.clear();
        }
        id
    }

    /// A client stream ended; when it was a phone's last, the phone counts as away from now on.
    pub fn closed(&self, dev: Option<&str>, id: u64) {
        let Some(d) = dev else { return };
        let mut s = self.st.lock().unwrap();
        if let Some(streams) = s.open.get_mut(d)
            && let Some(i) = streams.iter().position(|(x, _)| *x == id)
        {
            drop(streams.remove(i));
            if streams.is_empty() {
                s.left.insert(d.into(), now());
            }
        }
    }

    /// The app on this phone switched views.
    pub fn shows(&self, dev: Option<&str>, view: &str) {
        let Some(d) = dev else { return };
        let mut s = self.st.lock().unwrap();
        let was_open = s.is_open(d);
        s.view.insert(d.into(), view.into());
        let now_open = s.is_open(d);
        if was_open && !now_open {
            s.left.insert(d.into(), now());
        } else if !was_open && now_open {
            s.pings.clear();
            s.keyed.clear();
        }
    }

    /// Whether a device's window is focused: an unfocused desktop or browser window counts as away for pushes.
    pub fn set_focused(&self, dev: Option<&str>, focused: bool) {
        let Some(d) = dev else { return };
        let mut s = self.st.lock().unwrap();
        let was_open = s.is_open(d);
        if focused {
            s.unfocused.remove(d);
        } else {
            s.unfocused.insert(d.into());
        }
        let now_open = s.is_open(d);
        if was_open && !now_open {
            s.left.insert(d.into(), now());
        } else if !was_open && now_open {
            s.pings.clear();
            s.keyed.clear();
        }
    }

    /// True while the phone's app or page has a stream open, so pushes wait.
    pub fn is_open(&self, dev: &str) -> bool {
        self.st.lock().unwrap().is_open(dev)
    }

    /// Resets per-turn push suppression when a new user turn begins in a project thread.
    pub fn begin_thread_turn(&self, thread: &str) {
        self.begin_turn(Some(thread), false);
    }

    /// Records whether the active turn on Main (`None`) or a project thread (`Some(id)`) started from PC.
    /// Also clears per-turn duplicate suppression for a project thread.
    pub fn begin_turn(&self, thread: Option<&str>, from_pc: bool) {
        let mut s = self.st.lock().unwrap();
        match thread {
            Some(id) => {
                s.thread_pushed_turn.remove(id);
                if from_pc {
                    s.thread_turn_from_pc.insert(id.to_string());
                } else {
                    s.thread_turn_from_pc.remove(id);
                }
            }
            None => s.main_turn_from_pc = from_pc,
        }
    }

    /// Clears the active turn's PC-origin state when a turn finishes or resets.
    pub fn end_turn(&self, thread: Option<&str>) {
        let mut s = self.st.lock().unwrap();
        match thread {
            Some(id) => {
                s.thread_turn_from_pc.remove(id);
            }
            None => s.main_turn_from_pc = false,
        }
    }

    /// Whether the active turn on Main (`None`) or a project thread (`Some(id)`) originated from PC.
    pub fn turn_from_pc(&self, thread: Option<&str>) -> bool {
        let s = self.st.lock().unwrap();
        match thread {
            Some(id) => s.thread_turn_from_pc.contains(id),
            None => s.main_turn_from_pc,
        }
    }

    /// Returns false when an identical non-approval push was already dispatched within `DEDUP_WINDOW`.
    fn allow_push(&self, data: &Data) -> bool {
        if data.contains_key("cancel")
            || is_one(data.get("test"))
            || data.get("kind").and_then(Value::as_str) == Some("approval")
        {
            return true;
        }
        let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let key = (s("kind"), s("tag"), s("title"), s("body"));
        let t = now();
        let mut st = self.st.lock().unwrap();
        st.recent_pushes.retain(|_, ts| t - *ts < DEDUP_WINDOW);
        if st.recent_pushes.contains_key(&key) {
            return false;
        }
        st.recent_pushes.insert(key, t);
        true
    }

    /// Phones to push to, and whether ntfy should also receive this notification.
    fn targets(&self, data: &Data, only: &Only) -> (Vec<(String, Value)>, bool) {
        let phones = self.phones(only);
        let send_ntfy = self.ntfy.ready()
            && !data.contains_key("cancel")
            && match only {
                Only::All => true,
                Only::OffView(v) => !self.st.lock().unwrap().any_on_view(v),
                Only::Closed => !self.st.lock().unwrap().any_open(),
            };
        (phones, send_ntfy)
    }

    /// Phones to push to.
    fn phones(&self, only: &Only) -> Vec<(String, Value)> {
        let Some(auth) = &self.auth else { return vec![] };
        let devices = auth.push_devices();
        let mut s = self.st.lock().unwrap();
        devices
            .into_iter()
            .filter_map(|d| {
                let id = d["id"].as_str()?.to_string();
                let keep = match only {
                    Only::Closed => !s.is_open(&id),
                    Only::OffView(v) => !s.on_view(&id, v),
                    Only::All => true,
                };
                keep.then(|| (id, d["push"].clone()))
            })
            .collect()
    }

    /// How a phone's registration is reached: fcm (a token), up (an endpoint), apns (an iPhone's token) or ws (the background connection).
    pub fn way(rec: &Value) -> &'static str {
        match rec {
            Value::String(_) => "fcm",
            Value::Object(o) if o.contains_key("up") => "up",
            Value::Object(o) if o.contains_key("apns") => "apns",
            _ => "ws",
        }
    }

    /// Whether this phone's push route can work now (FCM and APNs need their keys).
    pub fn can_send(&self, rec: &Value) -> bool {
        match Self::way(rec) {
            "fcm" => self.fcm.ready(),
            "apns" => self.apns.ready(),
            _ => true,
        }
    }

    async fn send(self: Arc<Self>, data: Data, ttl: u64, phones: Vec<(String, Value)>, send_ntfy: bool) {
        if let Some(auth) = &self.auth {
            // A phone unpaired from the CLI (`seimei devices --revoke`) still holds its stream: close it.
            for dev in self.stream.live_devices() {
                if auth.device(&dev).is_none() {
                    self.stream.drop_device(&dev);
                }
            }
        }
        let data: Data = data
            .into_iter()
            .map(|(k, v)| {
                let s = match v {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                (k, Value::String(s))
            })
            .collect();
        eprintln!(
            "INFO seimei.push: push {}{} to {} phone(s){}",
            data.get("kind").and_then(Value::as_str).unwrap_or(""),
            if data.contains_key("cancel") { " cancel" } else { "" },
            phones.len(),
            if send_ntfy { " + ntfy" } else { "" }
        );
        // Send to ntfy concurrently so a slow or unreachable ntfy server never blocks phone push channels.
        if send_ntfy && !data.contains_key("cancel") {
            let this = self.clone();
            let ntfy_data = data.clone();
            tokio::spawn(async move {
                this.ntfy.send(&ntfy_data, &this.brand).await;
            });
        }
        // Send to all devices concurrently so one unreachable endpoint does not stall others.
        let mut futs = Vec::with_capacity(phones.len());
        for (dev, rec) in phones {
            // A browser shows every push it gets: taking one back would show an empty one.
            if !self.can_send(&rec) || (dev.starts_with("b:") && data.contains_key("cancel")) {
                continue;
            }
            let this = &self;
            let data = &data;
            futs.push(async move {
                let out = match Self::way(&rec) {
                    "fcm" => this.fcm.send(rec.as_str().unwrap_or(""), data, ttl).await,
                    "up" => this.webpush.send(&rec, data, ttl).await,
                    "apns" => this.apns.send(&rec, data, ttl).await,
                    _ => this.stream.send(&dev, data, ttl),
                };
                if out == "gone"
                    && let Some(auth) = &this.auth
                {
                    auth.set_push(&dev, None);
                }
            });
        }
        futures_util::future::join_all(futs).await;
    }

    fn fire(self: &Arc<Self>, data: Value, ttl: u64, only: Only) -> usize {
        let Value::Object(data) = data else { return 0 };
        let (phones, send_ntfy) = self.targets(&data, &only);
        let n = phones.len() + usize::from(send_ntfy);
        if n > 0 && !self.allow_push(&data) {
            return 0;
        }
        tokio::spawn(self.clone().send(data, ttl, phones, send_ntfy));
        n
    }

    /// A push to these phones only, whatever they show: the watch's adb relay wakes its app this way. Returns how many it went to.
    pub fn to(self: &Arc<Self>, devices: &[String], data: Value, ttl: u64) -> usize {
        let phones: Vec<_> = self.phones(&Only::All).into_iter().filter(|(d, _)| devices.contains(d)).collect();
        let n = phones.len();
        let Value::Object(data) = data else { return 0 };
        tokio::spawn(self.clone().send(data, ttl, phones, false));
        n
    }

    /// A test notification to one phone (and ntfy, if configured), shown even with the app open.
    pub fn test(self: &Arc<Self>, device: &str) {
        let phones: Vec<_> = self.phones(&Only::All).into_iter().filter(|(d, _)| d == device).collect();
        let data = json!({"kind": "ping", "tag": "test", "title": self.brand, "body": "Notifications work.", "alert": 1,
                          "test": 1, "tab": "chat"});
        let Value::Object(data) = data else { unreachable!() };
        let send_ntfy = self.ntfy.ready();
        tokio::spawn(self.clone().send(data, 300, phones, send_ntfy));
    }

    // ---------- the event stream ----------

    /// Follows the event log for good.
    pub async fn run(self: Arc<Self>) {
        loop {
            let mut q = self.events.subscribe();
            while let Some(ev) = q.recv().await {
                self.handle(&ev);
            }
        }
    }

    /// Turns one event into pushes or take-backs. Public for tests.
    pub fn handle(self: &Arc<Self>, ev: &Value) {
        if ev["type"] == "w"
            && let Some(inner) = ev.get("ev").filter(|v| v.is_object())
            && matches!(inner["type"].as_str(), Some("approval" | "approval_done"))
        {
            let mut mirrored = inner.clone();
            if mirrored.get("thread").is_none_or(Value::is_null)
                && let Some(tid) = ev["worker"].as_str().filter(|s| !s.is_empty())
            {
                mirrored["thread"] = json!(tid);
            }
            self.handle(&mirrored);
            return;
        }
        let aid = ev["aid"].as_str().map(String::from);
        match ev["type"].as_str() {
            Some("assistant") if ev.get("id").is_some() => self.st.lock().unwrap().last_reply = ev["id"].as_i64(),
            Some("approval") => {
                if let Some(a) = aid {
                    let mut s = self.st.lock().unwrap();
                    s.approvals.retain(|(x, _)| *x != a);
                    s.approvals.push((a, ev.clone()));
                }
                self.approvals(ev["aid"].as_str());
            }
            Some("approval_done") => {
                let gone = {
                    let mut s = self.st.lock().unwrap();
                    let before = s.approvals.len();
                    s.approvals.retain(|(x, _)| Some(x) != aid.as_ref());
                    s.approvals.len() < before
                };
                if gone {
                    self.approvals(None);
                }
            }
            // A shikigami's card has waited a while: one more alert for it.
            Some("approval_remind") => {
                let known = self.st.lock().unwrap().approvals.iter().any(|(x, _)| Some(x) == aid.as_ref());
                if known {
                    self.approvals(aid.as_deref());
                }
            }
            _ => {}
        }
    }

    /// Each phone with notifications: the app open or not, its view, when it last left.
    pub fn presence(&self) -> Vec<Value> {
        let Some(auth) = &self.auth else { return vec![] };
        let devices = auth.push_devices();
        let mut s = self.st.lock().unwrap();
        devices
            .iter()
            .map(|d| {
                let dev = d["id"].as_str().unwrap_or("").to_string();
                let name = d["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or(chars(&dev, 8));
                json!({"phone": name, "open": s.is_open(&dev), "view": s.view.get(&dev).cloned().unwrap_or("chat".into()),
                       "left": s.left.get(&dev)})
            })
            .collect()
    }

    /// One notification per waiting card, each with its own Allow and Deny: tag approval:<aid> in the app's "approvals" group.
    /// [only] is the card to (re)send and alert for; the rest stay as they are, and cards that settled are withdrawn.
    fn approvals(self: &Arc<Self>, only: Option<&str>) {
        let (fresh, gone) = {
            let mut s = self.st.lock().unwrap();
            let now: Vec<String> = s.approvals.iter().map(|(a, _)| a.clone()).collect();
            let gone: Vec<String> = s.shown_approvals.iter().filter(|a| !now.contains(a)).cloned().collect();
            let fresh: Vec<Value> =
                s.approvals.iter().filter(|(a, _)| Some(a.as_str()) == only).map(|(_, v)| v.clone()).collect();
            s.shown_approvals = now;
            (fresh, gone)
        };
        for aid in gone {
            self.fire(json!({"kind": "approval", "tag": format!("approval:{aid}"), "cancel": 1}), 3600, Only::Closed);
        }
        for a in fresh {
            self.fire(approval_note(&a, &self.brand), 600, Only::Closed);
        }
    }

    /// A ping the dispatcher chose to send. Returns how many phones it goes to.
    pub fn ping(self: &Arc<Self>, title: &str, body: &str, level: &str, key: Option<&str>, reply: bool) -> usize {
        self.ping_for(None, title, body, level, key, reply)
    }

    /// A ping scoped to a project thread (or Main when None). Returns how many phones it goes to.
    pub fn ping_for(
        self: &Arc<Self>,
        thread: Option<&str>,
        title: &str,
        body: &str,
        level: &str,
        key: Option<&str>,
        reply: bool,
    ) -> usize {
        if reply && self.turn_from_pc(thread) {
            return 0;
        }
        let only = if reply {
            let view = match thread {
                Some(tid) => format!("thread:{tid}"),
                None => "chat".into(),
            };
            Only::OffView(view)
        } else {
            Only::Closed
        };
        self.ping_with(thread, title, body, level, key, reply, only)
    }

    /// A watch rule's ping: reaches every paired device even when open on chat, and flashes an in-app notice on open streams.
    pub fn watch_ping(self: &Arc<Self>, title: &str, body: &str, level: &str, key: Option<&str>, reply: bool) -> usize {
        self.ping_with(None, title, body, level, key, reply, Only::All)
    }

    /// A watch rule's ping carrying the owning project thread id so tapping opens that thread.
    pub fn watch_ping_for(
        self: &Arc<Self>,
        thread: Option<&str>,
        title: &str,
        body: &str,
        level: &str,
        key: Option<&str>,
        reply: bool,
    ) -> usize {
        self.ping_with(thread, title, body, level, key, reply, Only::All)
    }

    #[allow(clippy::too_many_arguments)]
    fn ping_with(
        self: &Arc<Self>,
        thread: Option<&str>,
        title: &str,
        body: &str,
        level: &str,
        key: Option<&str>,
        reply: bool,
        only: Only,
    ) -> usize {
        let level = if LEVELS.iter().any(|(l, _)| *l == level) { level } else { "normal" };
        let title = chars(title.trim(), 120);
        let title = if title.is_empty() { self.brand.clone() } else { title };
        let body = chars(body.trim(), 600);
        if matches!(only, Only::All) {
            let mut note = json!({"type": "notify", "title": title, "body": body, "level": level});
            if let Some(tid) = thread {
                note["thread"] = json!(tid);
            }
            self.events.flash(note);
        }
        let sound = level != "silent";
        let (tag, mut data) = if reply {
            let mut d = json!({"title": title, "body": body, "alert": sound as i32});
            if thread.is_none()
                && let Some(id) = self.st.lock().unwrap().last_reply
            {
                d["event"] = json!(id);
            }
            let tag = match thread {
                Some(tid) => format!("thread:{tid}"),
                None => "reply".to_string(),
            };
            (tag, d)
        } else if let Some(key) = key {
            let tag = format!("k:{}", chars(key.trim(), 60));
            let n = {
                let mut s = self.st.lock().unwrap();
                let n = s.keyed.entry(tag.clone()).or_insert(0);
                *n += 1;
                *n
            };
            // Later pings on the key update the notification; only urgent ones sound again.
            let count = if n > 1 { format!("({n} pings)") } else { String::new() };
            let text: Vec<&str> = [body.as_str(), count.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
            (
                tag,
                json!({"title": title, "body": text.join("\n"), "alert": (sound && (n == 1 || level == "urgent")) as i32}),
            )
        } else {
            let tag = level_channel(level).to_string();
            let bundle = {
                let mut s = self.st.lock().unwrap();
                let b = s.pings.entry(tag.clone()).or_default();
                if b.len() > 9 {
                    b.drain(..b.len() - 9);
                }
                b.push((title.clone(), body.clone()));
                b.clone()
            };
            let (t, b) = if bundle.len() > 1 {
                let lines: Vec<String> =
                    bundle.iter().map(|(t, b)| if b.is_empty() { t.clone() } else { format!("{t}: {b}") }).collect();
                (format!("{} from {}", bundle.len(), self.brand), lines.join("\n"))
            } else {
                (title.clone(), body.clone())
            };
            (tag, json!({"title": t, "body": chars(&b, 900), "alert": sound as i32}))
        };
        data["kind"] = json!(level_channel(level));
        data["tag"] = json!(tag);
        data["tab"] = json!("chat");
        if let Some(tid) = thread {
            data["thread"] = json!(tid);
        }
        let n = self.fire(data, 3600, only);
        if n > 0
            && let Some(tid) = thread
        {
            self.st.lock().unwrap().thread_pushed_turn.insert(tid.to_string());
        }
        n
    }

    /// A project thread's answer, titled with its name, to phones without the app open; Reply answers in the thread.
    /// Skipped when this thread already sent a push during the current turn or the user sent from PC.
    pub fn thread(self: &Arc<Self>, id: &str, name: &str, text: &str) -> usize {
        {
            let s = self.st.lock().unwrap();
            if s.thread_pushed_turn.contains(id) || s.thread_turn_from_pc.contains(id) {
                return 0;
            }
        }
        let data = json!({"kind": level_channel("normal"), "tag": format!("thread:{id}"), "thread": id,
                          "title": chars(name, 120), "body": chars(text.trim(), 600), "alert": 1, "tab": "chat"});
        let n = self.fire(data, 3600, Only::Closed);
        if n > 0 {
            self.st.lock().unwrap().thread_pushed_turn.insert(id.to_string());
        }
        n
    }

    /// Check a background connection's credentials: "Push <device> <secret>".
    pub fn stream_device(&self, authorization: &str) -> Option<String> {
        let parts: Vec<&str> = authorization.split_whitespace().collect();
        let [kind, dev, secret] = parts[..] else { return None };
        if kind != "Push" {
            return None;
        }
        let rec = self.auth.as_ref()?.device(dev)?.push?;
        let want = rec.get("ws")?.as_str()?.to_string();
        same(want.as_bytes(), secret_hash(secret).as_bytes()).then(|| dev.to_string())
    }
}

/// A card's notification.
/// The title stays under M3's 29 characters where it can: "{who} wants to {target}" when that fits, else "{who} wants to {verb}" with the rest of the target leading the body, where Android wraps it.
fn approval_note(a: &Value, brand: &str) -> Value {
    let who = crate::brand::who(a["who"].as_str(), brand);
    let aid = a["aid"].as_str().unwrap_or("");
    let thread = a["thread"].as_str().filter(|s| !s.is_empty());
    if a["action"] == "question" {
        // Answered in the app, where the options are: no Allow or Deny in the shade
        let q = a["detail"].as_str().unwrap_or("");
        let mut data = json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat",
                      "title": format!("{who} asked a question"), "body": chars(q, 300), "plain": 1});
        if let Some(tid) = thread {
            data["thread"] = json!(tid);
        }
        return data;
    }
    if a["action"] == "secret" {
        // No aid, so no actions: a secret is typed in the open app, never in the shade, on a lock screen or the watch.
        let label = a["secret"]["label"].as_str().unwrap_or("");
        let mut data = json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat",
                      "title": format!("{who} requested a secret"), "body": chars(label, 120), "plain": 1});
        if let Some(tid) = thread {
            data["thread"] = json!(tid);
        }
        return data;
    }
    let target = a["target"].as_str().unwrap_or("");
    let detail = a["detail"].as_str().unwrap_or("");
    let whole = format!("{who} wants to {target}");
    let (title, lead) = if whole.chars().count() > 40 {
        (format!("{}…", chars(&whole, 39).trim_end()), target.to_string())
    } else {
        (whole, String::new())
    };
    // A short generic lead adds nothing to the detail; a longer one stays.
    let generic = (lead.starts_with("a ") || lead.starts_with("an ")) && lead.split_whitespace().count() <= 3;
    let lead = if generic { String::new() } else { lead };
    let body = match (lead.is_empty(), detail.is_empty()) {
        (true, _) => detail.to_string(),
        (false, true) => lead,
        (false, false) if detail.starts_with(&lead) => detail.to_string(),
        (false, false) => format!("{lead}\n{detail}"),
    };
    let mut data = json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat",
                          "title": chars(&title, 120), "body": chars(&body, 300), "aid": aid});
    if let Some(tid) = thread {
        data["thread"] = json!(tid);
    }
    if let Some(opts) = a.get("options").and_then(Value::as_array) {
        data["perm"] = json!(1);
        // A rule to remember gives the notification its third action, Always allow
        if let Some(rule) = opts.iter().find(|o| o["kind"] == "rule") {
            data["always"] = rule["id"].clone();
        }
    }
    // A plan card's note is "keep planning": the agent goes on with it instead of starting.
    if a["action"] == "plan" {
        data["plan"] = json!(1);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case() -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/webpush.json");
        serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap()["rfc8291"].clone()
    }

    /// The RFC's values are wrapped with spaces.
    fn unb(v: &Value) -> Vec<u8> {
        b64url_decode(&v.as_str().unwrap().split_whitespace().collect::<String>()).unwrap()
    }

    fn private(d: &[u8]) -> EcKey<Private> {
        let group = p256();
        let n = openssl::bn::BigNum::from_slice(d).unwrap();
        let mut pt = EcPoint::new(&group).unwrap();
        pt.mul_generator2(&group, &n, &mut BigNumContext::new().unwrap()).unwrap();
        EcKey::from_private_components(&group, &n, &pt).unwrap()
    }

    /// What the phone does: RFC 8291 backwards.
    fn decrypt(body: &[u8], ua: &EcKey<Private>, auth: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        let idlen = rest[4] as usize;
        let as_public = &rest[5..5 + idlen];
        let sealed = &rest[5 + idlen..];
        let mut ctx = BigNumContext::new().unwrap();
        let peer =
            EcKey::from_public_key(&p256(), &EcPoint::from_bytes(&p256(), as_public, &mut ctx).unwrap()).unwrap();
        let mine = PKey::from_ec_key(ua.clone()).unwrap();
        let peer = PKey::from_ec_key(peer).unwrap();
        let mut d = Deriver::new(&mine).unwrap();
        d.set_peer(&peer).unwrap();
        let ecdh = d.derive_to_vec().unwrap();
        let ikm = hkdf(auth, &ecdh, &[&b"WebPush: info\0"[..], point(ua).as_slice(), as_public].concat(), 32);
        let cek = hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
        let nonce = hkdf(salt, &ikm, b"Content-Encoding: nonce\0", 12);
        let (ct, tag) = sealed.split_at(sealed.len() - 16);
        let plain = openssl::symm::decrypt_aead(openssl::symm::Cipher::aes_128_gcm(), &cek, Some(&nonce), &[], ct, tag)
            .unwrap();
        plain[..plain.len() - 1].to_vec()
    }

    #[test]
    fn rfc8291_example_byte_for_byte() {
        let c = case();
        let as_private = private(&unb(&c["as_private"]));
        assert_eq!(point(&as_private), unb(&c["as_public"]));
        let ua_private = private(&unb(&c["ua_private"]));
        let body = encrypt(
            &unb(&c["plain"]),
            &unb(&c["ua_public"]),
            &unb(&c["auth"]),
            Some(as_private),
            Some(&unb(&c["salt"])),
        )
        .unwrap();
        assert_eq!(body[..86], unb(&c["header"]));
        assert_eq!(body[86..], unb(&c["cipher"]));
        assert_eq!(decrypt(&body, &ua_private, &unb(&c["auth"])), unb(&c["plain"]));
    }

    #[test]
    fn messages_fit_in_4096_bytes() {
        let mut worst = Data::new();
        for (k, v) in [("kind", "approval"), ("tag", "approval"), ("title", &"x".repeat(120)), ("aid", "a1")] {
            worst.insert(k.into(), json!(v));
        }
        worst.insert("body".into(), json!("😀".repeat(1200)));
        let out = fit(&worst);
        let read: Value = serde_json::from_slice(&out).unwrap();
        assert!(
            out.len() <= MAX_PLAIN && read["title"] == worst["title"] && read["body"].as_str().unwrap().ends_with('…')
        );
        let ua = EcKey::generate(&p256()).unwrap();
        assert!(encrypt(&out, &point(&ua), b"0123456789abcdef", None, None).unwrap().len() <= 4096);
        let mut small = Data::new();
        small.insert("body".into(), json!("hi ü"));
        assert_eq!(fit(&small), "{\"body\":\"hi ü\"}".as_bytes());
        // A body too short to cut ends the cutting, whatever the rest weighs.
        let mut heavy = Data::new();
        heavy.insert("title".into(), json!("x".repeat(5000)));
        heavy.insert("body".into(), json!("short"));
        assert!(fit(&heavy).len() > MAX_PLAIN);
    }

    #[test]
    fn an_approval_names_the_machine_but_not_a_generic_target() {
        let note = |target: &str| {
            approval_note(
                &json!({"who": "seimei", "aid": "a1", "target": target, "detail": "ls -la"}),
                crate::brand::DEFAULT,
            )
        };
        let (here, there) = (note("run a command"), note("run a command on desk"));
        assert_eq!((&here["title"], &here["body"]), (&json!("meimei wants to run a command"), &json!("ls -la")));
        assert_eq!(
            (&there["title"], &there["body"]),
            (&json!("meimei wants to run a command on desk"), &json!("ls -la"))
        );
        let long = note("run a long command on a distant machine");
        assert_eq!(long["title"], "meimei wants to run a long command on a…");
        assert_eq!(long["body"], "run a long command on a distant machine\nls -la");
        let page = note("open a web page");
        assert_eq!((&page["title"], &page["body"]), (&json!("meimei wants to open a web page"), &json!("ls -la")));
        let custom = approval_note(
            &json!({"who": "seimei", "aid": "a1", "target": "run a command", "detail": "ls -la"}),
            "kuro",
        );
        assert_eq!((&custom["title"], &custom["body"]), (&json!("kuro wants to run a command"), &json!("ls -la")));
        let custom_long = approval_note(
            &json!({"who": "seimei", "aid": "a1", "target": "run a long command on a distant machine", "detail": "ls -la"}),
            "kuro",
        );
        assert_eq!(
            (&custom_long["title"], &custom_long["body"]),
            (
                &json!("kuro wants to run a long command on a d…"),
                &json!("run a long command on a distant machine\nls -la")
            )
        );
    }

    #[test]
    fn a_secret_card_is_named_but_not_answered_from_a_notification() {
        let card = json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "secret",
            "target": "ask you for a secret", "detail": "Home Assistant token\nfor the plugin",
            "secret": {"name": "ha_token", "label": "Home Assistant token", "reason": "for the plugin"}});
        let note = approval_note(&card, crate::brand::DEFAULT);
        let shown = (note["title"].as_str(), note["body"].as_str(), note["plain"].as_i64());
        assert_eq!(shown, (Some("meimei requested a secret"), Some("Home Assistant token"), Some(1)));
        assert!(note.get("aid").is_none() && note.get("perm").is_none(), "{note}");
        let custom = approval_note(&card, "kuro");
        assert_eq!(custom["title"].as_str(), Some("kuro requested a secret"));
    }

    #[test]
    fn endpoints_and_ways() {
        assert!(valid_endpoint("https://ntfy.example/upX"));
        assert!(valid_endpoint("http://localhost:8080/up"));
        assert!(!valid_endpoint_with("http://localhost:8080/up", false));
        assert!(!valid_endpoint_with("http://127.0.0.1:8080/up", false));
        assert!(!valid_endpoint("http://192.168.1.5/up"));
        assert!(!valid_endpoint("ftp://x/y"));
        let recs = [json!("t"), json!({"up": "x"}), json!({"apns": "ab", "sandbox": true}), json!({"ws": "h"})];
        assert_eq!(recs.iter().map(Push::way).collect::<Vec<_>>(), ["fcm", "up", "apns", "ws"]);
    }

    #[test]
    fn the_vapid_key_is_kept_private_and_reused() {
        let dir = std::env::temp_dir().join(format!("seimei-vapid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = WebPush::new(dir.join("push-vapid.pem"), "http://localhost:8417");
        let k = w.public();
        assert_eq!(b64url_decode(&k).unwrap().len(), 65);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("push-vapid.pem")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(WebPush::new(dir.join("push-vapid.pem"), "x").public(), k);
        assert_eq!(w.contact, "mailto:seimei@localhost");
        // The JWT verifies with the public key: header.claims signed raw r||s.
        let jwt = w.jwt("https://push.example");
        let parts: Vec<&str> = jwt.split('.').collect();
        let sig = b64url_decode(parts[2]).unwrap();
        let s = EcdsaSig::from_private_components(
            openssl::bn::BigNum::from_slice(&sig[..32]).unwrap(),
            openssl::bn::BigNum::from_slice(&sig[32..]).unwrap(),
        )
        .unwrap();
        let digest = openssl::sha::sha256(format!("{}.{}", parts[0], parts[1]).as_bytes());
        assert!(s.verify(&digest, &w.key()).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_stream_keeps_the_newest_per_tag_until_a_phone_connects() {
        let s = Stream::default();
        let msg = |tag: &str, title: &str| {
            let Value::Object(m) = json!({"tag": tag, "title": title}) else { unreachable!() };
            m
        };
        s.send("W", &msg("ping", "old"), 60);
        s.send("W", &msg("ping", "hi"), 60);
        s.send("W", &msg("gone", "x"), 0);
        let (id, mut rx) = s.connect("W");
        let first: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(first["title"], "hi");
        assert!(rx.try_recv().is_err(), "the expired one is not sent");
        s.send("W", &msg("approval", "now"), 60);
        assert_eq!(serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap()["title"], "now");
        s.disconnect("W", id);
        s.send("W", &msg("ping", "later"), 60);
        assert_eq!(s.waiting("W"), ["ping"]);
        s.drop_device("W");
        assert!(s.waiting("W").is_empty());
        // A phone that never comes back: what expired goes when the next one queues.
        s.send("W", &msg("approval:1", "x"), 0);
        s.send("W", &msg("approval:2", "y"), 60);
        assert_eq!(s.waiting("W"), ["approval:2"]);
    }

    #[tokio::test]
    async fn close_all_ends_every_open_stream() {
        let s = Stream::default();
        let (_, mut rx1) = s.connect("phone-1");
        let (_, mut rx2) = s.connect("phone-2");
        assert_eq!(s.live_devices().len(), 2);
        s.close_all();
        assert!(s.live_devices().is_empty());
        assert!(rx1.recv().await.is_none());
        assert!(rx2.recv().await.is_none());
    }

    #[test]
    fn a_vapid_key_that_does_not_parse_is_replaced_for_good() {
        let dir = std::env::temp_dir().join(format!("seimei-vapid-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("push-vapid.pem"), "-----BEGIN PRIVATE KEY-----\ncut sh").unwrap();
        let k = WebPush::new(dir.join("push-vapid.pem"), "x").public();
        assert_eq!(WebPush::new(dir.join("push-vapid.pem"), "x").public(), k, "the next start keeps it");
        assert!(std::fs::read_to_string(dir.join("push-vapid.pem.bad")).unwrap().ends_with("cut sh"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn parse_ntfy(raw: &str, origin: Option<&str>) -> Result<Option<NtfyConfig>, String> {
        let v: toml::Value = toml::from_str(raw).unwrap();
        NtfyConfig::from_toml(Some(&v), origin)
    }

    #[test]
    fn ntfy_config_parses_defaults_and_rejects_invalid_values() {
        assert_eq!(NtfyConfig::from_toml(None, Some("https://seimei.example")).unwrap(), None);
        assert_eq!(parse_ntfy("", Some("https://seimei.example")).unwrap(), None);
        assert_eq!(parse_ntfy("url = \"https://ntfy.sh\"\ntopic = \"alerts\"\nenabled = false\n", None).unwrap(), None);

        let cfg = parse_ntfy(
            "url = \"https://ntfy.sh/\"\ntopic = \"/my-topic/\"\ntoken_file = \"~/ntfy-token\"\n",
            Some("https://seimei.example"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.url, "https://ntfy.sh");
        assert_eq!(cfg.topic, "my-topic");
        assert_eq!(cfg.click_url.as_deref(), Some("https://seimei.example"));
        assert_eq!(cfg.token_file, Some(PathBuf::from(crate::paths::expand("~/ntfy-token"))));
        assert!(cfg.enabled);

        // Explicit click_url overrides origin; custom app deep links work and empty string clears it.
        let custom = parse_ntfy(
            "url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"https://app.example/chat\"\n",
            Some("https://seimei.example"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(custom.click_url.as_deref(), Some("https://app.example/chat"));

        for deep in ["seimei://", "seimei://chat", "seimei://agents", "seimei://chat?thread=t1"] {
            let parsed = parse_ntfy(
                &format!("url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"{deep}\"\n"),
                Some("https://seimei.example"),
            )
            .unwrap()
            .unwrap();
            assert_eq!(parsed.click_url.as_deref(), Some(deep));
        }

        let cleared = parse_ntfy(
            "url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"\"\n",
            Some("https://seimei.example"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cleared.click_url, None);

        // Missing or invalid fields return clear errors.
        assert!(parse_ntfy("url = \"https://ntfy.sh\"\n", None).is_err());
        assert!(parse_ntfy("topic = \"only-topic\"\n", None).is_err());
        assert!(parse_ntfy("enabled = true\n", None).is_err());
        assert!(parse_ntfy("url = \"ftp://ntfy.sh\"\ntopic = \"t\"\n", None).is_err());
        assert!(parse_ntfy("url = \"https://ntfy.sh\"\ntopic = \"a/b\"\n", None).is_err());
        assert!(parse_ntfy("url = \"https://ntfy.sh\"\ntopic = \"has space\"\n", None).is_err());
        for bad_click in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "ftp://example.com/a",
            "seimei:chat",
            "seimei://chat\\nX-Bad: 1",
            "seimei://chat with space",
        ] {
            let raw = format!("url = \"https://ntfy.sh\"\ntopic = \"t\"\nclick_url = \"{bad_click}\"\n");
            assert!(parse_ntfy(&raw, None).is_err(), "must reject {bad_click}");
        }

        // Ntfy::from_toml degrades invalid config to disabled without panicking.
        let bad: toml::Value = toml::from_str("url = \"not-a-url\"\ntopic = \"t\"\n").unwrap();
        assert!(!Ntfy::from_toml(Some(&bad), None).ready());
    }

    #[test]
    fn ntfy_priority_tags_and_message_formatting() {
        let mk = |v: Value| -> Data {
            let Value::Object(m) = v else { unreachable!() };
            m
        };
        assert_eq!(ntfy_priority(&mk(json!({"kind": "quiet", "alert": "0"}))), 2);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "ping", "alert": "1"}))), 3);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "ping", "alert": "0"}))), 2);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "urgent", "alert": "1"}))), 4);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "approval", "alert": "1", "aid": "a1"}))), 4);

        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "test": "1"}))), "white_check_mark,test");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "approval", "aid": "a1"}))), "bell,approval");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "approval", "plain": "1"}))), "question,approval");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "urgent"}))), "warning,urgent");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "quiet"}))), "no_bell");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "reply"}))), "speech_balloon");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "thread:t1"}))), "speech_balloon");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "k:build"}))), "bell");

        let ntfy = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("https://seimei.example".into()),
            enabled: true,
        });

        // Cancel take-backs produce no ntfy message.
        assert_eq!(
            ntfy.build_message(&mk(json!({"kind": "approval", "tag": "approval:a1", "cancel": "1"})), "kuro"),
            None
        );

        // Title without brand gets prefixed with the configured brand.
        let m = ntfy
            .build_message(
                &mk(json!({"kind": "ping", "title": "Build done", "body": "all green", "alert": "1"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(m.endpoint, "https://ntfy.example/alerts");
        assert_eq!(m.title, "kuro: Build done");
        assert_eq!(m.title_header, "kuro: Build done");
        assert_eq!(m.body, "all green");
        assert_eq!(m.priority, 3);
        assert_eq!(m.tags, "bell");
        assert_eq!(m.click.as_deref(), Some("https://seimei.example"));

        // Title that already contains the brand is not duplicated.
        let m = ntfy
            .build_message(
                &mk(json!({"kind": "approval", "aid": "a1", "title": "kuro wants to run", "body": "ls -la", "alert": "1"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(m.title, "kuro wants to run");
        assert_eq!(m.priority, 4);
        assert_eq!(m.tags, "bell,approval");

        // Empty body moves title into body so ntfy never falls back to "triggered".
        let m = ntfy
            .build_message(&mk(json!({"kind": "quiet", "title": "backup done", "body": "", "alert": "0"})), "kuro")
            .unwrap();
        assert_eq!((m.title.as_str(), m.body.as_str(), m.priority), ("kuro", "backup done", 2));

        // Non-ASCII title encodes as RFC 2047 UTF-8 Base64 so the HTTP header stays valid ASCII.
        let utf8 = ntfy
            .build_message(&mk(json!({"kind": "ping", "title": "ビルド完了", "body": "ok", "alert": "1"})), "kuro")
            .unwrap();
        assert_eq!(utf8.title, "kuro: ビルド完了");
        assert!(utf8.title_header.starts_with("=?utf-8?B?") && utf8.title_header.ends_with("?="));
        assert!(utf8.title_header.is_ascii());

        // Thread notifications append a deep-link thread target on both seimei:// and https:// click URLs.
        let deep_ntfy = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("seimei://chat".into()),
            enabled: true,
        });
        let main_m = deep_ntfy
            .build_message(&mk(json!({"kind": "ping", "title": "done", "body": "ok", "tab": "chat"})), "kuro")
            .unwrap();
        assert_eq!(main_m.click.as_deref(), Some("seimei://chat"));
        let thread_m = deep_ntfy
            .build_message(
                &mk(json!({"kind": "ping", "title": "scout", "body": "sold", "thread": "338b0d0c", "tab": "chat"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(thread_m.click.as_deref(), Some("seimei://chat?thread=338b0d0c"));

        let bare_deep = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("seimei://".into()),
            enabled: true,
        });
        let bare_main = bare_deep
            .build_message(&mk(json!({"kind": "ping", "title": "done", "body": "ok", "tab": "chat"})), "kuro")
            .unwrap();
        assert_eq!(bare_main.click.as_deref(), Some("seimei://chat"));
        let bare_thread = bare_deep
            .build_message(&mk(json!({"kind": "ping", "title": "scout", "body": "sold", "thread": "t1"})), "kuro")
            .unwrap();
        assert_eq!(bare_thread.click.as_deref(), Some("seimei://chat?thread=t1"));

        let web_thread = ntfy
            .build_message(&mk(json!({"kind": "ping", "title": "scout", "body": "sold", "thread": "338b0d0c"})), "kuro")
            .unwrap();
        assert_eq!(web_thread.click.as_deref(), Some("https://seimei.example/#thread=338b0d0c"));
    }

    #[test]
    fn ntfy_token_file_trims_whitespace_and_never_leaks_secret_in_errors() {
        let dir = std::env::temp_dir().join(format!("seimei-ntfy-tok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let good = dir.join("ntfy-token");
        {
            let mut f =
                std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&good).unwrap();
            f.write_all(b"  tk_secret_value_123 \n").unwrap();
        }
        assert_eq!(read_ntfy_token(&good).unwrap(), "tk_secret_value_123");

        let empty = dir.join("empty");
        std::fs::write(&empty, "  \n\t ").unwrap();
        assert!(read_ntfy_token(&empty).unwrap_err().contains("is empty"));

        let bad = dir.join("bad");
        std::fs::write(&bad, "tk_super_secret\nsecond_line").unwrap();
        let err = read_ntfy_token(&bad).unwrap_err();
        assert!(!err.contains("tk_super_secret"), "token must never appear in error: {err}");

        assert!(read_ntfy_token(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn is_pc_client_classifies_desktop_browsers_mobile_and_unknown_headers() {
        let mk = |pairs: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(
                    http::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    http::header::HeaderValue::from_str(v).unwrap(),
                );
            }
            h
        };

        // Explicit desktop client header and desktop app User-Agent.
        assert!(is_pc_client(&mk(&[("x-seimei-client", "desktop")])));
        assert!(is_pc_client(&mk(&[("x-seimei-client", "PC")])));
        assert!(is_pc_client(&mk(&[("user-agent", "seimei-desktop/0.2.0")])));
        assert!(is_pc_client(&mk(&[("user-agent", "Seimei-Desktop/1.0")])));

        // Explicit mobile client header overrides a desktop browser User-Agent.
        assert!(!is_pc_client(&mk(&[
            ("x-seimei-client", "mobile"),
            ("user-agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/128.0"),
        ])));
        assert!(!is_pc_client(&mk(&[("x-seimei-client", "ios")])));
        assert!(!is_pc_client(&mk(&[("x-seimei-client", "android")])));

        // Desktop web browsers on Linux, Windows, macOS, and ChromeOS.
        for ua in [
            "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
            "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
        ] {
            assert!(is_pc_client(&mk(&[("user-agent", ua)])), "expected PC for {ua}");
        }

        // Mobile apps, mobile browsers, and unknown/CLI callers stay conservative (false).
        for ua in [
            "Seimei/1.0 CFNetwork/1496.0.7 Darwin/23.5.0",
            "Seimei-iOS/1.0",
            "Seimei-Android/1.0",
            "okhttp/4.12.0",
            "Dalvik/2.1.0 (Linux; U; Android 14; Pixel 8)",
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
            "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1",
            "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
            "curl/8.5.0",
            "python-requests/2.32.0",
            "",
        ] {
            assert!(!is_pc_client(&mk(&[("user-agent", ua)])), "expected mobile/unknown for {ua}");
        }
        assert!(!is_pc_client(&HeaderMap::new()));
    }

    #[test]
    fn turn_origin_tracks_main_and_threads_independently() {
        let dir = std::env::temp_dir().join(format!("seimei-turn-origin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("e.jsonl")).unwrap());
        let p = Push::new(
            events,
            None,
            Fcm::new(dir.join("none.json")),
            WebPush::new(dir.join("vapid.pem"), "x"),
            Apns::new(dir.join("apns")),
        );

        assert!(!p.turn_from_pc(None));
        assert!(!p.turn_from_pc(Some("t1")));

        p.begin_turn(None, true);
        assert!(p.turn_from_pc(None));
        assert!(!p.turn_from_pc(Some("t1")));

        p.begin_turn(Some("t1"), true);
        assert!(p.turn_from_pc(Some("t1")));
        assert!(!p.turn_from_pc(Some("t2")));

        p.end_turn(None);
        assert!(!p.turn_from_pc(None));
        assert!(p.turn_from_pc(Some("t1")));

        p.begin_turn(Some("t1"), false);
        assert!(!p.turn_from_pc(Some("t1")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
