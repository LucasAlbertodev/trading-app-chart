//! Contract tests for the Capital.com routes. `tests/fixtures/capital/` holds what Capital.com said
//! and `tests/fixtures/golden-capital/` what the Node server answered (both written by
//! `tests/fixtures/make-capital-golden.mjs`); the Rust server must answer the same. A stand-in for
//! Capital.com (REST and WebSocket) runs on localhost.

use albertoscharts::capital::{Capital, Config, Pacing};
use albertoscharts::capital_settings::CapitalSettings;
use albertoscharts::capital_stream::CapitalStreamer;
use albertoscharts::secrets::{MemoryStore, SecretStore};
use albertoscharts::server::{serve_with, AppState};
use albertoscharts::stream::Streamer;
use albertoscharts::yahoo::Yahoo;
use axum::{
    body::Body,
    extract::{Request, State},
    response::Response,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const GOOD: (&str, &str, &str) = ("key-1", "user@example.com", "pw-1");

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A stand-in for Capital.com's REST API, answering from `fixtures/capital/`.
struct Mock {
    logins: AtomicUsize,
    gets: AtomicUsize,
    /// Statuses to answer the next authenticated GETs with, before answering normally.
    inject: Mutex<VecDeque<u16>>,
}

fn reply(status: u16, body: Value, headers: &[(&str, &str)]) -> Response {
    let mut b = Response::builder().status(status).header("content-type", "application/json");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn fixture(key: &str) -> Response {
    let text = std::fs::read_to_string(fixtures().join("capital").join(format!("{key}.json")));
    let mut v: Value = text.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({ "__status": 404, "errorCode": "error.prices.not-found" }));
    let status = v.as_object_mut().and_then(|o| o.remove("__status")).and_then(|s| s.as_u64()).unwrap_or(200);
    reply(status as u16, v, &[])
}

async fn mock_capital(State(m): State<Arc<Mock>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let q = |name: &str| url::form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    let path = parts.uri.path().to_string();
    if path == "/api/v1/session" {
        m.logins.fetch_add(1, Ordering::SeqCst);
        if h("x-cap-api-key") != GOOD.0 {
            return reply(401, json!({ "errorCode": "error.invalid.api.key" }), &[]);
        }
        let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let b: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if b["identifier"] != GOOD.1 || b["password"] != GOOD.2 || b["encryptedPassword"] != false {
            return reply(401, json!({ "errorCode": "error.invalid.details" }), &[]);
        }
        let mut r = fixture("session");
        r.headers_mut().insert("cst", "cst-1".parse().unwrap());
        r.headers_mut().insert("x-security-token", "token-1".parse().unwrap());
        return r;
    }
    if h("cst") != "cst-1" || h("x-security-token") != "token-1" {
        return reply(401, json!({ "errorCode": "error.null.client.token" }), &[]);
    }
    m.gets.fetch_add(1, Ordering::SeqCst);
    if let Some(status) = m.inject.lock().unwrap().pop_front() {
        return reply(status, json!({ "errorCode": "error.injected" }), &[]);
    }
    let epic = percent_encoding::percent_decode_str(path.rsplit('/').next().unwrap_or("")).decode_utf8_lossy().into_owned();
    if path == "/api/v1/markets" {
        return match q("searchTerm") {
            Some(term) => fixture(&format!("search-{term}")),
            None => fixture(&format!("quotes-{}", q("epics").unwrap_or_default().replace(',', "_"))),
        };
    }
    if path.starts_with("/api/v1/markets/") {
        return fixture(&format!("market-{epic}"));
    }
    if path.starts_with("/api/v1/prices/") {
        return fixture(&format!("prices-{epic}-{}", q("resolution").unwrap_or_default()));
    }
    reply(404, json!({}), &[])
}

fn no_waiting() -> Pacing {
    Pacing { login_gap: Duration::ZERO, slot_gap: Duration::ZERO, retry_wait: Duration::ZERO }
}

fn good_config() -> Config {
    Config { api_key: GOOD.0.into(), identifier: GOOD.1.into(), password: GOOD.2.into(), live: false }
}

async fn start_mock() -> (String, Arc<Mock>) {
    let mock = Arc::new(Mock { logins: AtomicUsize::new(0), gets: AtomicUsize::new(0), inject: Mutex::new(VecDeque::new()) });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(mock_capital).with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, mock)
}

struct Rig {
    port: u16,
    capital: Arc<Capital>,
    mock: Arc<Mock>,
}

