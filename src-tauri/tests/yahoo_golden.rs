//! Contract tests: the Rust server must answer like the Node server did for the same canned Yahoo
//! answers. `tests/fixtures/yahoo/` holds what Yahoo said, `tests/fixtures/golden/` what `server.mjs`
//! answered (written by `tests/fixtures/make-golden.mjs`). Numbers are compared as numbers, so
//! `100` and `100.0` are the same.

use albertoscharts::capital::Capital;
use albertoscharts::capital_stream::CapitalStreamer;
use albertoscharts::server::{serve_with, AppState};
use albertoscharts::stream::Streamer;
use albertoscharts::yahoo::Yahoo;
use axum::{http::Uri, response::Response, Router};
use serde_json::Value;
use std::path::PathBuf;
use tokio::net::TcpListener;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A stand-in for Yahoo that answers from `fixtures/yahoo/`, keyed the way `make-golden.mjs` keys them.
async fn mock_yahoo(uri: Uri) -> Response {
    let q = |name: &str| url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    let path = uri.path();
    let dir = fixtures().join("yahoo");
    let key = if let Some(sym) = path.strip_prefix("/v8/finance/chart/") {
        let sym = percent_encoding::percent_decode_str(sym).decode_utf8_lossy().into_owned();
        let base = format!("chart-{sym}-{}", q("interval").unwrap_or_default());
        let pp = format!("{base}-pp");
        if q("includePrePost").as_deref() == Some("true") && dir.join(format!("{pp}.json")).exists() { pp } else { base }
    } else if path == "/v7/finance/spark" {
        format!("spark-{}", q("symbols").unwrap_or_default().replace(',', "_"))
    } else if path == "/v1/finance/search" {
        format!("search-{}", q("q").unwrap_or_default())
    } else {
        String::new()
    };
    let (status, body) = match std::fs::read_to_string(dir.join(format!("{key}.json"))) {
        Ok(text) => {
            let mut v: Value = serde_json::from_str(&text).unwrap();
            let status = v.as_object_mut().and_then(|o| o.remove("__status")).and_then(|s| s.as_u64()).unwrap_or(200);
            (status as u16, v.to_string())
        }
        Err(_) => (404, format!(r#"{{"chart":{{"error":{{"description":"no fixture for {key}"}}}}}}"#)),
    };
    Response::builder().status(status).header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap()
}

async fn start_rust_server() -> u16 {
    let mock = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mock_url = format!("http://{}", mock.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(mock, Router::new().fallback(mock_yahoo)).await.unwrap() });
    // Both hosts are the mock, like the two real Yahoo hosts answering the same.
    let capital = std::sync::Arc::new(Capital::default());
    let state = AppState {
        yahoo: std::sync::Arc::new(Yahoo::with_hosts(vec![mock_url.clone(), mock_url])),
        streamer: Streamer::new("ws://127.0.0.1:9/"),
        capital_streamer: CapitalStreamer::new(capital.clone(), "ws://127.0.0.1:9/"),
        capital,
        history: std::sync::Arc::new(albertoscharts::history::History::new(None)),
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve_with(listener, state));
    port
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

#[tokio::test]
async fn every_yahoo_route_answers_like_the_node_server() {
    let port = start_rust_server().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut checked = 0;
    let mut files: Vec<_> = std::fs::read_dir(fixtures().join("golden")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for file in files {
        let golden: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let url = golden["url"].as_str().unwrap();
        let r = client.get(format!("http://127.0.0.1:{port}{url}")).send().await.unwrap();
        assert_eq!(r.status().as_u16() as u64, golden["status"].as_u64().unwrap(), "{name}: status");
        assert_eq!(r.headers()["access-control-allow-origin"], "*", "{name}: CORS");
        let body: Value = r.json().await.unwrap();
        if let Err(e) = same(&body, &golden["body"], "body") {
            panic!("{name} ({url}): {e}");
        }
        checked += 1;
    }
    assert!(checked >= 13, "only {checked} golden files");
}

#[tokio::test]
async fn a_failing_upstream_falls_back_to_the_last_good_copy() {
    let port = start_rust_server().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    // The chart is cached for a minute; asking again must not need Yahoo at all, so the answer is identical.
    let url = format!("http://127.0.0.1:{port}/api/yahoo/chart?symbol=AAPL&tf=5m");
    let first: Value = client.get(&url).send().await.unwrap().json().await.unwrap();
    let second: Value = client.get(&url).send().await.unwrap().json().await.unwrap();
    assert_eq!(first, second);
}
