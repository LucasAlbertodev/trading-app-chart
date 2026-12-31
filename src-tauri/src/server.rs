//! The embedded HTTP server: serves the `public/` UI (compiled into the binary) and the `/api/*`
//! routes, with the same paths and answers as `server.mjs`. It listens on 127.0.0.1 only.

use crate::capital::{is_epic, Capital};
use crate::capital_stream::{CapitalStreamer, CAPITAL_STREAM_URL};
use crate::error::ApiError;
use crate::history::{History, Query};
use crate::stream::{Streamer, Subscription, YAHOO_STREAM_URL};
use crate::yahoo::Yahoo;
use axum::{
    body::Body,
    extract::{Request, State},
    http::HeaderMap,
    http::{header, HeaderValue, Method, StatusCode},
    response::Response,
    Router,
};
use futures_util::Stream;
use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use percent_encoding::percent_decode_str;
use rust_embed::RustEmbed;
use serde_json::{json, Value};
use tokio::net::TcpListener;

/// The port the Electron app prefers, so the page origin (and its localStorage) is the same.
pub const PREFERRED_PORT: u16 = 41573;
const PORT_TRIES: u16 = 20;

/// The worker that runs user and community scripts may load only the app's own modules and
/// can't reach the network at all.
pub const SCRIPT_WORKER_CSP: &str = "default-src 'none'; script-src 'self' 'unsafe-eval'";

/// What `/api/health` lists. Each route group adds its name when it is ported.
const FEATURES: &[&str] = &["yahoo", "stream", "capital", "history"];

/// API prefixes whose Rust port is still to come (steps 3-5 of the spec) or belongs to SPEC 04.
const NOT_AVAILABLE: &[&str] = &[
    "/api/oanda/", "/api/yahoo/screener", "/api/universe/", "/api/screener", "/api/heatmap",
    "/api/options", "/api/news", "/api/calendar", "/api/community/",
];

#[derive(RustEmbed)]
#[folder = "../public/"]
struct Assets;

/// Binds 127.0.0.1 on the preferred port, or the next 19 ports, or any free port.
pub async fn bind(preferred: u16) -> std::io::Result<TcpListener> {
    for port in preferred..preferred.saturating_add(PORT_TRIES) {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return Ok(listener);
        }
    }
    TcpListener::bind(("127.0.0.1", 0)).await
}

/// What the routes share: the Yahoo relay (with its cache) and the live-price streamer.
#[derive(Clone)]
pub struct AppState {
    pub yahoo: Arc<Yahoo>,
    pub streamer: Arc<Streamer>,
    pub capital: Arc<Capital>,
    pub capital_streamer: Arc<CapitalStreamer>,
    pub history: Arc<History>,
}

impl AppState {
    /// Must be called inside a Tokio runtime (the streamer starts its background task).
    pub fn new(history: Arc<History>) -> Self {
        let capital = Arc::new(Capital::default());
        Self {
            yahoo: Arc::new(Yahoo::default()),
            streamer: Streamer::new(YAHOO_STREAM_URL),
            capital_streamer: CapitalStreamer::new(capital.clone(), CAPITAL_STREAM_URL),
            capital,
            history,
        }
    }
}

pub async fn serve_with(listener: TcpListener, state: AppState) {
    let _ = axum::serve(listener, router(state)).await;
}

pub fn router(state: AppState) -> Router {
    Router::new().fallback(handle).with_state(state)
}

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

pub fn json_response(status: StatusCode, body: &Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Body::from(body.to_string()))
        .expect("static response parts are valid")
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(text))
        .expect("static response parts are valid")
}

fn empty(status: StatusCode) -> Response {
    Response::builder().status(status).body(Body::empty()).expect("static response parts are valid")
}