async fn start_rig(ws_url: &str) -> Rig {
    let (mock_url, mock) = start_mock().await;
    let capital = Arc::new(Capital::new(mock_url.clone(), mock_url, no_waiting()));
    capital.set_config(good_config());
    let state = AppState {
        yahoo: Arc::new(Yahoo::with_hosts(vec![])),
        streamer: Streamer::new("ws://127.0.0.1:9/"),
        capital_streamer: CapitalStreamer::new(capital.clone(), ws_url),
        capital: capital.clone(),
        history: Arc::new(albertoscharts::history::History::new(None)),
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve_with(listener, state));
    Rig { port, capital, mock }
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

/// Same JSON, comparing numbers by value and objects without regard to key order.
fn same(a: &Value, b: &Value, at: &str) -> Result<(), String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            if (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0) { Ok(()) } else { Err(format!("{at}: {x} != {y}")) }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Err(format!("{at}: {} items != {} items", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().try_for_each(|(i, (p, q))| same(p, q, &format!("{at}[{i}]")))
        }
        (Value::Object(x), Value::Object(y)) => {
            let mut kx: Vec<_> = x.keys().collect();
            let mut ky: Vec<_> = y.keys().collect();
            kx.sort();
            ky.sort();
            if kx != ky {
                return Err(format!("{at}: keys {kx:?} != {ky:?}"));
            }
            x.iter().try_for_each(|(k, v)| same(v, &y[k], &format!("{at}.{k}")))
        }
        _ if a == b => Ok(()),
        _ => Err(format!("{at}: {a} != {b}")),
    }
}

fn config_of(j: &Value) -> Config {
    let s = |k: &str| j[k].as_str().unwrap_or("").to_string();
    Config { api_key: s("apiKey"), identifier: s("identifier"), password: s("password"), live: j["env"] == "live" }
}

