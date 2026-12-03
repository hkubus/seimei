//! The changes: adding, editing, pausing, resuming and deleting a monitor, and what a status page shows.
//! Each reads Kuma's monitor list before its card and again after it, and acts on the monitor by its id.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use reqwest::Url;
use serde_json::{Map, Value, json};

use seimei_core::approvals::{DETAIL, TARGET};
use seimei_core::plugins::{Session, int};
use seimei_core::util::{as_text, flag};

use crate::socket::{Pushed, Socket};
use crate::{Kuma, NO_LOGIN, hide, one_line, strip_login, untrusted};

const TYPES: [&str; 5] = ["http", "keyword", "port", "ping", "dns"];
const WEB: [&str; 2] = ["http", "keyword"];
const DNS_TYPES: [&str; 10] = ["A", "AAAA", "CAA", "CNAME", "MX", "NS", "PTR", "SOA", "SRV", "TXT"];

/// The fields a monitor takes, by our name and Kuma's, in the order a card shows them: what it checks first.
const FIELDS: [(&str, &str); 12] = [
    ("url", "url"),
    ("hostname", "hostname"),
    ("port", "port"),
    ("keyword", "keyword"),
    ("invert_keyword", "invertKeyword"),
    ("ignore_tls", "ignoreTls"),
    ("accepted_status_codes", "accepted_statuscodes"),
    ("dns_resolve_type", "dns_resolve_type"),
    ("dns_resolve_server", "dns_resolve_server"),
    ("interval", "interval"),
    ("retries", "maxretries"),
    ("description", "description"),
];

/// The fields given, checked, by our name.
type Fields = Vec<(&'static str, Value)>;

static CODES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{3}(-\d{3})?$").unwrap());

/// A one-line string of at most `max` characters, trimmed; None when it is not one.
fn short(v: &Value, max: usize) -> Option<String> {
    let s = v.as_str()?.trim();
    (!s.is_empty() && s.chars().count() <= max && !s.chars().any(|c| c.is_control())).then(|| s.to_string())
}

/// One field, as Kuma takes it.
fn check(k: &str, v: &Value) -> Result<Value, String> {
    let number = |lo: i64, hi: i64, why: &str| match int(v) {
        Ok(n) if (lo..=hi).contains(&n) => Ok(json!(n)),
        _ => Err(why.to_string()),
    };
    let boolean = || v.as_bool().map(Value::Bool).ok_or(format!("{k} is true or false"));
    let host = |why: &str| {
        short(v, 255).filter(|s| !s.contains(char::is_whitespace)).map(Value::String).ok_or(why.to_string())
    };
    match k {
        "url" => short(v, 2000)
            .filter(|s| Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some()))
            .map(Value::String)
            .ok_or("url is an http:// or https:// address".into()),
        "hostname" => host("hostname is a host's name or address"),
        "port" => number(1, 65535, "port is 1 to 65535"),
        "keyword" => short(v, 500).map(Value::String).ok_or("keyword is text on one line, 1 to 500 characters".into()),
        "invert_keyword" | "ignore_tls" => boolean(),
        "accepted_status_codes" => {
            let codes: Vec<&str> = v.as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
            let n = v.as_array().map_or(0, |a| a.len());
            if n == 0 || n > 10 || codes.len() != n || !codes.iter().all(|c| CODES.is_match(c)) {
                return Err("accepted_status_codes is a list of up to 10 codes or ranges, like \"200-299\"".into());
            }
            Ok(json!(codes))
        }
        "dns_resolve_type" => (v.as_str().filter(|t| DNS_TYPES.contains(t)).map(|t| json!(t)))
            .ok_or(format!("dns_resolve_type is one of {}", DNS_TYPES.join(", "))),
        "dns_resolve_server" => host("dns_resolve_server is a DNS server's address, like 1.1.1.1"),
        "interval" => number(20, 86400, "interval is 20 to 86400 seconds"),
        "retries" => number(0, 20, "retries is 0 to 20"),
        _ => match v.as_str() {
            Some(s) if s.chars().count() <= 500 => Ok(json!(s.trim())),
            _ => Err("description is text, up to 500 characters".into()),
        },
    }
}

