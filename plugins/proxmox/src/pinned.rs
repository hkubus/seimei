//! A Proxmox server's API over a connection pinned to its certificate: Proxmox VE and Backup Server ship a self-signed one.
//! The certificate is checked before the token goes out. Its SHA-256 fingerprint matches the pin, or a CA the system or ca_file trusts signed it for the host's name.

use std::sync::OnceLock;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::Request;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_native_tls::{TlsConnector, TlsStream};

use seimei_core::paths::expand;
use seimei_core::util::as_text;

/// The most of an answer that is read.
const MAX_BODY: usize = 16 << 20;
/// How long a tool's request may take.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// What a plugin's [plugins.<key>] table says about its server: url, token_id, token_file, fingerprint and ca_file.
pub struct Server {
    /// Its name in errors and the prompt, like "Proxmox".
    pub name: &'static str,
    /// The plugin's name, for the config keys errors point to.
    pub key: &'static str,
    pub port: u16,
    pub token_file: &'static str,
    /// The token id as an example, like "seimei@pve!seimei".
    pub token_example: &'static str,
    /// The command on the server that shows its certificate's fingerprint, like "pvenode cert info".
    pub cert_info: &'static str,
    /// The Authorization header from the token id and its secret.
    pub auth: fn(&str, &str) -> String,
}

pub struct Pinned {
    name: &'static str,
    key: &'static str,
    cert_info: &'static str,
    host: String,
    port: u16,
    /// The fingerprint as uppercase hex without colons; empty: none pinned.
    pin: String,
    auth: String,
    /// Takes any certificate: the pin decides; built lazily when needed.
    open: OnceLock<TlsConnector>,
    /// Takes a certificate the system or ca_file trusts for the host's name.
    trusted: TlsConnector,
}

/// A certificate's SHA-256 fingerprint as Proxmox shows it: "AB:CD:...".
pub fn fingerprint(der: &[u8]) -> String {
    let hex: Vec<String> = openssl::sha::sha256(der).iter().map(|b| format!("{b:02X}")).collect();
    hex.join(":")
}

fn bare(fp: &str) -> String {
    fp.chars().filter(|c| *c != ':' && !c.is_whitespace()).collect::<String>().to_uppercase()
}

/// The fingerprint of the certificate a connection shows; empty when it shows none.
fn peer(tls: &TlsStream<TcpStream>) -> String {
    let cert = tls.get_ref().peer_certificate().ok().flatten().and_then(|c| c.to_der().ok());
    cert.map(|d| fingerprint(&d)).unwrap_or_default()
}

/// A host as a URL writes it: an IPv6 address in brackets.
fn bracketed(host: &str) -> String {
    if host.contains(':') { format!("[{host}]") } else { host.to_string() }
}

/// The Host header: the host, and its port unless it is https's own 443.
fn authority(host: &str, port: u16) -> String {
    if port == 443 { bracketed(host) } else { format!("{}:{port}", bracketed(host)) }
}

