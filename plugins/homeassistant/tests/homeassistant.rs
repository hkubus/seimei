//! tests/cases.json against a fake Home Assistant: each tool's text, which calls get a card, and the ha_state trigger.
//! The fake answers like Home Assistant's REST API and keeps every request, so a test sees what reached it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use seimei_core::plugins::{Builtin, Fut, Session};
use seimei_plugin_homeassistant::PLUGIN;
use serde_json::{Value, json};

fn cases() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// A Home Assistant on a local port, with the token "tok".
struct Fake {
    url: String,
    house: Arc<House>,
}

/// What the fake holds, and every request it got.
struct House {
    states: Mutex<Value>,
    history: Value,
    seen: Mutex<Vec<Value>>,
    /// GET /api/states fails, as when Home Assistant starts up.
    down: AtomicBool,
}

impl Fake {
    fn start(states: Value, history: Value) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let house = Arc::new(House {
            states: Mutex::new(states),
            history,
            seen: Mutex::default(),
            down: AtomicBool::new(false),
        });
        let h = house.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let h = h.clone();
                std::thread::spawn(move || serve(conn, &h));
            }
        });
        Fake { url, house }
    }

    fn requests(&self) -> Vec<Value> {
        self.house.seen.lock().unwrap().clone()
    }

    fn posts(&self) -> Vec<Value> {
        self.requests().into_iter().filter(|r| r["method"] == "POST").collect()
    }

    /// Sets one field of an entity, as a change in the house would.
    fn set(&self, id: &str, field: &str, value: Value) {
        let mut states = self.house.states.lock().unwrap();
        let s = states.as_array_mut().unwrap().iter_mut().find(|s| s["entity_id"] == id).unwrap();
        s[field] = value;
    }
}

