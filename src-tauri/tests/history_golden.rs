//! Contract tests for imported history. `tests/fixtures/history-csv/` holds sample CSV files;
//! `tests/fixtures/golden-history/` holds what the Node code (`lib/history.mjs`) returned for them
//! and the files it wrote (made by `tests/fixtures/make-history-golden.mjs`). The Rust importer must
//! return the same, write the same bytes, and answer the same queries.

use albertoscharts::capital::Capital;
use albertoscharts::capital_stream::CapitalStreamer;
use albertoscharts::history::{import_files, History, ImportOptions, Query};
use albertoscharts::server::{serve_with, AppState};
use albertoscharts::stream::Streamer;
use albertoscharts::yahoo::Yahoo;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

/// A fresh data folder under the system temp folder, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("albertoscharts-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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

fn without_updated(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("updated");
    }
    v
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(files_under(&p)) } else { out.push(p) }
    }
    out.sort();
    out
}

/// Imports every sample file into a new store, like the Node generator did, checking each answer.
fn import_all(tmp: &TempDir) -> History {
    let history = History::new(Some(&tmp.0));
    for entry in read_json(&fixtures().join("golden-history/imports.json")).as_array().unwrap() {
        let name = entry["file"].as_str().unwrap();
        let opts = ImportOptions {
            symbol: entry["opts"]["symbol"].as_str().map(str::to_string),
            keep_flat: entry["opts"]["keepFlat"].as_bool().unwrap_or(false),
        };
        let got = history.import_csv(&fixtures().join("history-csv").join(name), &opts, &mut |_| {});
        match (&got, entry.get("result"), entry.get("error")) {
            (Ok(v), Some(want), _) => same(v, want, name).unwrap_or_else(|e| panic!("import {name}: {e}")),
            (Err(e), _, Some(want)) => assert_eq!(&e.message, want.as_str().unwrap(), "import {name}: error"),
            other => panic!("import {name}: {other:?}"),
        }
    }
    history
}