/// True when the Host header looks like `name`, `name:port`, an IPv4 address or `[::1]` (with a port).
fn host_is_valid(host: &HeaderValue) -> bool {
    let Ok(host) = host.to_str() else { return false };
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, after)) => (ip, after.strip_prefix(':').or(if after.is_empty() { Some("") } else { None })),
            None => return false,
        },
        None => match host.rsplit_once(':') {
            Some((n, p)) => (n, Some(p)),
            None => (host, Some("")),
        },
    };
    let Some(port) = port else { return false };
    let name_ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':');
    name_ok && port.chars().all(|c| c.is_ascii_digit())
}

/// `decodeURIComponent` semantics: a `%` not followed by two hex digits, or bytes that are not
/// UTF-8 once decoded, make the whole path invalid.
fn decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && !(i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit()) {
            return None;
        }
        i += 1;
    }
    percent_decode_str(raw).decode_utf8().ok().map(|s| s.into_owned())
}

async fn handle(State(state): State<AppState>, req: Request) -> Response {
    if let Some(host) = req.headers().get(header::HOST) {
        if !host_is_valid(host) {
            return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "Bad request" }));
        }
    }
    if req.method() != Method::GET {
        return empty(StatusCode::METHOD_NOT_ALLOWED);
    }
    let path = req.uri().path();
    if path.starts_with("/api/") {
        return api(&state, path, req.uri().query().unwrap_or(""), req.headers()).await;
    }
    static_file(path)
}

/// The query string as `URLSearchParams` reads it: the first value of a name wins.
struct Params(Vec<(String, String)>);

impl Params {
    fn parse(q: &str) -> Self {
        Self(url::form_urlencoded::parse(q.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// A comma-separated list: trimmed, empty items dropped, at most `max`.
    fn list(&self, name: &str, max: usize) -> Vec<String> {
        self.get(name).unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).take(max).map(str::to_string).collect()
    }
}

fn error_response(e: ApiError) -> Response {
    json_response(StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_GATEWAY), &json!({ "error": e.message }))
}

fn reply(result: Result<Value, ApiError>) -> Response {
    match result {
        Ok(body) => json_response(StatusCode::OK, &body),
        Err(e) => error_response(e),
    }
}

/// A server-sent-events body: `retry`, then each line the subscription gets, plus a ping every 20 s.
struct Sse(Subscription);

impl Stream for Sse {
    type Item = Result<String, std::convert::Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.rx.poll_recv(cx).map(|line| line.map(Ok))
    }
}

/// Like `json_response` but without CORS: only the app's own pages may read data that uses the
/// user's broker credentials.
fn private_json(status: StatusCode, body: &Value) -> Response {
    let mut r = json_response(status, body);
    r.headers_mut().remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    r
}

fn private_reply(result: Result<Value, ApiError>) -> Response {
    match result {
        Ok(body) => private_json(StatusCode::OK, &body),
        Err(e) => private_json(StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_GATEWAY), &json!({ "error": e.message })),
    }
}

/// Requests from this server's own pages, or from no browser at all (curl).
fn same_origin(headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = text("sec-fetch-site") {
        if site != "same-origin" && site != "none" {
            return false;
        }
    }
    match text("origin") {
        Some("null") => false,
        Some(origin) if !origin.is_empty() => {
            let authority = origin.split_once("://").map(|(_, rest)| rest.split('/').next().unwrap_or("")).unwrap_or("");
            !authority.is_empty() && Some(authority.to_ascii_lowercase()) == text("host").map(str::to_ascii_lowercase)
        }
        _ => true,
    }
}