impl Pinned {
    pub fn new(cfg: &toml::Table, s: &Server) -> Result<Pinned, String> {
        let get = |k: &str| cfg.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let example = format!("https://{}.example.lan:{}", s.key, s.port);
        if get("url").is_empty() {
            return Err(format!("its url is not set: {}'s address, like {example}", s.name));
        }
        let uri: hyper::Uri = get("url").parse().map_err(|_| format!("its url is not an address like {example}"))?;
        if uri.scheme_str() != Some("https") || uri.host().is_none_or(|h| h.is_empty()) {
            return Err(format!("its url is not an https address like {example}: {} speaks only https", s.name));
        }
        let host = uri.host().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
        let port = uri.port_u16().unwrap_or(s.port);
        let id = get("token_id");
        if id.is_empty() || !id.contains('!') || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("its token_id is not an API token's id like {}", s.token_example));
        }
        let file = expand(&Some(get("token_file")).filter(|f| !f.is_empty()).unwrap_or(s.token_file.into()));
        let secret = std::fs::read_to_string(&file).unwrap_or_default().trim().to_string();
        if secret.is_empty() || secret.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("no token in {file}: save the API token's secret there"));
        }
        let pin = bare(&get("fingerprint"));
        if !pin.is_empty() && (pin.len() != 64 || !pin.chars().all(|c| c.is_ascii_hexdigit())) {
            return Err("its fingerprint is not a SHA-256 fingerprint like AB:CD:...:EF".into());
        }
        let mut trusted = native_tls::TlsConnector::builder();
        if !get("ca_file").is_empty() {
            let ca = expand(&get("ca_file"));
            let pem = std::fs::read(&ca).map_err(|e| format!("ca_file {ca}: {e}"))?;
            let certs = openssl::x509::X509::stack_from_pem(&pem).map_err(|e| format!("ca_file {ca}: {e}"))?;
            if certs.is_empty() {
                return Err(format!("ca_file {ca}: no PEM certificate in it"));
            }
            for c in certs {
                let der = c.to_der().map_err(|e| e.to_string())?;
                trusted.add_root_certificate(native_tls::Certificate::from_der(&der).map_err(|e| e.to_string())?);
            }
        }
        let trusted = trusted.build().map_err(|e| e.to_string())?;
        Ok(Pinned {
            name: s.name,
            key: s.key,
            cert_info: s.cert_info,
            host,
            port,
            pin,
            auth: (s.auth)(&id, &secret),
            open: OnceLock::new(),
            trusted: trusted.into(),
        })
    }

    fn open(&self) -> Result<&TlsConnector, String> {
        if let Some(c) = self.open.get() {
            return Ok(c);
        }
        let c: TlsConnector = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true)
            .build()
            .map_err(|e| e.to_string())?
            .into();
        Ok(self.open.get_or_init(|| c))
    }

    /// Its address as the prompt shows it: never a user or password.
    pub fn shown(&self) -> String {
        format!("https://{}:{}", bracketed(&self.host), self.port)
    }

    async fn tcp(&self) -> Result<TcpStream, String> {
        TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| format!("Cannot reach {}: {e}", self.name))
    }

    /// A connection to the server, checked before anything is sent on it. Without a pin, one handshake does: the trusted one.
    async fn connect(&self) -> Result<TlsStream<TcpStream>, String> {
        let cant = |e: native_tls::Error| format!("Cannot reach {}: {e}", self.name);
        let mut seen = None;
        if !self.pin.is_empty() {
            let tls = self.open()?.connect(&self.host, self.tcp().await?).await.map_err(cant)?;
            let fp = peer(&tls);
            if bare(&fp) == self.pin {
                return Ok(tls);
            }
            seen = Some(fp);
        }
        // A certificate a trusted CA signed for the host's name: one that renews itself keeps working.
        if let Ok(tls) = self.trusted.connect(&self.host, self.tcp().await?).await {
            return Ok(tls);
        }
        // Refused: what the server shows, for the error, read on a connection nothing is sent on.
        let seen = match seen {
            Some(fp) => fp,
            None => peer(&self.open()?.connect(&self.host, self.tcp().await?).await.map_err(cant)?),
        };
        let seen = if seen.is_empty() { "no certificate".to_string() } else { seen };
        // Worded for the user: the agent that reads it is not to pin what it saw, which could be an impostor's.
        let check = format!(
            "Ask the user to compare it with `{}` on the server; only the user changes [plugins.{}] fingerprint.",
            self.cert_info, self.key
        );
        Err(if self.pin.is_empty() {
            format!(
                "{}'s certificate is not one a trusted CA signed for {}, and no fingerprint is pinned, so the token was not sent. It shows {seen}. {check}",
                self.name, self.host
            )
        } else {
            format!(
                "{}'s certificate does not match the pinned fingerprint, so the token was not sent. It now shows {seen}: its certificate was renewed, or something else is answering in its place. {check}",
                self.name
            )
        })
    }

    /// One API call: the answer's data. `path` follows /api2/json and holds its query; `form` is the body.
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        form: &[(&str, String)],
        wait: Duration,
    ) -> Result<Value, String> {
        let late = format!("{} did not answer within {wait:?}", self.name);
        tokio::time::timeout(wait, self.exchange(method, path, form)).await.map_err(|_| late)?
    }

    pub async fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, &[], TIMEOUT).await
    }

    pub async fn post(&self, path: &str, form: &[(&str, String)]) -> Result<Value, String> {
        self.call("POST", path, form, TIMEOUT).await
    }

    async fn exchange(&self, method: &str, path: &str, form: &[(&str, String)]) -> Result<Value, String> {
        let failed = |e: hyper::Error| format!("{} request failed: {e}", self.name);
        let tls = self.connect().await?;
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await.map_err(failed)?;
        // The connection ends with the answer; one the server holds open ends here.
        tokio::spawn(tokio::time::timeout(2 * TIMEOUT, conn));
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api2/json{path}"))
            .header("host", authority(&self.host, self.port))
            .header("authorization", &self.auth)
            .header("accept", "application/json")
            .header("connection", "close");
        let mut body = String::new();
        if method != "GET" && !form.is_empty() {
            body = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
            req = req.header("content-type", "application/x-www-form-urlencoded");
        }
        let req = req.body(Full::new(Bytes::from(body))).map_err(|e| e.to_string())?;
        let res = send.send_request(req).await.map_err(failed)?;
        let status = res.status();
        let reason = match res.extensions().get::<hyper::ext::ReasonPhrase>() {
            Some(r) => String::from_utf8_lossy(r.as_bytes()).chars().filter(|c| !c.is_control()).take(100).collect(),
            None => status.canonical_reason().unwrap_or("").to_string(),
        };
        let too_big = format!("{}'s answer is over {} MB, or broke off", self.name, MAX_BODY >> 20);
        let body = Limited::new(res.into_body(), MAX_BODY).collect().await.map_err(|_| too_big)?.to_bytes();
        if status.as_u16() != 200 {
            return Err(format!("{} said {} {}{}", self.name, status.as_u16(), reason.trim(), said(&body)));
        }
        let mut body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Ok(body.get_mut("data").map(Value::take).unwrap_or(Value::Null))
    }
}

