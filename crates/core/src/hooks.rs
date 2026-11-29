//! Webhook secrets and the check of a delivery to /hooks/<id>: a signature over the body, or a token for senders that cannot sign.
//! The secrets and the deliveries already taken live in hooks.json, one of the paths no agent may read, never in watches.json.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;
use serde_json::{Value, json};

use crate::util::{chars, hex, random_bytes, read_state, same, save_json};

/// A delivery stays remembered this long, so a replay of it is dropped.
const KEEP_SEEN: f64 = 30.0 * 86400.0;
/// How far an X-Seimei-Signature time may be from seimei's clock.
const SKEW: f64 = 300.0;
pub const AUTHS: [&str; 2] = ["signature", "token"];
/// The headers that name a delivery: a retry of one carries the same.
const DELIVERY: [&str; 4] = ["x-github-delivery", "x-gitea-delivery", "x-forgejo-delivery", "x-seimei-delivery"];

/// What the check reads from a delivery: its headers with lowercase names, the token in its URL and its body.
pub struct Delivery<'a> {
    pub headers: &'a [(String, String)],
    pub token: Option<&'a str>,
    pub body: &'a [u8],
}

impl Delivery<'_> {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim())
    }
}

fn mac(secret: &str, parts: &[&[u8]]) -> String {
    let key = PKey::hmac(secret.as_bytes()).expect("hmac key");
    let mut signer = Signer::new(MessageDigest::sha256(), &key).expect("hmac");
    for p in parts {
        signer.update(p).expect("hmac");
    }
    hex(&signer.sign_to_vec().expect("hmac"))
}

/// hooks.json: {"<rule id>": {"secret": hex, "seen": {"mac:..." | "delivery:...": when}}}.
pub struct Hooks {
    path: PathBuf,
    data: Mutex<Value>,
}

impl Hooks {
    pub fn new(path: &Path) -> Hooks {
        let data = read_state(path).filter(Value::is_object).unwrap_or_else(|| json!({}));
        Hooks { path: path.into(), data: Mutex::new(data) }
    }

    /// A new secret for a rule.
    pub fn make(&self, id: &str) -> String {
        let secret = hex(&random_bytes(32));
        let mut d = self.data.lock().unwrap();
        d[id] = json!({"secret": secret, "seen": {}});
        save_json(&self.path, &*d);
        secret
    }

    pub fn secret(&self, id: &str) -> Option<String> {
        self.data.lock().unwrap()[id]["secret"].as_str().map(String::from)
    }

    pub fn forget(&self, id: &str) {
        let mut d = self.data.lock().unwrap();
        if d.as_object_mut().and_then(|m| m.remove(id)).is_some() {
            save_json(&self.path, &*d);
        }
    }