/// Only addresses of this computer (against DNS rebinding).
fn local_host(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let name = match host.rsplit_once(':') {
        Some((n, port)) if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() => n,
        _ => host,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

fn forbidden() -> Response {
    private_json(StatusCode::FORBIDDEN, &json!({ "error": "Forbidden" }))
}

/// Imported historical data (`/api/history/*`): read from this computer's own files, so only the
/// app's own pages may ask.
async fn history_api(state: &AppState, path: &str, params: &Params, headers: &HeaderMap) -> Response {
    if !local_host(headers) || !same_origin(headers) {
        return forbidden();
    }
    let history = state.history.clone();
    match path {
        "/api/history/list" => private_reply(blocking(move || history.list().map(Value::Array)).await),
        "/api/history/candles" => {
            let n = |k: &str| params.get(k).and_then(js_number).filter(|_| params.get(k).is_some());
            let q = Query { before: n("before"), after: n("after"), around: n("around"), count: n("count").filter(|c| *c != 0.0).unwrap_or(1500.0) };
            let symbol = params.get("symbol").unwrap_or("").to_uppercase();
            let tf = params.get("tf").unwrap_or("1h").to_string();
            private_reply(blocking(move || history.candles(&symbol, &tf, q)).await)
        }
        _ => private_json(StatusCode::NOT_FOUND, &json!({ "error": "Not found" })),
    }
}

/// File work on a thread that may block, so a big read never stalls the other requests.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, ApiError> + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|e| Err(ApiError::bad_gateway(e.to_string())))
}

async fn capital_api(state: &AppState, path: &str, params: &Params, headers: &HeaderMap) -> Response {
    if !local_host(headers) || !same_origin(headers) {
        return forbidden();
    }
    let number = |name: &str| params.get(name).and_then(js_number);
    let c = &state.capital;
    match path {
        "/api/capital/stream" => {
            let symbols: HashSet<String> = params.list("symbols", usize::MAX).into_iter().filter(|s| is_epic(s)).take(100).collect();
            sse_response(state.capital_streamer.attach(symbols), false)
        }
        "/api/capital/status" => private_json(StatusCode::OK, &c.status().await),
        "/api/capital/search" => private_reply(c.search(params.get("q").unwrap_or("")).await),
        "/api/capital/quotes" => private_reply(c.quotes(&params.list("symbols", usize::MAX)).await),
        "/api/capital/candles" => {
            // `count` is at least 1 whenever it is present, even if it isn't a number.
            let want = params.get("count").map(|_| number("count").unwrap_or(0.0).clamp(0.0, 1000.0).max(1.0));
            private_reply(c.candles(params.get("instrument").unwrap_or(""), params.get("tf").unwrap_or("1h"), number("before"), want, number("after")).await)
        }
        _ => private_json(StatusCode::NOT_FOUND, &json!({ "error": "Not found" })),
    }
}

/// `Number(text)` in JavaScript for the plain cases: blank is 0, junk is NaN (None).
fn js_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    t.parse::<f64>().ok().filter(|x| x.is_finite())
}

fn stream_response(state: &AppState, params: &Params) -> Response {
    let symbols: HashSet<String> = params.list("symbols", 100).into_iter().collect();
    sse_response(state.streamer.attach(symbols), true)
}

fn sse_response(sub: Subscription, cors: bool) -> Response {
    let _ = sub.tx.send("retry: 3000\n\n".to_string());
    let ping = sub.tx.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(20));
        every.tick().await; // the first tick is immediate
        loop {
            every.tick().await;
            if ping.send(": ping\n\n".to_string()).is_err() {
                break; // the page left
            }
        }
    });
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive");
    if cors {
        builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    }
    builder.body(Body::from_stream(Sse(sub))).expect("static response parts are valid")
}