/// What an error answer adds to its status: Proxmox VE's message or the parameters it refused, in JSON, or the Backup Server's plain text.
fn said(body: &[u8]) -> String {
    let out = match serde_json::from_slice::<Value>(body) {
        Ok(body) => {
            let mut out = as_text(&body["message"]).trim().to_string();
            if let Some(errors) = body["errors"].as_object() {
                let each: Vec<String> = errors.iter().map(|(k, v)| format!("{k}: {}", as_text(v).trim())).collect();
                out = if out.is_empty() { each.join("; ") } else { format!("{out} ({})", each.join("; ")) };
            }
            out
        }
        Err(_) => String::from_utf8_lossy(body).split_whitespace().collect::<Vec<_>>().join(" "),
    };
    let out = out.trim();
    if out.is_empty() { String::new() } else { format!(": {}", out.chars().take(300).collect::<String>()) }
}

/// A query string from its parameters, escaped.
pub fn query(pairs: &[(&str, String)]) -> String {
    form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

/// Bytes as Proxmox's page shows them: "1.5 GiB".
pub fn bytes(n: &Value) -> String {
    let v = n.as_f64().unwrap_or(0.0);
    if v <= 0.0 {
        return "0".into();
    }
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let i = ((v.ln() / 1024f64.ln()).floor() as usize).min(units.len() - 1);
    let x = v / 1024f64.powi(i as i32);
    if x >= 10.0 || i == 0 { format!("{} {}", x.round(), units[i]) } else { format!("{x:.1} {}", units[i]) }
}

/// Seconds as "2d 3h", "3h 5m" or "5m".
pub fn duration(s: i64) -> String {
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// Unix seconds as "2026-10-12 08:00" UTC.
pub fn stamp(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "?".into())
}

/// A fraction as a percentage: 0.25 as "25%".
pub fn pct(n: &Value) -> String {
    format!("{}%", (n.as_f64().unwrap_or(0.0) * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::authority;

    #[test]
    fn the_host_header_brackets_ipv6_and_names_the_port() {
        assert_eq!(authority("pve.example.lan", 8006), "pve.example.lan:8006");
        assert_eq!(authority("10.0.0.2", 8007), "10.0.0.2:8007");
        assert_eq!(authority("fd00::5", 8006), "[fd00::5]:8006");
        assert_eq!(authority("pve.example.lan", 443), "pve.example.lan");
        assert_eq!(authority("fd00::5", 443), "[fd00::5]");
    }
}