fn fields(a: &Value) -> Result<Fields, String> {
    let mut out = vec![];
    for (k, _) in FIELDS {
        if !a[k].is_null() {
            out.push((k, check(k, &a[k])?));
        }
    }
    Ok(out)
}

fn get<'a>(f: &'a Fields, k: &str) -> Option<&'a Value> {
    f.iter().find(|(x, _)| *x == k).map(|(_, v)| v)
}

/// What a new monitor of this type can't go without.
fn needs(kind: &str, f: &Fields) -> Result<(), String> {
    let has = |k: &str| get(f, k).is_some();
    let web = WEB.contains(&kind);
    match () {
        _ if web && !has("url") => Err(format!("{kind} monitors need a url.")),
        _ if kind == "keyword" && !has("keyword") => Err("keyword monitors need a keyword.".into()),
        _ if !web && !has("hostname") => Err(format!("{kind} monitors need a hostname.")),
        _ if kind == "port" && !has("port") => Err("port monitors need a port.".into()),
        _ => Ok(()),
    }
}

/// The fields as a card shows them: `url "https://..."`, `interval 30`. The login in a url is not shown.
fn changes(f: &Fields) -> Vec<String> {
    (f.iter())
        .map(|(k, v)| match (*k, v.as_str()) {
            ("url", Some(u)) => match strip_login(u) {
                (u, true) => format!("url {} (its login set, not shown)", json!(u)),
                (u, false) => format!("url {}", json!(u)),
            },
            (k, _) => format!("{} {v}", k.replace('_', " ")),
        })
        .collect()
}

/// At most `n` characters of `s`, with "..." when it is cut.
fn cut(s: &str, n: usize) -> String {
    match s.chars().count() > n {
        true => format!("{}...", s.chars().take(n - 3).collect::<String>()),
        false => s.to_string(),
    }
}

/// A monitor's name as a tool gives it.
fn name(v: &Value) -> Result<Option<String>, String> {
    if v.is_null() {
        return Ok(None);
    }
    short(v, 150).map(Some).ok_or("name is what the user sees in Kuma: one line, 1 to 150 characters".into())
}

/// A monitor as a tool names it: its name, or its id as "#12".
fn reference(v: &Value) -> Result<String, String> {
    short(v, 200).ok_or("monitor is a monitor's name, or its id as \"#12\" when names repeat".into())
}

/// What a monitor checks, as Kuma's list has it.
fn at(m: &Value) -> String {
    let url = as_text(&m["url"]);
    if !url.is_empty() && url != "https://" && url != "http://" {
        return one_line(&hide(&url));
    }
    one_line(&as_text(&m["hostname"]))
}

/// `"Jellyfin" (#3, https://jf.home)`: which monitor a card is about, each part short and the name quoted as JSON.
fn label(m: &Value) -> String {
    let at = Some(at(m)).filter(|a| !a.is_empty()).map(|a| format!(", {}", cut(&a, 100))).unwrap_or_default();
    format!("{} (#{}{at})", json!(cut(&one_line(&as_text(&m["name"])), 80)), m["id"])
}

/// The monitor `r` names in Kuma's list.
fn find(p: &Pushed, r: &str) -> Result<Value, String> {
    let hits: Vec<&Value> = match r.strip_prefix('#').and_then(|d| d.parse::<i64>().ok()) {
        Some(id) => p.monitors.get(&id).into_iter().collect(),
        None => (p.monitors.values()).filter(|m| as_text(&m["name"]).to_lowercase() == r.to_lowercase()).collect(),
    };
    match hits.as_slice() {
        [] if r.starts_with('#') => Err(format!("Kuma has no monitor {r}. uptimekuma_monitors lists them all.")),
        [] => Err(format!("No monitor named \"{r}\". uptimekuma_monitors lists them all.")),
        [m] => Ok((*m).clone()),
        all => {
            let each: Vec<String> = (all.iter().take(10))
                .map(|m| {
                    format!("#{} {} {}", m["id"], one_line(&as_text(&m["type"])), cut(&at(m), 100)).trim().to_string()
                })
                .collect();
            Err(untrusted(format!(
                "{} monitors are named {}: {}. Name one by its id, as \"#{}\".",
                all.len(),
                json!(one_line(&as_text(&all[0]["name"]))),
                each.join(", "),
                all[0]["id"]
            )))
        }
    }
}