async fn api(state: &AppState, path: &str, raw_query: &str, headers: &HeaderMap) -> Response {
    let params = Params::parse(raw_query);
    if path.starts_with("/api/history/") {
        return history_api(state, path, &params, headers).await;
    }
    if path.starts_with("/api/capital/") {
        return capital_api(state, path, &params, headers).await;
    }
    match path {
        "/api/yahoo/stream" => return stream_response(state, &params),
        "/api/yahoo/chart" => {
            let Some(symbol) = params.get("symbol").filter(|s| !s.is_empty()) else {
                return error_response(ApiError::new(400, "symbol required"));
            };
            let tf = params.get("tf").filter(|s| !s.is_empty()).unwrap_or("1D");
            return reply(state.yahoo.chart(symbol, tf, params.get("live") == Some("1"), params.get("prepost") == Some("1")).await);
        }
        "/api/yahoo/quotes" => return json_response(StatusCode::OK, &Value::Array(state.yahoo.quotes(&params.list("symbols", 200)).await)),
        "/api/yahoo/search" => {
            let q = params.get("q").unwrap_or("").trim();
            return if q.is_empty() { json_response(StatusCode::OK, &json!([])) } else { reply(state.yahoo.search(q).await) };
        }
        _ => {}
    }
    if path == "/api/health" {
        return json_response(
            StatusCode::OK,
            &json!({ "app": "wickline", "version": env!("CARGO_PKG_VERSION"), "features": FEATURES }),
        );
    }
    if NOT_AVAILABLE.iter().any(|p| path == p.trim_end_matches('/') || path.starts_with(p)) {
        return json_response(StatusCode::NOT_IMPLEMENTED, &json!({ "error": "not_available_in_this_build" }));
    }
    json_response(StatusCode::NOT_FOUND, &json!({ "error": "Not found" }))
}