#[test]
fn importing_the_sample_files_returns_and_writes_what_node_did() {
    let tmp = TempDir::new("history-import");
    let history = import_all(&tmp);

    // The same files, byte for byte (meta.json apart from its timestamp).
    let want_root = fixtures().join("golden-history/store");
    let got_root = tmp.0.join("history");
    let rel = |root: &Path, files: Vec<PathBuf>| files.into_iter().map(|f| f.strip_prefix(root).unwrap().to_path_buf()).collect::<Vec<_>>();
    let (want, got) = (rel(&want_root, files_under(&want_root)), rel(&got_root, files_under(&got_root)));
    assert_eq!(got, want, "the files written");
    assert!(want.len() > 25, "only {} files", want.len());
    for f in &want {
        if f.file_name().unwrap() == "meta.json" {
            let (w, g) = (without_updated(read_json(&want_root.join(f))), without_updated(read_json(&got_root.join(f))));
            same(&g, &w, &f.display().to_string()).unwrap_or_else(|e| panic!("{e}"));
        } else {
            assert!(std::fs::read(got_root.join(f)).unwrap() == std::fs::read(want_root.join(f)).unwrap(), "{} differs", f.display());
        }
    }

    // The list the page shows.
    let list: Vec<Value> = history.list().unwrap().into_iter().map(without_updated).collect();
    let want_list: Vec<Value> = read_json(&fixtures().join("golden-history/list.json")).as_array().unwrap().iter().cloned().map(without_updated).collect();
    same(&Value::Array(list), &Value::Array(want_list), "list").unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn queries_answer_like_the_node_code() {
    let tmp = TempDir::new("history-query");
    let history = import_all(&tmp);
    let cases = read_json(&fixtures().join("golden-history/queries.json"));
    for case in cases.as_array().unwrap() {
        let (symbol, tf) = (case["symbol"].as_str().unwrap(), case["tf"].as_str().unwrap());
        let n = |k: &str| case["query"][k].as_f64();
        let q = Query { before: n("before"), after: n("after"), around: n("around"), count: n("count").unwrap_or(1500.0) };
        let label = format!("{symbol} {tf} {}", case["query"]);
        match (history.candles(symbol, tf, q), case.get("result"), case.get("error")) {
            (Ok(v), Some(want), _) => same(&v, want, &label).unwrap_or_else(|e| panic!("{e}")),
            (Err(e), _, Some(want)) => assert_eq!((e.status as u64, e.message.as_str()), (case["status"].as_u64().unwrap(), want.as_str().unwrap()), "{label}"),
            other => panic!("{label}: {other:?}"),
        }
    }
    assert!(cases.as_array().unwrap().len() >= 30);
}

#[test]
fn deleting_a_dataset_removes_it_and_refuses_bad_names() {
    let tmp = TempDir::new("history-delete");
    let history = import_all(&tmp);
    assert!(history.list().unwrap().iter().any(|d| d["symbol"] == "XAUUSD"));
    history.delete("XAUUSD", 3600.0).unwrap();
    assert!(!history.list().unwrap().iter().any(|d| d["symbol"] == "XAUUSD"));
    assert!(!tmp.0.join("history/XAUUSD@3600").exists());
    history.delete("XAUUSD", 3600.0).unwrap(); // already gone: fine
    for (symbol, res) in [("../x", 60.0), ("x", 60.0), ("EURUSD", 0.0), ("EURUSD", -5.0), ("EURUSD", f64::NAN)] {
        let e = history.delete(symbol, res).unwrap_err();
        assert_eq!((e.status, e.message.as_str()), (400, "Bad dataset"), "{symbol} {res}");
    }
    assert!(tmp.0.join("history/EURUSD@300").exists());
    assert_eq!(History::new(None).list().unwrap_err().status, 503);
}

#[test]
fn import_files_reports_progress_and_each_file_on_its_own() {
    let tmp = TempDir::new("history-files");
    let history = History::new(Some(&tmp.0));
    let csv = fixtures().join("history-csv");
    let files = vec![csv.join("EURUSD_Candlestick_5_M_BID_27.11.2023-05.02.2024.csv"), csv.join("bad_header.csv"), csv.join("nonexistent.csv")];
    let mut events = Vec::new();
    let out = import_files(&history, &files, &ImportOptions::default(), &mut |p| events.push(p));
    let results = out["results"].as_array().unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!((results[0]["ok"].clone(), results[0]["file"].clone(), results[0]["symbol"].clone(), results[0]["added"].clone()), (json!(true), json!("EURUSD_Candlestick_5_M_BID_27.11.2023-05.02.2024.csv"), json!("EURUSD"), json!(1500)));
    assert_eq!(results[1], json!({ "file": "bad_header.csv", "ok": false, "error": "This file has no Date/Open/High/Low/Close columns" }));
    assert_eq!(results[2]["ok"], false);
    // Progress is sent every 50,000 rows, and always once at the end.
    let last = &events[0];
    assert_eq!((last["file"].as_str(), last["index"].as_u64(), last["files"].as_u64()), (Some("EURUSD_Candlestick_5_M_BID_27.11.2023-05.02.2024.csv"), Some(0), Some(3)));
    assert_eq!(last["bytes"], last["total"]);
    assert_eq!(last["rows"], 1500);
}

async fn start_server(history: Arc<History>) -> u16 {
    let capital = Arc::new(Capital::default());
    let state = AppState {
        yahoo: Arc::new(Yahoo::with_hosts(vec![])),
        streamer: Streamer::new("ws://127.0.0.1:9/"),
        capital_streamer: CapitalStreamer::new(capital.clone(), "ws://127.0.0.1:9/"),
        capital,
        history,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve_with(listener, state));
    port
}

#[tokio::test]
async fn the_history_routes_answer_like_the_node_server_and_stay_private() {
    let tmp = TempDir::new("history-routes");
    let history = Arc::new(import_all(&tmp));
    let port = start_server(history).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let get = |path: &str| http.get(format!("http://127.0.0.1:{port}{path}"));

    let r = get("/api/history/list").send().await.unwrap();
    assert!(r.headers().get("access-control-allow-origin").is_none(), "imported data must not be readable by other sites");
    let list: Vec<Value> = r.json::<Vec<Value>>().await.unwrap().into_iter().map(without_updated).collect();
    let want: Vec<Value> = read_json(&fixtures().join("golden-history/list.json")).as_array().unwrap().iter().cloned().map(without_updated).collect();
    same(&Value::Array(list), &Value::Array(want), "list").unwrap_or_else(|e| panic!("{e}"));

    // Query strings the page sends: lower-case symbol, no count (1500), junk numbers ignored, count 0 -> 1500 (an empty value is the number 0, as in JavaScript).
    let golden = read_json(&fixtures().join("golden-history/queries.json"));
    let by = |symbol: &str, tf: &str| golden.as_array().unwrap().iter().find(|c| c["symbol"] == symbol && c["tf"] == tf && c["query"].as_object().unwrap().len() == 0).unwrap().clone();
    let default = by("EURUSD", "5m");
    for url in ["/api/history/candles?symbol=eurusd&tf=5m", "/api/history/candles?symbol=EURUSD&tf=5m&before=abc&count=0", "/api/history/candles?symbol=EURUSD&tf=5m&around=abc&after=nope"] {
        let got: Value = get(url).send().await.unwrap().json().await.unwrap();
        same(&got, &default["result"], url).unwrap_or_else(|e| panic!("{e}"));
    }
    let r = get("/api/history/candles?symbol=NOPE&tf=5m").send().await.unwrap();
    assert_eq!(r.status(), 404);
    assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "No imported data for NOPE" }));
    let r = get("/api/history/candles?symbol=EURUSD&tf=1m").send().await.unwrap();
    assert_eq!(r.status(), 400);
    assert_eq!(get("/api/history/orders").send().await.unwrap().status(), 404);

    // Other sites and other host names are refused.
    assert_eq!(get("/api/history/list").header("Origin", "http://evil.example").send().await.unwrap().status(), 403);
    assert_eq!(get("/api/history/list").header("Sec-Fetch-Site", "cross-site").send().await.unwrap().status(), 403);
    assert_eq!(get("/api/history/list").header("Host", "evil.example").send().await.unwrap().status(), 403);
}