    /// Checks a delivery's proof: Err says why it fails, Ok(None) is a delivery already taken, Ok(keys) one to take, with what marks it as taken.
    pub fn check(&self, id: &str, auth: &str, d: &Delivery, at: f64) -> Result<Option<Vec<String>>, &'static str> {
        let secret = self.secret(id).ok_or("no such hook")?;
        let mut keys = vec![];
        if auth == "token" {
            let bearer = d.header("authorization").filter(|a| a.len() > 7 && a[..7].eq_ignore_ascii_case("bearer "));
            let given = bearer.map(|a| a[7..].trim()).or(d.token).unwrap_or("");
            if !same(given.as_bytes(), secret.as_bytes()) {
                return Err("bad token");
            }
        } else {
            let (want, given) = if let Some(sig) = d.header("x-seimei-signature") {
                let part = |k: &str| sig.split(',').find_map(|p| p.trim().strip_prefix(k)).unwrap_or("");
                let t = part("t=");
                if t.parse::<f64>().map_or(true, |t| (at - t).abs() > SKEW) {
                    return Err("stale or missing signature time");
                }
                (mac(&secret, &[t.as_bytes(), b".", d.body]), part("v1="))
            } else if let Some(sig) = d.header("x-hub-signature-256") {
                (mac(&secret, &[d.body]), sig.strip_prefix("sha256=").unwrap_or(""))
            } else if let Some(sig) = d.header("x-forgejo-signature").or(d.header("x-gitea-signature")) {
                (mac(&secret, &[d.body]), sig)
            } else {
                return Err("no signature");
            };
            if !same(want.as_bytes(), given.to_ascii_lowercase().as_bytes()) {
                return Err("bad signature");
            }
            keys.push(format!("mac:{}", &want[..32]));
        }
        keys.extend(DELIVERY.iter().filter_map(|h| d.header(h)).map(|v| format!("delivery:{}", chars(v, 100))));
        let seen = &self.data.lock().unwrap()[id]["seen"];
        let taken = |k: &String| seen[k].as_f64().is_some_and(|t| at - t < KEEP_SEEN);
        Ok(if keys.iter().any(taken) { None } else { Some(keys) })
    }

    /// A delivery fired: its keys are kept for 30 days, and older ones go.
    pub fn remember(&self, id: &str, keys: &[String], at: f64) {
        let mut d = self.data.lock().unwrap();
        let Some(seen) = d[id]["seen"].as_object_mut() else { return };
        seen.retain(|_, t| t.as_f64().is_some_and(|t| at - t < KEEP_SEEN));
        for k in keys {
            seen.insert(k.clone(), json!(at));
        }
        save_json(&self.path, &*d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_tokens_and_replays() {
        let path = std::env::temp_dir().join(format!("seimei-hooks-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let h = Hooks::new(&path);
        let s = h.make("w1");
        let body = br#"{"action":"opened"}"#;
        let at = 1_000_000.0;
        let check = |auth: &str, headers: &[(&str, String)], token: Option<&str>| {
            let hs: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            h.check("w1", auth, &Delivery { headers: &hs, token, body }, at)
        };
        let github = mac(&s, &[body]);
        let ours = mac(&s, &[b"1000000", b".", body]);
        assert!(check("signature", &[("x-hub-signature-256", format!("sha256={github}"))], None).unwrap().is_some());
        assert!(check("signature", &[("x-gitea-signature", github.to_uppercase())], None).unwrap().is_some());
        assert!(check("signature", &[("x-seimei-signature", format!("t=1000000,v1={ours}"))], None).unwrap().is_some());
        assert_eq!(
            check("signature", &[("x-seimei-signature", format!("t=999000,v1={ours}"))], None),
            Err("stale or missing signature time")
        );
        assert_eq!(check("signature", &[("x-hub-signature-256", "sha256=00".into())], None), Err("bad signature"));
        assert_eq!(check("signature", &[], Some(&s)), Err("no signature"));
        // A token proves nothing to a rule that wants a signature, and the other way round.
        assert_eq!(check("token", &[("x-hub-signature-256", format!("sha256={github}"))], None), Err("bad token"));
        assert!(check("token", &[("authorization", format!("Bearer {s}"))], None).unwrap().is_some());
        assert!(check("token", &[], Some(&s)).unwrap().is_some());
        assert_eq!(check("token", &[], Some("nope")), Err("bad token"));
        // Taken once, the same signature or delivery id is a replay.
        let keys = check(
            "signature",
            &[("x-hub-signature-256", format!("sha256={github}")), ("x-github-delivery", "d1".into())],
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(keys, vec![format!("mac:{}", &github[..32]), "delivery:d1".to_string()]);
        h.remember("w1", &keys, at);
        assert_eq!(check("signature", &[("x-hub-signature-256", format!("sha256={github}"))], None), Ok(None));
        assert_eq!(check("token", &[("x-github-delivery", "d1".into())], Some(&s)), Ok(None));
        assert_eq!(Hooks::new(&path).secret("w1"), Some(s));
        h.forget("w1");
        assert_eq!(check("token", &[], None), Err("no such hook"));
        let _ = std::fs::remove_file(&path);
    }
}