fn static_file(raw_path: &str) -> Response {
    let Some(decoded) = decode_path(raw_path) else {
        return json_response(StatusCode::BAD_REQUEST, &json!({ "error": "Bad path" }));
    };
    let rel = if decoded == "/" { "index.html" } else { decoded.trim_start_matches('/') };
    if rel.contains('\\') || rel.split('/').any(|seg| seg == ".." || seg == ".") {
        return empty(StatusCode::FORBIDDEN);
    }
    let Some(file) = Assets::get(rel) else { return plain(StatusCode::NOT_FOUND, "Not found") };
    let mut res = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime(rel))
        .header(header::CACHE_CONTROL, "no-cache");
    if rel.rsplit('/').next() == Some("script-worker.js") {
        res = res.header(header::CONTENT_SECURITY_POLICY, SCRIPT_WORKER_CSP);
    }
    res.body(Body::from(file.data.into_owned())).expect("static response parts are valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    struct Reply {
        status: u16,
        headers: String,
        body: String,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<String> {
            self.headers.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
            })
        }
    }

    async fn start() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_with(listener, AppState::new(Arc::new(History::new(None)))));
        port
    }

    #[tokio::test]
    async fn the_chart_route_wants_a_symbol_and_a_known_timeframe() {
        let port = start().await;
        let r = get(port, "/api/yahoo/chart?tf=1D").await;
        assert_eq!(r.status, 400);
        let j: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["error"], "symbol required");
        let r = get(port, "/api/yahoo/chart?symbol=AAPL&tf=zzz").await;
        assert_eq!(r.status, 400);
        let j: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["error"], "Unsupported timeframe zzz");
        // No symbols or no query: empty answers, without asking Yahoo.
        assert_eq!(get(port, "/api/yahoo/quotes").await.body, "[]");
        assert_eq!(get(port, "/api/yahoo/search?q=%20").await.body, "[]");
    }

    /// A raw HTTP/1.1 request, so the path and the Host header reach the server exactly as written.
    async fn raw(port: u16, method: &str, path: &str, host: Option<&str>) -> Reply {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let host = host.map(str::to_string).unwrap_or_else(|| format!("127.0.0.1:{port}"));
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let (status_line, headers) = head.split_once("\r\n").unwrap_or((head, ""));
        let status = status_line.split(' ').nth(1).unwrap().parse().unwrap();
        Reply { status, headers: headers.to_string(), body: body.to_string() }
    }

    async fn get(port: u16, path: &str) -> Reply {
        raw(port, "GET", path, None).await
    }

    #[tokio::test]
    async fn health_check_identifies_the_app() {
        let port = start().await;
        let r = get(port, "/api/health").await;
        assert_eq!(r.status, 200);
        assert_eq!(r.header("access-control-allow-origin").as_deref(), Some("*"));
        let j: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["app"], "wickline");
        let version = j["version"].as_str().unwrap();
        assert!(version.split('.').count() >= 3 && version.chars().next().unwrap().is_ascii_digit(), "{version}");
        assert!(j["features"].is_array());
    }

    #[tokio::test]
    async fn serves_the_app_and_its_scripts() {
        let port = start().await;
        let r = get(port, "/").await;
        assert_eq!(r.status, 200);
        assert!(r.header("content-type").unwrap().contains("html"));
        assert!(r.body.contains("<title>AlbertosCharts</title>"));
        let js = get(port, "/js/app.js").await;
        assert_eq!(js.status, 200);
        assert!(js.header("content-type").unwrap().contains("javascript"));
        assert_eq!(js.header("cache-control").as_deref(), Some("no-cache"));
    }

    #[tokio::test]
    async fn refuses_paths_outside_the_app_folder() {
        let port = start().await;
        for p in ["/..%2fpackage.json", "/%2e%2e/server.mjs", "/..%5c..%5cpackage.json", "/js/../../Cargo.toml"] {
            let r = get(port, p).await;
            assert!(r.status == 403 || r.status == 404, "{p} -> {}", r.status);
            assert!(!r.body.contains("\"name\"") && !r.body.contains("startServer"), "{p}");
        }
    }

    #[tokio::test]
    async fn unknown_files_are_404() {
        let port = start().await;
        assert_eq!(get(port, "/nope.js").await.status, 404);
    }

    #[tokio::test]
    async fn a_badly_encoded_path_is_a_400_and_the_server_keeps_running() {
        let port = start().await;
        for p in ["/%E0", "/%", "/js/%E0%A4%A.js"] {
            let r = get(port, p).await;
            assert_eq!(r.status, 400, "{p}");
            let j: Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(j["error"], "Bad path");
        }
        // A Host header that isn't a host name can't stop it either.
        assert_eq!(raw(port, "GET", "/", Some("not a host")).await.status, 400);
        assert_eq!(get(port, "/api/health").await.status, 200);
    }

    #[tokio::test]
    async fn only_get_is_allowed() {
        let port = start().await;
        assert_eq!(raw(port, "POST", "/api/health", None).await.status, 405);
        assert_eq!(raw(port, "DELETE", "/", None).await.status, 405);
    }

    #[tokio::test]
    async fn the_script_worker_may_not_use_the_network() {
        let port = start().await;
        let r = get(port, "/js/script-worker.js").await;
        assert_eq!(r.status, 200);
        let csp = r.header("content-security-policy").unwrap_or_default();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("script-src 'self' 'unsafe-eval'"));
        assert!(!csp.contains("connect-src"));
        assert!(get(port, "/js/app.js").await.header("content-security-policy").is_none());
    }

    #[tokio::test]
    async fn routes_not_ported_yet_say_so_and_unknown_api_paths_are_404() {
        let port = start().await;
        for p in ["/api/news", "/api/yahoo/screener?id=most_actives", "/api/community/index.json", "/api/heatmap"] {
            let r = get(port, p).await;
            assert_eq!(r.status, 501, "{p}");
            assert_eq!(r.header("access-control-allow-origin").as_deref(), Some("*"), "{p}");
            let j: Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(j["error"], "not_available_in_this_build", "{p}");
        }
        let r = get(port, "/api/nope").await;
        assert_eq!(r.status, 404);
        let j: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["error"], "Not found");
    }

    #[tokio::test]
    async fn binds_the_next_port_when_the_preferred_one_is_taken() {
        let first = bind(41600).await.unwrap();
        let first_port = first.local_addr().unwrap().port();
        let second = bind(first_port).await.unwrap();
        assert_ne!(second.local_addr().unwrap().port(), first_port);
        assert!(second.local_addr().unwrap().port() < first_port + PORT_TRIES);
    }
}
