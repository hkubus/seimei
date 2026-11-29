//! What Proxmox VE's tests and the Backup Server's share: a fake Proxmox server over TLS with certificates made here, and a fake user who answers the cards. The server keeps every request it reads, as JSON with its method, path (after /api2/json), query, Host, Authorization and body.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use openssl::asn1::Asn1Time;
use openssl::bn::{BigNum, MsbOption};
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, KeyUsage, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use serde_json::{Value, json};

use seimei_core::plugins::{Fut, Session};

pub fn key() -> PKey<Private> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap()
}

/// A certificate for `name`: a CA's when `ca`, signed by `by` or by its own key.
pub fn cert(name: &str, key: &PKey<Private>, by: Option<(&X509, &PKey<Private>)>, ca: bool) -> X509 {
    let mut subject = X509NameBuilder::new().unwrap();
    subject.append_entry_by_nid(Nid::COMMONNAME, name).unwrap();
    let subject = subject.build();
    let mut b = X509::builder().unwrap();
    b.set_version(2).unwrap();
    let mut serial = BigNum::new().unwrap();
    serial.rand(64, MsbOption::MAYBE_ZERO, false).unwrap();
    b.set_serial_number(&serial.to_asn1_integer().unwrap()).unwrap();
    b.set_subject_name(&subject).unwrap();
    b.set_issuer_name(by.map_or(&*subject, |(c, _)| c.subject_name())).unwrap();
    b.set_pubkey(key).unwrap();
    b.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    b.set_not_after(&Asn1Time::days_from_now(30).unwrap()).unwrap();
    if ca {
        b.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
        b.append_extension(KeyUsage::new().critical().key_cert_sign().crl_sign().build().unwrap()).unwrap();
    } else {
        let san = {
            let ctx = b.x509v3_context(by.map(|(c, _)| &**c), None);
            SubjectAlternativeName::new().dns(name).build(&ctx).unwrap()
        };
        b.append_extension(san).unwrap();
    }
    b.sign(by.map_or(key, |(_, k)| k), MessageDigest::sha256()).unwrap();
    b.build()
}

/// The kind of certificate Proxmox ships: self-signed, for a name the url does not use.
pub fn self_signed() -> (X509, PKey<Private>) {
    let k = key();
    (cert("pve.example.lan", &k, None, false), k)
}

/// An answer: its status line after "HTTP/1.1", like "200 OK", and its body, sent chunked when `chunked`.
pub struct Reply {
    pub status: String,
    pub body: String,
    pub chunked: bool,
}

/// `{"data": ...}` with 200 OK, as Proxmox answers.
pub fn ok(data: Value) -> Reply {
    Reply { status: "200 OK".into(), body: json!({ "data": data }).to_string(), chunked: false }
}

pub fn fail(status: &str, body: &str) -> Reply {
    Reply { status: status.into(), body: body.into(), chunked: false }
}

/// A server on a local port that answers each request from `world` with `answer`.
pub struct Fake<W> {
    pub port: u16,
    pub world: Arc<W>,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl<W: Send + Sync + 'static> Fake<W> {
    pub fn start(cert: &X509, key: &PKey<Private>, world: W, answer: fn(&Value, &W) -> Reply) -> Fake<W> {
        let mut acceptor = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
        acceptor.set_private_key(key).unwrap();
        acceptor.set_certificate(cert).unwrap();
        let acceptor = Arc::new(acceptor.build());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (world, seen) = (Arc::new(world), Arc::new(Mutex::new(vec![])));
        let (w, s) = (world.clone(), seen.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (w, s, acceptor) = (w.clone(), s.clone(), acceptor.clone());
                std::thread::spawn(move || serve(conn, &acceptor, &s, |r| answer(r, &w)));
            }
        });
        Fake { port, world, seen }
    }

    pub fn requests(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }

    /// The paths of the requests with this method.
    pub fn paths(&self, method: &str) -> Vec<String> {
        let all = self.requests().into_iter().filter(|r| r["method"] == method);
        all.map(|r| r["path"].as_str().unwrap().to_string()).collect()
    }

    pub fn clear(&self) {
        self.seen.lock().unwrap().clear();
    }
}

/// One request: the handshake, then read it, keep it, answer it and close.
fn serve(conn: TcpStream, acceptor: &SslAcceptor, seen: &Mutex<Vec<Value>>, answer: impl Fn(&Value) -> Reply) {
    let Ok(mut tls) = acceptor.accept(conn) else { return };
    let mut rd = BufReader::new(&mut tls);
    let mut line = String::new();
    if rd.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let (mut host, mut auth, mut len) = (String::new(), String::new(), 0);
    loop {
        let mut h = String::new();
        if rd.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap_or(("", ""));
        match k.to_lowercase().as_str() {
            "host" => host = v.trim().to_string(),
            "authorization" => auth = v.trim().to_string(),
            "content-length" => len = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut body = vec![0; len];
    rd.read_exact(&mut body).unwrap();
    let body = String::from_utf8_lossy(&body).into_owned();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let path = path.strip_prefix("/api2/json").unwrap_or("").to_string();
    let request = json!({"method": method, "path": path, "query": query, "host": host, "auth": auth, "body": body});
    seen.lock().unwrap().push(request.clone());
    let Reply { status, body, chunked } = answer(&request);
    let head =
        |more: &str| format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{more}connection: close\r\n\r\n");
    let out = if chunked {
        let (a, b) = body.split_at(body.len() / 2);
        format!("{}{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", head("transfer-encoding: chunked\r\n"), a.len(), b.len())
    } else {
        format!("{}{body}", head(&format!("content-length: {}\r\n", body.len())))
    };
    let _ = tls.write_all(out.as_bytes());
}

/// The user: answers every card the same way, and keeps the cards. An outcome of "error" stands for a card that could not be shown. `meanwhile` runs while the card waits, as a change on the server would.
pub struct User {
    pub outcome: &'static str,
    pub cards: Mutex<Vec<Value>>,
    pub meanwhile: Option<Box<dyn Fn() + Send + Sync>>,
}

impl User {
    pub fn answers(outcome: &'static str) -> User {
        User { outcome, cards: Mutex::default(), meanwhile: None }
    }

    pub fn cards(&self) -> Vec<Value> {
        self.cards.lock().unwrap().clone()
    }
}

impl Session for User {
    fn state(&self) -> &Path {
        Path::new("/nonexistent")
    }

    fn card(&self, what: Value) -> Fut<'_, Result<String, String>> {
        self.cards.lock().unwrap().push(what);
        if let Some(f) = &self.meanwhile {
            f();
        }
        Box::pin(async move {
            match self.outcome {
                "error" => Err("no one to ask".into()),
                o => Ok(o.to_string()),
            }
        })
    }
}

/// A new, empty folder for one test.
pub fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("seimei-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A tool result's text, and whether it is an error.
pub fn said(r: &Value) -> (String, bool) {
    (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"] == true)
}
