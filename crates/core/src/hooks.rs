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

    /// Checks a delivery's proof and takes it: Err says why it fails, Ok(None) is a delivery taken before, Ok(keys) one taken now, with what marks it.
    /// The look and the mark are under one lock, so copies of one delivery sent at once fire once.
    pub fn take(&self, id: &str, auth: &str, d: &Delivery, at: f64) -> Result<Option<Vec<String>>, &'static str> {
        let secret = self.secret(id).ok_or("no such hook")?;
        let mut signed = None;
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
                if t.parse::<f64>().ok().filter(|t| t.is_finite()).is_none_or(|t| (at - t).abs() > SKEW) {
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
            signed = Some(format!("mac:{}", &want[..32]));
        }
        // A delivery id tells a retry from a new delivery with the same body; without one, the same signature is the same delivery.
        let mut keys: Vec<String> =
            DELIVERY.iter().filter_map(|h| d.header(h)).map(|v| format!("delivery:{}", chars(v, 100))).collect();
        if keys.is_empty() {
            keys.extend(signed);
        }
        let mut data = self.data.lock().unwrap();
        let seen = data.get_mut(id).and_then(|h| h.get_mut("seen")).and_then(Value::as_object_mut);
        let Some(seen) = seen else { return Err("no such hook") };
        seen.retain(|_, t| t.as_f64().is_some_and(|t| at - t < KEEP_SEEN));
        if keys.iter().any(|k| seen.contains_key(k)) {
            return Ok(None);
        }
        for k in &keys {
            seen.insert(k.clone(), json!(at));
        }
        save_json(&self.path, &*data);
        Ok(Some(keys))
    }

    /// A delivery taken and then turned away: a retry of it counts.
    pub fn release(&self, id: &str, keys: &[String]) {
        let mut data = self.data.lock().unwrap();
        let Some(seen) = data.get_mut(id).and_then(|h| h.get_mut("seen")).and_then(Value::as_object_mut) else {
            return;
        };
        for k in keys {
            seen.remove(k);
        }
        save_json(&self.path, &*data);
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
        let at = 1_000_000.0;
        let take = |auth: &str, headers: &[(&str, String)], token: Option<&str>, body: &[u8]| {
            let hs: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            h.take("w1", auth, &Delivery { headers: &hs, token, body }, at)
        };
        let hub = |body: &[u8]| ("x-hub-signature-256", format!("sha256={}", mac(&s, &[body])));
        let ours =
            |t: &str, body: &[u8]| ("x-seimei-signature", format!("t={t},v1={}", mac(&s, &[t.as_bytes(), b".", body])));
        assert!(take("signature", &[hub(b"1")], None, b"1").unwrap().is_some());
        assert!(
            take("signature", &[("x-gitea-signature", mac(&s, &[b"2"]).to_uppercase())], None, b"2").unwrap().is_some()
        );
        assert!(take("signature", &[ours("1000000", b"3")], None, b"3").unwrap().is_some());
        for t in ["999000", "NaN", "inf", "-infinity", ""] {
            assert_eq!(take("signature", &[ours(t, b"4")], None, b"4"), Err("stale or missing signature time"), "{t}");
        }
        assert_eq!(take("signature", &[("x-hub-signature-256", "sha256=00".into())], None, b"5"), Err("bad signature"));
        assert_eq!(take("signature", &[], Some(&s), b"5"), Err("no signature"));
        // A token proves nothing to a rule that wants a signature, and the other way round.
        assert_eq!(take("token", &[hub(b"5")], None, b"5"), Err("bad token"));
        assert!(take("token", &[("authorization", format!("Bearer {s}"))], None, b"5").unwrap().is_some());
        assert!(take("token", &[], Some(&s), b"5").unwrap().is_some());
        assert_eq!(take("token", &[], Some("nope"), b"5"), Err("bad token"));

        // Without a delivery id, the same signature is a replay.
        assert_eq!(take("signature", &[hub(b"1")], None, b"1"), Ok(None));
        assert_eq!(take("signature", &[ours("1000000", b"3")], None, b"3"), Ok(None));
        // With one, the id tells them apart: the same body under a new id is a new delivery.
        let id = |n: &str| ("x-github-delivery", n.to_string());
        assert_eq!(take("signature", &[hub(b"1"), id("d1")], None, b"1"), Ok(Some(vec!["delivery:d1".to_string()])));
        assert_eq!(take("signature", &[hub(b"1"), id("d1")], None, b"1"), Ok(None));
        assert_eq!(take("token", &[id("d1")], Some(&s), b"6"), Ok(None));
        assert!(take("signature", &[hub(b"1"), id("d2")], None, b"1").unwrap().is_some());
        // One turned away after it was taken may come again.
        h.release("w1", &["delivery:d2".to_string()]);
        assert!(take("signature", &[hub(b"1"), id("d2")], None, b"1").unwrap().is_some());
        assert_eq!(Hooks::new(&path).secret("w1"), Some(s.clone()));
        h.forget("w1");
        assert_eq!(take("token", &[], Some(&s), b"5"), Err("no such hook"));
        let _ = std::fs::remove_file(&path);
    }
}