/// One request: read it, keep it, answer it and close.
fn serve(conn: TcpStream, house: &House) {
    let mut rd = BufReader::new(&conn);
    let mut line = String::new();
    rd.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let (mut auth, mut len) = (String::new(), 0);
    loop {
        let mut h = String::new();
        if rd.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap_or(("", ""));
        match k.to_lowercase().as_str() {
            "authorization" => auth = v.trim().to_string(),
            "content-length" => len = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut body = vec![0; len];
    rd.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let path = path.strip_prefix("/api").unwrap_or("").to_string();
    house
        .seen
        .lock()
        .unwrap()
        .push(json!({"method": method, "path": path, "target": target, "auth": auth, "body": body}));
    let (status, reply) = answer(&method, &path, query, &auth, house);
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        reply.len()
    );
    let _ = (&conn).write_all((head + &reply).as_bytes());
}

fn answer(method: &str, path: &str, query: &str, auth: &str, house: &House) -> (u16, String) {
    if auth != "Bearer tok" {
        return (401, "401: Unauthorized".into());
    }
    let states = house.states.lock().unwrap();
    if method == "GET" && path == "/states" {
        if house.down.load(Ordering::SeqCst) {
            return (500, json!({"message": "Home Assistant is starting"}).to_string());
        }
        return (200, states.to_string());
    }
    if let Some(id) = path.strip_prefix("/states/") {
        return match states.as_array().unwrap().iter().find(|s| s["entity_id"] == id) {
            Some(s) => (200, s.to_string()),
            None => (404, json!({"message": "Entity not found."}).to_string()),
        };
    }
    // As Home Assistant does: a time it can read, filter_entity_id, and the runs of those entities only.
    if let Some(start) = path.strip_prefix("/history/period/") {
        if chrono::DateTime::parse_from_rfc3339(start).is_err() {
            return (400, json!({"message": "Invalid datetime"}).to_string());
        }
        let params: Vec<(&str, &str)> = query.split('&').map(|p| p.split_once('=').unwrap_or((p, ""))).collect();
        let Some((_, ids)) = params.iter().find(|(k, _)| *k == "filter_entity_id") else {
            return (400, json!({"message": "filter_entity_id is missing"}).to_string());
        };
        let ids: Vec<&str> = ids.split(',').collect();
        let runs = house.history.as_array().unwrap().iter();
        let runs: Vec<&Value> = runs.filter(|r| ids.contains(&r[0]["entity_id"].as_str().unwrap_or(""))).collect();
        return (200, json!(runs).to_string());
    }
    if method == "POST" && path == "/services/light/turn_on" {
        let kitchen = states.as_array().unwrap().iter().find(|s| s["entity_id"] == "light.kitchen").unwrap();
        return (200, json!([kitchen]).to_string());
    }
    if method == "POST" && path == "/services/homeassistant/update_entity" {
        return (200, states.to_string());
    }
    if method == "POST" && path.starts_with("/services/") {
        return (200, "[]".into());
    }
    (400, json!({"message": "Service not found."}).to_string())
}

/// The user: answers every card the same way, and keeps the cards.
/// An outcome of "error" stands for a card that could not be shown.
struct User {
    outcome: &'static str,
    cards: Mutex<Vec<Value>>,
}

impl User {
    fn answers(outcome: &'static str) -> User {
        User { outcome, cards: Mutex::default() }
    }
}

impl Session for User {
    fn state(&self) -> &Path {
        Path::new("/nonexistent")
    }

    fn card(&self, what: Value) -> Fut<'_, Result<String, String>> {
        self.cards.lock().unwrap().push(what);
        Box::pin(async move {
            match self.outcome {
                "error" => Err("no one to ask".into()),
                o => Ok(o.to_string()),
            }
        })
    }
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("seimei-ha-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The plugin as config makes it, with access = ["switch.gate"].
fn plugin(dir: &Path, url: &str, token: &str) -> Arc<dyn Builtin> {
    let file = dir.join(format!("token-{token}"));
    std::fs::write(&file, format!("{token}\n")).unwrap();
    let cfg = format!("url = \"{url}/\"\ntoken_file = \"{}\"\naccess = [\"Switch.Gate\"]", file.display());
    (PLUGIN.make)(&cfg.parse().unwrap(), dir).unwrap_or_else(|e| panic!("{e}"))
}

fn said(r: &Value) -> (String, bool) {
    (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"] == true)
}

#[tokio::test(flavor = "multi_thread")]
async fn homeassistant_cases() {
    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("cases");
    let ha = plugin(&dir, &fake.url, "tok");
    let (mut fails, mut total) = (vec![], 0);

    for c in doc["texts"].as_array().unwrap() {
        total += 1;
        let got = said(&ha.call(c["tool"].as_str().unwrap(), &c["args"], &User::answers("approved")).await);
        if got != (c["want"].as_str().unwrap().to_string(), c["error"] == true) {
            fails.push(format!("{}: {got:?}", c["name"]));
        }
    }

    // Every card is denied: a carded call must not reach Home Assistant, and one without a card must.
    for c in doc["cards"].as_array().unwrap() {
        total += 1;
        fake.house.seen.lock().unwrap().clear();
        let user = User::answers("denied");
        let (t, err) = said(&ha.call("ha_call_service", &c["call"], &user).await);
        let cards = user.cards.lock().unwrap().clone();
        let posted = fake.posts().len();
        let ok = if c["card"] == true {
            cards.len() == 1 && posted == 0 && err && t == "Home Assistant was not called: the card was denied."
        } else {
            cards.is_empty() && posted == 1 && !err
        };
        let shown = c
            .get("target")
            .is_none_or(|want| cards.first().is_some_and(|got| got["target"] == *want && got["detail"] == c["detail"]));
        if !ok || !shown {
            fails.push(format!("card {}: {cards:?}, {posted} posts, {t}", c["call"]));
        }
    }

    for c in doc["triggers"].as_array().unwrap() {
        total += 1;
        let ok = ha.check_trigger("ha_state", c["target"].as_str().unwrap()).is_ok();
        if ok != (c["ok"] == true) {
            fails.push(format!("trigger {}: {ok}", c["target"]));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    for f in &fails {
        eprintln!("FAIL {f}");
    }
    assert!(fails.is_empty(), "cases.json: {} of {total} failed", fails.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_shows_the_call_and_runs_it_once_approved() {
    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("card");
    let ha = plugin(&dir, &fake.url, "tok");

    let user = User::answers("approved");
    let unlock = json!({"domain": "lock", "service": "unlock", "entity_id": "lock.front_door"});
    assert_eq!(
        said(&ha.call("ha_call_service", &unlock, &user).await),
        ("Called lock.unlock; no states changed (yet).".into(), false)
    );
    let cards = user.cards.lock().unwrap().clone();
    assert_eq!(
        cards,
        [json!({"action": "plugin", "target": "call lock.unlock on lock.front_door",
                "detail": "Locking or unlocking changes who can get in."})]
    );
    let posts = fake.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["path"], "/services/lock/unlock");
    assert_eq!(posts[0]["auth"], "Bearer tok");
    assert_eq!(posts[0]["body"], json!({"entity_id": "lock.front_door"}));

    // The card shows the service's fields; the call sends them with the entity.
    let purge = json!({"domain": "recorder", "service": "purge", "data": {"keep_days": 1}});
    ha.call("ha_call_service", &purge, &user).await;
    assert_eq!(user.cards.lock().unwrap()[1]["detail"], "It deletes recorded history.\nkeep_days: 1");
    let light =
        json!({"domain": "light", "service": "turn_on", "entity_id": "light.kitchen", "data": {"brightness_pct": 40}});
    ha.call("ha_call_service", &light, &user).await;
    assert_eq!(fake.posts()[2]["body"], json!({"brightness_pct": 40, "entity_id": "light.kitchen"}));

    // A group is read as it is at each call: one that now holds the lock gets a card.
    let downstairs = json!({"domain": "light", "service": "turn_on", "entity_id": "light.downstairs"});
    let quiet = User::answers("denied");
    ha.call("ha_call_service", &downstairs, &quiet).await;
    assert!(quiet.cards.lock().unwrap().is_empty());
    fake.set("light.downstairs", "attributes", json!({"entity_id": ["light.hall", "lock.front_door"]}));
    let (t, err) = said(&ha.call("ha_call_service", &downstairs, &quiet).await);
    assert!(err, "{t}");
    assert_eq!(
        quiet.cards.lock().unwrap()[0]["detail"],
        "It reaches lock.front_door. Locking or unlocking changes who can get in."
    );
    assert_eq!(fake.posts().len(), 4, "the denied call did not run");

    // Nothing listening: the error says why, and never the url.
    let gone = plugin(&dir, "http://127.0.0.1:9", "tok");
    let (t, err) = said(&gone.call("ha_states", &json!({}), &user).await);
    assert!(err && t.starts_with("Cannot reach Home Assistant: error sending request: "), "{t}");
    assert!(t.contains("Connection refused") && !t.contains("127.0.0.1"), "{t}");

    // A wrong token: Home Assistant's own words.
    let wrong = plugin(&dir, &fake.url, "nope");
    let got = said(&wrong.call("ha_states", &json!({}), &user).await);
    assert_eq!(got, ("Home Assistant said 401: 401: Unauthorized".into(), true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_names_the_lock_and_hides_the_code() {
    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("code");
    let ha = plugin(&dir, &fake.url, "tok");

    // A long field first must not push the lock off the card, and the code never shows.
    let code = "1".repeat(6000);
    let unlock = json!({"domain": "lock", "service": "unlock", "data": {"code": code, "entity_id": "lock.back_door"}});
    let user = User::answers("approved");
    assert!(!said(&ha.call("ha_call_service", &unlock, &user).await).1);
    assert_eq!(
        user.cards.lock().unwrap()[0],
        json!({"action": "plugin", "target": "call lock.unlock on lock.back_door",
               "detail": "Locking or unlocking changes who can get in.\ncode: (set, not shown)"})
    );
    assert_eq!(
        fake.posts()[0]["body"],
        json!({"code": code, "entity_id": "lock.back_door"}),
        "the call still sends it"
    );

    // A long value is cut on the card, and a secret inside a field is hidden too.
    let long = "a".repeat(1500);
    let note = json!({"domain": "notify", "service": "mobile_app_phone",
                      "data": {"message": long, "data": {"tag": "x", "api_key": "k"}}});
    ha.call("ha_call_service", &note, &user).await;
    let detail = user.cards.lock().unwrap()[1]["detail"].as_str().unwrap().to_string();
    let lines: Vec<&str> = detail.lines().collect();
    assert_eq!(lines[0], "It sends a message, which can reach anyone.");
    assert_eq!(lines[1], format!("message: {}... (1500 characters in all)", "a".repeat(1000)));
    assert_eq!(lines[2], r#"data: {"tag":"x","api_key":"(set, not shown)"}"#);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_approved_card_calls_home_assistant() {
    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("outcomes");
    let ha = plugin(&dir, &fake.url, "tok");
    let unlock = json!({"domain": "lock", "service": "unlock", "entity_id": "lock.front_door"});
    for (outcome, want) in [
        ("expired", "Home Assistant was not called: the card was expired."),
        ("cancelled", "Home Assistant was not called: the card was cancelled."),
        ("restart", "Home Assistant was not called: the card was restart."),
        ("error", "Home Assistant was not called: no one to ask"),
    ] {
        let user = User::answers(outcome);
        assert_eq!(said(&ha.call("ha_call_service", &unlock, &user).await), (want.into(), true));
        assert_eq!(user.cards.lock().unwrap().len(), 1);
    }
    assert!(fake.posts().is_empty());

    // Without the states the groups are not known: the call is refused, card or not.
    fake.house.down.store(true, Ordering::SeqCst);
    let porch = json!({"domain": "switch", "service": "turn_on", "entity_id": "switch.porch"});
    let user = User::answers("approved");
    let got = said(&ha.call("ha_call_service", &porch, &user).await);
    assert_eq!(got, ("Home Assistant said 500: Home Assistant is starting".into(), true));
    assert!(user.cards.lock().unwrap().is_empty());
    assert!(fake.posts().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn history_asks_for_its_entities_since_hours_ago() {
    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("history");
    let ha = plugin(&dir, &fake.url, "tok");
    let ask = json!({"entity_id": ["light.hall", "sensor.pixel_notification"], "hours": 5});
    let (t, err) = said(&ha.call("ha_history", &ask, &User::answers("denied")).await);
    assert!(!err && t.starts_with("sensor.pixel_notification (2 states):"), "{t}");
    let target = fake.requests()[0]["target"].as_str().unwrap().to_string();
    let (start, query) = target.strip_prefix("/api/history/period/").unwrap().split_once('?').unwrap();
    assert_eq!(query, "filter_entity_id=light.hall,sensor.pixel_notification&minimal_response&no_attributes");
    let ago = chrono::Utc::now() - chrono::DateTime::parse_from_rfc3339(start).unwrap().to_utc();
    assert!((ago - chrono::Duration::hours(5)).num_seconds().abs() < 60, "{start}");

    let (t, _) = said(&ha.call("ha_history", &json!({"entity_id": "light.hall"}), &User::answers("denied")).await);
    assert_eq!(t, "No history for light.hall in the last 24 hours.");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn caps_keep_results_short() {
    let state =
        |id: String| json!({"entity_id": id, "state": "1", "attributes": {}, "last_changed": "2026-10-12T08:00:00Z"});
    let mut states: Vec<Value> = (0..301).map(|n| state(format!("sensor.s{n:03}"))).collect();
    states[0]["attributes"] = json!({"note": "x".repeat(5000)});
    let run: Vec<Value> = (0..201)
        .map(|n| json!({"entity_id": "sensor.s001", "state": n.to_string(), "last_changed": "2026-10-12T08:00:00Z"}))
        .collect();
    let fake = Fake::start(json!(states), json!([run]));
    let dir = scratch("caps");
    let ha = plugin(&dir, &fake.url, "tok");
    let user = User::answers("approved");

    let (t, _) = said(&ha.call("ha_states", &json!({}), &user).await);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines.len(), 301);
    assert_eq!(lines[300], "...and 1 more; narrow it down with domain or search.");

    let (t, _) = said(&ha.call("ha_entity", &json!({"entity_id": "sensor.s000"}), &user).await);
    let attrs = t.lines().last().unwrap().strip_prefix("Attributes: ").unwrap();
    assert_eq!(attrs.chars().count(), 4000 + "... (cut)".len());
    assert!(attrs.ends_with("... (cut)"));

    let (t, _) = said(&ha.call("ha_history", &json!({"entity_id": "sensor.s001"}), &user).await);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines[..2], ["sensor.s001 (201 states):", "  ...1 earlier ones left out"]);
    assert_eq!(lines.len(), 2 + 200);
    assert_eq!(lines[2], "  2026-10-12 08:00 1");

    // homeassistant.* gets a card; this one is approved, and Home Assistant answers with every state.
    let update = json!({"domain": "homeassistant", "service": "update_entity", "entity_id": "sensor.s000"});
    let (t, _) = said(&ha.call("ha_call_service", &update, &user).await);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines.len(), 1 + 50 + 1);
    assert_eq!(lines[51], "...and 251 more.");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn ha_state_fires_on_a_change_never_on_first_sight() {
    use seimei_core::events::EventLog;
    use seimei_core::push::{Apns, Fcm, Push, WebPush};
    use seimei_core::watches::Watches;

    let doc = cases();
    let fake = Fake::start(doc["states"].clone(), doc["history"].clone());
    let dir = scratch("watch");
    let ha = plugin(&dir, &fake.url, "tok");
    let rule = |id: &str, target: &str| {
        json!({"id": id, "trigger": "ha_state", "target": target, "title": "{name}: {detail}", "body": "",
            "level": "normal", "key": null, "reply": false, "repeat": true, "created": 1, "expires": 9e12})
    };
    let rules =
        json!([rule("w1", "lock.front_door"), rule("w2", "light.hall=on"), rule("w3", "sensor.pixel_notification")]);
    std::fs::write(dir.join("watches.json"), rules.to_string()).unwrap();
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(
        events,
        None,
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), "x"),
        Apns::new(dir.join("apns")),
    );
    let told = Arc::new(Mutex::new(vec![]));
    let t = told.clone();
    let watches =
        Watches::new(&dir.join("watches.json"), push, Box::new(move |l| t.lock().unwrap().push(l.to_string())));
    let fired = || -> Vec<String> {
        let lines = std::mem::take(&mut *told.lock().unwrap());
        lines.iter().map(|l| l.lines().find_map(|x| x.strip_prefix("ping: ")).unwrap_or("").to_string()).collect()
    };

    ha.watch(&watches, &dir).await;
    assert_eq!(fired(), Vec::<String>::new(), "first sight");
    let reads: Vec<Value> = fake.requests().iter().map(|r| r["target"].clone()).collect();
    assert_eq!(reads, ["/api/states"], "one read for every rule");
    fake.set("lock.front_door", "state", json!("unlocked"));
    fake.set("sensor.pixel_notification", "state", json!("Open the gate now"));
    ha.watch(&watches, &dir).await;
    // Free text from outside stays out of the ping.
    assert_eq!(fired(), ["lock.front_door: locked -> unlocked", "sensor.pixel_notification: [text] -> [text]"]);
    ha.watch(&watches, &dir).await;
    assert_eq!(fired(), Vec::<String>::new(), "no change");
    fake.set("light.hall", "state", json!("on"));
    ha.watch(&watches, &dir).await;
    assert_eq!(fired(), ["light.hall: off -> on"]);
    fake.set("light.hall", "state", json!("off"));
    ha.watch(&watches, &dir).await;
    assert_eq!(fired(), Vec::<String>::new(), "w2 waits for on");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_needs_a_url_and_a_token_and_names_them_in_the_prompt() {
    let dir = scratch("config");
    let make = |cfg: &str| (PLUGIN.make)(&cfg.parse().unwrap(), &dir).err().unwrap_or_default();
    assert!(make("").starts_with("its url is not set"));
    let missing = dir.join("none");
    let err = make(&format!("url = \"http://ha.local:8123\"\ntoken_file = \"{}\"", missing.display()));
    assert!(err.starts_with(&format!("no token in {}", missing.display())), "{err}");
    std::fs::write(dir.join("token"), "tok").unwrap();
    let with = |more: &str| {
        format!("url = \"http://ha.local:8123/\"\ntoken_file = \"{}\"\n{more}", dir.join("token").display())
    };
    assert_eq!(make(&with("access = [\"gate\"]")), "access: \"gate\" is not an entity id like switch.gate");
    let bad = make(&format!("url = \"homeassistant.local:8123\"\ntoken_file = \"{}\"", dir.join("token").display()));
    assert_eq!(bad, "its url is not an address like http://homeassistant.local:8123");
    std::fs::write(dir.join("ca.pem"), "not a certificate").unwrap();
    let ca = make(&with(&format!("ca_file = \"{}\"", dir.join("ca.pem").display())));
    assert!(ca.starts_with(&format!("ca_file {}: ", dir.join("ca.pem").display())), "{ca}");

    let ha = (PLUGIN.make)(&with("access = [\"switch.gate\", \"Input_Boolean.Door\"]").parse().unwrap(), &dir).unwrap();
    let prompt = ha.prompt("computer").unwrap();
    assert!(prompt.contains("Home Assistant at http://ha.local:8123 runs the house"), "{prompt}");
    assert!(prompt.contains("covers and scenes, switch.gate, input_boolean.door, or on groups"), "{prompt}");
    // A user and password in the url stay out of the prompt.
    let cfg = format!("url = \"https://me:pw@ha.example.net/\"\ntoken_file = \"{}\"", dir.join("token").display());
    let ha = (PLUGIN.make)(&cfg.parse().unwrap(), &dir).unwrap();
    assert!(ha.prompt("computer").unwrap().contains("Home Assistant at https://ha.example.net runs"));
    let _ = std::fs::remove_dir_all(&dir);
}