/// What a new monitor gets: what Kuma 1.23's form sends, and 2.x's fields too once Kuma says it is 2.x.
fn new_monitor(p: &Pushed, kind: &str, name: &str, f: &Fields) -> Value {
    let interval = get(f, "interval").and_then(|v| v.as_i64()).unwrap_or(60);
    let notifications: Map<String, Value> =
        (p.notifications.iter()).filter(|n| flag(&n["isDefault"])).map(|n| (as_text(&n["id"]), json!(true))).collect();
    let proxy = p.proxies.iter().find(|x| flag(&x["default"])).map(|x| x["id"].clone()).unwrap_or(Value::Null);
    let web = WEB.contains(&kind);
    let mut m = json!({
        "type": kind,
        "name": name,
        "parent": null,
        "url": "https://",
        "method": "GET",
        "interval": interval,
        "retryInterval": interval,
        "resendInterval": 0,
        "maxretries": 0,
        "timeout": (if kind == "ping" { 10 } else { 48 }).min(interval * 4 / 5),
        "notificationIDList": notifications,
        "ignoreTls": false,
        "upsideDown": false,
        "packetSize": 56,
        "expiryNotification": false,
        "maxredirects": 10,
        "accepted_statuscodes": ["200-299"],
        "dns_resolve_type": "A",
        "dns_resolve_server": "1.1.1.1",
        "docker_container": "",
        "docker_host": null,
        "proxyId": proxy,
        "mqttUsername": "",
        "mqttPassword": "",
        "mqttTopic": "",
        "mqttSuccessMessage": "",
        "authMethod": null,
        "oauth_auth_method": "client_secret_basic",
        "httpBodyEncoding": if web { json!("json") } else { Value::Null },
        "kafkaProducerBrokers": [],
        "kafkaProducerSaslOptions": {"mechanism": "None"},
        "kafkaProducerSsl": false,
        "kafkaProducerAllowAutoTopicCreation": false,
        "gamedigGivenPortOnly": true,
    });
    // A field Kuma has no column for fails the whole add, so 2.x's wait until the version is known.
    if p.version.chars().next().is_some_and(|c| ('2'..='9').contains(&c)) && p.version[1..].starts_with('.') {
        let more = json!({
            "ipFamily": null,
            "mqttWebsocketPath": "",
            "mqttCheckType": "keyword",
            "cacheBust": false,
            "remote_browser": null,
            "rabbitmqNodes": [],
            "rabbitmqUsername": "",
            "rabbitmqPassword": "",
            "conditions": [],
            "ping_count": 3,
            "ping_numeric": true,
            "ping_per_request_timeout": 2,
        });
        for (k, v) in more.as_object().into_iter().flatten() {
            m[k] = v.clone();
        }
    }
    if kind == "dns" {
        m["port"] = json!(53);
    }
    for (ours, kuma) in FIELDS {
        if let Some(v) = get(f, ours) {
            m[kuma] = v.clone();
        }
    }
    m
}