#[tokio::test]
async fn every_capital_route_answers_like_the_node_server() {
    let rig = start_rig("ws://127.0.0.1:9/").await;
    let mut files: Vec<_> = std::fs::read_dir(fixtures().join("golden-capital")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for file in &files {
        let golden: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let url = golden["url"].as_str().unwrap();
        rig.capital.set_config(config_of(&golden["config"]));
        let r = http().get(format!("http://127.0.0.1:{}{url}", rig.port)).send().await.unwrap();
        assert_eq!(r.status().as_u16() as u64, golden["status"].as_u64().unwrap(), "{name}: status");
        assert!(r.headers().get("access-control-allow-origin").is_none(), "{name}: broker data must not be readable by other sites");
        let body: Value = r.json().await.unwrap();
        if let Err(e) = same(&body, &golden["body"], "body") {
            panic!("{name} ({url}): {e}");
        }
    }
    assert!(files.len() >= 35, "only {} golden files", files.len());
}

#[tokio::test]
async fn only_the_apps_own_pages_may_use_the_broker_routes() {
    let rig = start_rig("ws://127.0.0.1:9/").await;
    let url = format!("http://127.0.0.1:{}/api/capital/search?q=nasdaq", rig.port);
    let forbidden = |r: reqwest::Response| {
        assert_eq!(r.status(), 403);
        r
    };
    let ask = |headers: &[(&str, &str)]| {
        let mut b = http().get(&url);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.send()
    };
    forbidden(ask(&[("Origin", "http://evil.example")]).await.unwrap());
    forbidden(ask(&[("Origin", "null")]).await.unwrap());
    forbidden(ask(&[("Sec-Fetch-Site", "cross-site")]).await.unwrap());
    let r = forbidden(ask(&[("Host", "evil.example")]).await.unwrap());
    assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Forbidden" }));
    assert_eq!(rig.mock.logins.load(Ordering::SeqCst), 0, "a refused request must not use the credentials");
    // The page itself, and a plain client, are fine.
    let own = format!("http://127.0.0.1:{}", rig.port);
    assert_eq!(ask(&[("Origin", own.as_str()), ("Sec-Fetch-Site", "same-origin")]).await.unwrap().status(), 200);
    assert_eq!(ask(&[]).await.unwrap().status(), 200);
}

#[tokio::test]
async fn simultaneous_requests_share_one_login_and_an_expired_session_logs_in_again() {
    let rig = start_rig("ws://127.0.0.1:9/").await;
    let capital = rig.capital.clone();
    let calls = (0..6).map(|_| {
        let c = capital.clone();
        tokio::spawn(async move { c.search("nasdaq").await.unwrap() })
    });
    for r in futures_util::future::join_all(calls).await {
        assert_eq!(r.unwrap().as_array().unwrap().len(), 4);
    }
    assert_eq!(rig.mock.logins.load(Ordering::SeqCst), 1);
    // Capital.com says the token expired: one new login, then the request is repeated.
    rig.mock.inject.lock().unwrap().push_back(401);
    assert_eq!(capital.search("nasdaq").await.unwrap().as_array().unwrap().len(), 4);
    assert_eq!(rig.mock.logins.load(Ordering::SeqCst), 2);
    // Too many requests: the same request is repeated once.
    rig.mock.inject.lock().unwrap().push_back(429);
    assert_eq!(capital.search("nasdaq").await.unwrap().as_array().unwrap().len(), 4);
    // ...but a second 429 in a row is reported.
    rig.mock.inject.lock().unwrap().extend([429, 429]);
    let err = capital.search("nasdaq").await.unwrap_err();
    assert_eq!((err.status, err.message.as_str()), (429, "Capital.com: error.injected"));
}

#[tokio::test]
async fn credentials_go_to_the_credential_store_and_never_to_capital_json() {
    let (mock_url, mock) = start_mock().await;
    let dir = std::env::temp_dir().join(format!("albertoscharts-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("capital.json");
    let store = Arc::new(MemoryStore::default());
    let capital = Arc::new(Capital::new(mock_url.clone(), mock_url.clone(), no_waiting()));
    let settings = CapitalSettings::new(capital.clone(), file.clone(), store.clone());

    // Nothing saved yet.
    settings.load();
    assert_eq!(settings.get(), json!({ "env": "demo", "identifier": "", "hasApiKey": false, "hasPassword": false }));

    // Wrong password: refused with Capital.com's message, nothing saved.
    let bad = settings.set(&json!({ "env": "demo", "identifier": GOOD.1, "apiKey": GOOD.0, "password": "wrong" })).await;
    assert_eq!(bad, json!({ "ok": false, "error": "Email/login o contraseña de la API key incorrectos." }));
    assert!(!file.exists());
    assert_eq!(store.get("capital.password").unwrap(), None);
    assert!(!capital.configured() || capital.config().password.is_empty(), "the failed attempt must be undone");

    // Right credentials: saved.
    let ok = settings.set(&json!({ "env": "demo", "identifier": format!("  {}  ", GOOD.1), "apiKey": GOOD.0, "password": GOOD.2 })).await;
    assert_eq!(ok, json!({ "ok": true }));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!({ "env": "demo", "has_secrets": true }));
    for secret in [GOOD.0, GOOD.1, GOOD.2] {
        assert!(!text.contains(secret), "{secret} must not be in capital.json");
    }
    assert_eq!(store.get("capital.identifier").unwrap().as_deref(), Some(GOOD.1));
    assert_eq!(store.get("capital.apiKey").unwrap().as_deref(), Some(GOOD.0));
    assert_eq!(store.get("capital.password").unwrap().as_deref(), Some(GOOD.2));
    assert_eq!(settings.get(), json!({ "env": "demo", "identifier": GOOD.1, "hasApiKey": true, "hasPassword": true }));
    assert!(!settings.get().to_string().contains(GOOD.2), "the dialog never gets the password back");

    // A blank API key and password keep the saved ones (only the identifier is re-sent).
    let again = settings.set(&json!({ "env": "demo", "identifier": GOOD.1, "apiKey": "", "password": "" })).await;
    assert_eq!(again, json!({ "ok": true }));
    assert_eq!(store.get("capital.password").unwrap().as_deref(), Some(GOOD.2));

    // After a restart the saved credentials are used.
    let capital2 = Arc::new(Capital::new(mock_url.clone(), mock_url, no_waiting()));
    let settings2 = CapitalSettings::new(capital2.clone(), file.clone(), store.clone());
    settings2.load();
    assert_eq!(capital2.config(), good_config());
    assert_eq!(capital2.status().await["ok"], true);

    // Clearing the identifier removes it from the store.
    settings.set(&json!({ "env": "live", "identifier": "" })).await;
    assert_eq!(store.get("capital.identifier").unwrap(), None);
    assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap()["env"], "live");
    assert!(mock.logins.load(Ordering::SeqCst) >= 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in for Capital.com's streaming socket: reports each subscribe message it gets, and answers it with ticks.
async fn start_mock_socket() -> (String, mpsc::UnboundedReceiver<Value>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("ws://{}/connect", listener.local_addr().unwrap());
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let seen = seen_tx.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                while let Some(Ok(Message::Text(t))) = ws.next().await {
                    let m: Value = serde_json::from_str(t.as_str()).unwrap();
                    let _ = seen.send(m.clone());
                    if m["destination"] == "marketData.subscribe" {
                        for (epic, bid, ofr) in [("US100", 21034.5, 21035.5), ("BTCUSD", 49098.9, 49120.1)] {
                            let quote = json!({ "status": "OK", "destination": "quote", "payload": { "epic": epic, "bid": bid, "ofr": ofr, "timestamp": 1798744685000u64 } });
                            let _ = ws.send(Message::text(quote.to_string())).await;
                        }
                        let _ = ws.send(Message::text(json!({ "destination": "quote", "payload": { "epic": "US100" } }).to_string())).await; // no price: ignored
                    }
                }
            });
        }
    });
    (url, seen_rx)
}