/// A status page's sections, which only its public API gives, as saveStatusPage takes them back.
fn sections(page: &Value) -> Vec<Value> {
    let keep = |from: &Value, keys: &[&str]| -> Value {
        let o: Map<String, Value> =
            keys.iter().filter_map(|k| from.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        Value::Object(o)
    };
    (page["publicGroupList"].as_array().into_iter().flatten())
        .map(|g| {
            let list: Vec<Value> =
                g["monitorList"].as_array().into_iter().flatten().map(|m| keep(m, &["id", "sendUrl", "url"])).collect();
            let mut g = keep(g, &["id", "name"]);
            g["monitorList"] = json!(list);
            g
        })
        .collect()
}

/// What saving a status page would change.
struct Plan {
    config: Value,
    groups: Vec<Value>,
    /// The section the new ones go in, and whether the save makes it.
    section: String,
    new: bool,
    fresh: Vec<Value>,
    off: Vec<Value>,
}

impl Plan {
    /// What its card shows: the monitors it adds and takes off, and where.
    fn shown(&self) -> (Vec<i64>, Vec<i64>, &str, bool) {
        (ids(&self.fresh), ids(&self.off), &self.section, self.new)
    }
}

fn ids(list: &[Value]) -> Vec<i64> {
    list.iter().filter_map(|m| m["id"].as_i64()).collect()
}

fn names(list: &[Value]) -> String {
    list.iter().map(|m| one_line(&as_text(&m["name"]))).collect::<Vec<_>>().join(", ")
}

impl Kuma {
    fn tls(&self) -> Result<native_tls::TlsConnector, String> {
        if let Some(c) = self.tls.get() {
            return Ok(c.clone());
        }
        let mut b = native_tls::TlsConnector::builder();
        if let Some(ca) = &self.ca_file {
            let pem = std::fs::read(ca).map_err(|e| format!("ca_file {ca}: {e}"))?;
            for c in native_tls::Certificate::stack_from_pem(&pem).map_err(|e| format!("ca_file {ca}: {e}"))? {
                b.add_root_certificate(c);
            }
        }
        let built = b.build().map_err(|e| e.to_string())?;
        Ok(self.tls.get_or_init(|| built).clone())
    }

    /// The logged-in socket, opened again when it closed or sat idle.
    async fn socket(&self) -> Result<Arc<Socket>, String> {
        let Some((user, password)) = &self.login else { return Err(NO_LOGIN.into()) };
        let mut held = self.socket.lock().await;
        if let Some(s) = held.as_ref().filter(|s| s.fresh()) {
            return Ok(s.clone());
        }
        *held = None;
        let s = Arc::new(Socket::connect(&self.ws, self.tls()?, user, password, self.wait).await?);
        *held = Some(s.clone());
        Ok(s)
    }

    /// The socket, with Kuma's monitor list as it is now.
    async fn listed(&self) -> Result<Arc<Socket>, String> {
        let s = self.socket().await?;
        s.emit("getMonitorList", vec![]).await?;
        Ok(s)
    }

    /// The monitor with this id, after a card: refused when it went meanwhile.
    async fn again(&self, id: &Value) -> Result<(Arc<Socket>, Value), String> {
        let s = self.listed().await?;
        let m = s.pushed.lock().unwrap().monitors.get(&id.as_i64().unwrap_or(-1)).cloned();
        let m = m.ok_or(format!("Monitor #{id} is gone from Kuma: it was deleted while the card waited."))?;
        Ok((s, m))
    }

    /// Asks the user; Ok only when they approve. A card too long to show whole is refused before anyone is asked.
    async fn ask(session: &dyn Session, target: String, detail: String) -> Result<(), String> {
        if target.chars().count() > TARGET || detail.chars().count() > DETAIL {
            return Err("Uptime Kuma was not changed: the card could not show all of it. Change fewer monitors at once, or give shorter values.".into());
        }
        let card = json!({"action": "plugin", "target": target, "detail": detail});
        let outcome = session.card(card).await.map_err(|e| format!("Uptime Kuma was not changed: {e}"))?;
        if outcome != "approved" {
            return Err(format!("Uptime Kuma was not changed: the card was {outcome}."));
        }
        Ok(())
    }

    fn same_name(s: &Socket, name: &str) -> Result<(), String> {
        let p = s.pushed.lock().unwrap();
        match p.monitors.values().find(|m| as_text(&m["name"]).to_lowercase() == name.to_lowercase()) {
            Some(m) => Err(untrusted(format!(
                "Kuma already has a monitor named {} (#{}). uptimekuma_edit_monitor changes it.",
                json!(one_line(&as_text(&m["name"]))),
                m["id"]
            ))),
            None => Ok(()),
        }
    }

    pub(crate) async fn add(&self, a: &Value, session: &dyn Session) -> Result<String, String> {
        self.login.as_ref().ok_or(NO_LOGIN)?;
        let kind = as_text(&a["type"]);
        if !TYPES.contains(&kind.as_str()) {
            return Err("type is http, keyword, port, ping or dns".into());
        }
        let name = name(&a["name"])?.ok_or("name is what the user sees in Kuma: one line, 1 to 150 characters")?;
        let f = fields(a)?;
        needs(&kind, &f)?;
        Kuma::same_name(&*self.listed().await?, &name)?;
        let detail = format!("{}.", changes(&f).join(", "));
        Kuma::ask(session, format!("add {kind} monitor {}", json!(name)), detail).await?;
        let s = self.listed().await?;
        Kuma::same_name(&s, &name)?;
        let body = new_monitor(&s.pushed.lock().unwrap(), &kind, &name, &f);
        let r = s.emit("add", vec![body]).await?;
        let every = get(&f, "interval").map_or("60".into(), |v| v.to_string());
        Ok(format!("Added {name} (#{}). Kuma checks it every {every} s.", as_text(&r["monitorID"])))
    }

    pub(crate) async fn edit(&self, a: &Value, session: &dyn Session) -> Result<String, String> {
        self.login.as_ref().ok_or(NO_LOGIN)?;
        let r = reference(&a["monitor"])?;
        let new_name = name(&a["name"])?;
        let f = fields(a)?;
        if new_name.is_none() && f.is_empty() {
            return Err("Give at least one field to change.".into());
        }
        let m = find(&self.listed().await?.pushed.lock().unwrap(), &r)?;
        let mut shown: Vec<String> = new_name.iter().map(|n| format!("name {}", json!(n))).collect();
        shown.extend(changes(&f));
        // Every field comes before the monitor, so a long name or url can't push one that silences alerts off the push.
        let mut what: Vec<String> = new_name.iter().map(|_| "name".to_string()).collect();
        what.extend(f.iter().map(|(k, _)| k.replace('_', " ")));
        let target = format!("change {} of monitor {}", what.join(", "), label(&m));
        Kuma::ask(session, target, format!("{}.", shown.join(", "))).await?;
        let (s, _) = self.again(&m["id"]).await?;
        let old = s.emit("getMonitor", vec![m["id"].clone()]).await?["monitor"].clone();
        if !old.is_object() {
            return Err(format!("Uptime Kuma gave no monitor #{}.", m["id"]));
        }
        let mut next = old.clone();
        if let Some(n) = &new_name {
            next["name"] = json!(n);
        }
        for (ours, kuma) in FIELDS {
            if let Some(v) = get(&f, ours) {
                next[kuma] = v.clone();
            }
        }
        if let Some(every) = get(&f, "interval").and_then(|v| v.as_i64()) {
            // As Kuma's form does: a retry interval that went with the interval follows it.
            if old["retryInterval"] == old["interval"] {
                next["retryInterval"] = json!(every);
            }
            let timeout = old["timeout"].as_f64().or(as_text(&old["timeout"]).parse().ok()).unwrap_or(0.0);
            if timeout >= every as f64 {
                next["timeout"] = json!(every * 4 / 5);
            }
        }
        s.emit("editMonitor", vec![next.clone()]).await?;
        Ok(untrusted(format!("Changed {}.", one_line(&as_text(&next["name"])))))
    }

    pub(crate) async fn toggle(&self, a: &Value, session: &dyn Session, pause: bool) -> Result<String, String> {
        self.login.as_ref().ok_or(NO_LOGIN)?;
        let r = reference(&a["monitor"])?;
        let m = find(&self.listed().await?.pushed.lock().unwrap(), &r)?;
        let name = one_line(&as_text(&m["name"]));
        if !m["active"].is_null() && flag(&m["active"]) != pause {
            return Ok(untrusted(format!("{name} is already {}.", if pause { "paused" } else { "running" })));
        }
        let (verb, detail) = if pause {
            ("pause", "Kuma won't check it or alert on it until it is resumed.")
        } else {
            ("resume", "Kuma checks it and alerts on it again.")
        };
        Kuma::ask(session, format!("{verb} monitor {}", label(&m)), detail.into()).await?;
        let (s, _) = self.again(&m["id"]).await?;
        s.emit(if pause { "pauseMonitor" } else { "resumeMonitor" }, vec![m["id"].clone()]).await?;
        Ok(untrusted(format!("{} {name}.", if pause { "Paused" } else { "Resumed" })))
    }

    pub(crate) async fn delete(&self, a: &Value, session: &dyn Session) -> Result<String, String> {
        self.login.as_ref().ok_or(NO_LOGIN)?;
        let r = reference(&a["monitor"])?;
        let s = self.listed().await?;
        let (m, children) = {
            let p = s.pushed.lock().unwrap();
            let m = find(&p, &r)?;
            (m.clone(), p.monitors.values().filter(|c| c["parent"] == m["id"]).count())
        };
        let mut detail =
            "Deletes it and all its history from Uptime Kuma. It can't be undone; pausing keeps the history."
                .to_string();
        if m["type"] == "group" && children > 0 {
            detail += &format!(" It is a group: its {children} monitors stay, outside any group.");
        }
        Kuma::ask(session, format!("delete monitor {}", label(&m)), detail).await?;
        let (s, _) = self.again(&m["id"]).await?;
        // Without deleteChildren: Kuma 2 deletes a group's monitors only when it is true.
        s.emit("deleteMonitor", vec![m["id"].clone()]).await?;
        Ok(untrusted(format!("Deleted {}.", one_line(&as_text(&m["name"])))))
    }

    /// The page's config and sections now, and what adding `adding` and taking off `removing` changes.
    async fn plan(
        &self,
        s: &Socket,
        slug: &str,
        adding: &[Value],
        removing: &[i64],
        group: Option<&str>,
    ) -> Result<Plan, String> {
        let config = match s.emit("getStatusPage", vec![json!(slug)]).await {
            Ok(r) => r["config"].clone(),
            Err(e) if e.contains("No slug") => {
                let known: Vec<String> = s.pushed.lock().unwrap().pages.iter().map(|p| as_text(&p["slug"])).collect();
                return Err(match known.is_empty() {
                    true => format!("No status page \"{slug}\"."),
                    false => untrusted(format!("No status page \"{slug}\". Kuma has {}.", one_line(&known.join(", ")))),
                });
            }
            Err(e) => return Err(e),
        };
        let req = self.http.get(format!("{}/api/status-page/{slug}", self.base));
        let (status, body) = self.fetch(req, self.wait).await?;
        if !(200..300).contains(&status) {
            return Err(format!("Uptime Kuma said {status} for status page {slug}."));
        }
        let page: Value =
            serde_json::from_str(&body).map_err(|_| format!("Uptime Kuma's status page {slug} is not JSON."))?;
        let mut groups = sections(&page);
        // A defence: Kuma may serve the sections from its cache, so one may still list a monitor that is gone.
        let all = s.pushed.lock().unwrap().monitors.clone();
        for g in &mut groups {
            g["monitorList"]
                .as_array_mut()
                .unwrap()
                .retain(|m| m["id"].as_i64().is_some_and(|id| all.contains_key(&id)));
        }
        let was: HashSet<i64> = groups.iter().flat_map(|g| ids(g["monitorList"].as_array().unwrap())).collect();
        for g in &mut groups {
            g["monitorList"]
                .as_array_mut()
                .unwrap()
                .retain(|m| !m["id"].as_i64().is_some_and(|id| removing.contains(&id)));
        }
        let mut seen = HashSet::new();
        let fresh: Vec<Value> = (adding.iter())
            .filter(|m| m["id"].as_i64().is_some_and(|id| !was.contains(&id) && seen.insert(id)))
            .cloned()
            .collect();
        let wanted = |g: &Value| group.is_none_or(|w| as_text(&g["name"]).to_lowercase() == w.to_lowercase());
        // The section the new ones go in: the one named, or the first, or a new one.
        let (i, new) = match groups.iter().position(wanted) {
            Some(i) => (i, false),
            None => {
                groups.push(json!({"name": group.unwrap_or("Services"), "monitorList": []}));
                (groups.len() - 1, true)
            }
        };
        let section = one_line(&as_text(&groups[i]["name"]));
        if !fresh.is_empty() {
            let list = groups[i]["monitorList"].as_array_mut().unwrap();
            list.extend(fresh.iter().map(|m| json!({"id": m["id"]})));
        } else if new {
            groups.pop();
        }
        let off: Vec<Value> =
            (removing.iter()).filter(|id| was.contains(id)).filter_map(|id| all.get(id).cloned()).collect();
        Ok(Plan { config, groups, section, new: new && !fresh.is_empty(), fresh, off })
    }

    pub(crate) async fn status_page(&self, a: &Value, session: &dyn Session) -> Result<String, String> {
        self.login.as_ref().ok_or(NO_LOGIN)?;
        let slug = as_text(&a["slug"]).trim().to_string();
        if slug.is_empty() || slug.len() > 100 || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("slug is the status page's slug, as in /status/<slug>".into());
        }
        let refs = |k: &str| -> Result<Vec<String>, String> {
            match &a[k] {
                Value::Null => Ok(vec![]),
                Value::Array(l) if l.len() <= 100 => l.iter().map(reference).collect(),
                _ => Err(format!("{k} is a list of up to 100 monitors")),
            }
        };
        let (add, remove) = (refs("add")?, refs("remove")?);
        if add.is_empty() && remove.is_empty() {
            return Err("Give monitors to add or remove.".into());
        }
        let group = match &a["group"] {
            Value::Null => None,
            v => Some(short(v, 100).ok_or("group is a section's name, 1 to 100 characters")?),
        };
        let s = self.listed().await?;
        let (adding, removing) = {
            let p = s.pushed.lock().unwrap();
            let adding: Vec<Value> = add.iter().map(|r| find(&p, r)).collect::<Result<_, _>>()?;
            let removing: Vec<Value> = remove.iter().map(|r| find(&p, r)).collect::<Result<_, _>>()?;
            (adding, ids(&removing))
        };
        let plan = self.plan(&s, &slug, &adding, &removing, group.as_deref()).await?;
        if plan.fresh.is_empty() && plan.off.is_empty() {
            return Ok(format!("Status page {slug} already had that."));
        }
        let (mut parts, mut counts) = (vec![], vec![]);
        if !plan.fresh.is_empty() {
            let each: Vec<String> = plan.fresh.iter().map(label).collect();
            let section = json!(cut(&plan.section, 100));
            let under = if plan.new { format!("under a new section {section}") } else { format!("under {section}") };
            parts.push(format!("adds {} {under}", each.join(", ")));
            counts.push(format!("add {}", plan.fresh.len()));
        }
        if !plan.off.is_empty() {
            parts.push(format!("takes off {}", plan.off.iter().map(label).collect::<Vec<_>>().join(", ")));
            counts.push(format!("take off {}", plan.off.len()));
        }
        let detail = format!("{}. Whoever can open the page sees what is on it.", parts.join("; "));
        Kuma::ask(session, format!("change status page {slug}: {}", counts.join(", ")), detail).await?;

        // Only what the card showed: a monitor that came or went on the page meanwhile is not saved unseen.
        let s = self.listed().await?;
        let adding: Vec<Value> = {
            let p = s.pushed.lock().unwrap();
            let mut adding = vec![];
            for id in ids(&plan.fresh) {
                let gone = format!("Monitor #{id} is gone from Kuma: it was deleted while the card waited.");
                adding.push(p.monitors.get(&id).cloned().ok_or(gone)?);
            }
            adding
        };
        let shown = plan.shown();
        let (seen_fresh, seen_off, seen_section, seen_new) = (shown.0, shown.1, shown.2.to_string(), shown.3);
        let plan = self.plan(&s, &slug, &adding, &seen_off, group.as_deref()).await?;
        if plan.shown() != (seen_fresh, seen_off, seen_section.as_str(), seen_new) {
            return Err(format!(
                "Uptime Kuma was not changed: status page {slug} changed while the card waited. Ask again to see it as it is now."
            ));
        }
        let icon = as_text(&plan.config["icon"]);
        s.emit("saveStatusPage", vec![json!(slug), plan.config.clone(), json!(icon), json!(plan.groups)]).await?;
        let mut done = vec![];
        if !plan.fresh.is_empty() {
            done.push(format!("added {}", names(&plan.fresh)));
        }
        if !plan.off.is_empty() {
            done.push(format!("took off {}", names(&plan.off)));
        }
        Ok(untrusted(format!("On status page {slug}: {}.", done.join("; "))))
    }
}