async fn next_line(sub: &mut albertoscharts::stream::Subscription) -> String {
    tokio::time::timeout(Duration::from_secs(5), sub.rx.recv()).await.expect("a tick arrives").unwrap()
}

#[tokio::test]
async fn ticks_reach_only_the_pages_watching_that_epic_and_the_socket_follows_the_list() {
    let (ws_url, mut seen) = start_mock_socket().await;
    let rig = start_rig(&ws_url).await;
    let streamer = CapitalStreamer::new(rig.capital.clone(), ws_url.as_str());

    let mut page = streamer.attach(HashSet::from(["US100".to_string()]));
    assert_eq!(next_line(&mut page).await, "data: {\"s\":\"US100\",\"p\":21034.5,\"b\":21034.5,\"a\":21035.5,\"t\":1798744685000}\n\n");
    let subscribe = seen.recv().await.unwrap();
    assert_eq!(subscribe["destination"], "marketData.subscribe");
    assert_eq!(subscribe["payload"], json!({ "epics": ["US100"] }));
    assert_eq!((subscribe["cst"].as_str(), subscribe["securityToken"].as_str()), (Some("cst-1"), Some("token-1")));
    assert_eq!(subscribe["correlationId"], "1");
    assert!(tokio::time::timeout(Duration::from_millis(300), page.rx.recv()).await.is_err(), "BTCUSD and the price-less quote are not for this page");

    // A second page asks for another epic: the socket is opened again with both, sorted.
    let mut other = streamer.attach(HashSet::from(["BTCUSD".to_string()]));
    let subscribe = tokio::time::timeout(Duration::from_secs(5), seen.recv()).await.expect("resubscribed").unwrap();
    assert_eq!(subscribe["payload"], json!({ "epics": ["BTCUSD", "US100"] }));
    assert!(next_line(&mut other).await.starts_with("data: {\"s\":\"BTCUSD\",\"p\":49098.9"));
    assert!(next_line(&mut page).await.starts_with("data: {\"s\":\"US100\""));
    drop(other);
    drop(page);
}

/// The golden files can't tell how many pages were asked for (the stand-in returns the same bars for
/// every page), so the number of requests is checked here, against what the Node code asks.
#[tokio::test]
async fn timeframes_built_by_grouping_ask_for_more_pages() {
    let rig = start_rig("ws://127.0.0.1:9/").await;
    let requests = |tf: &'static str, before: Option<f64>| {
        let (capital, mock) = (rig.capital.clone(), rig.mock.clone());
        async move {
            capital.set_config(good_config()); // forgets the cached market info too
            let start = mock.gets.load(Ordering::SeqCst);
            capital.candles("US100", tf, before, None, None).await.unwrap();
            mock.gets.load(Ordering::SeqCst) - start
        }
    };
    // One request for the market info, plus the pages of prices.
    assert_eq!(requests("15m", None).await, 1 + 1, "its own resolution: one page");
    assert_eq!(requests("45m", None).await, 1 + 1, "three 15m bars per 45m bar: still one page");
    assert_eq!(requests("20m", None).await, 1 + 2, "four 5m bars per 20m bar: two pages");
    assert_eq!(requests("7m", None).await, 1 + 3, "seven 1m bars per 7m bar: three pages");
    assert_eq!(requests("1M", None).await, 1 + 3, "a month is built from days: the three-page cap");
    assert_eq!(requests("1h", Some(1_798_675_200.0)).await, 1 + 1);
    assert_eq!(requests("3h", Some(1_798_675_200.0)).await, 1 + 2, "scrolling back into a grouped timeframe: two pages");
}
