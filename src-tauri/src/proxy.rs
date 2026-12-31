//! The network proxy setting (Data sources -> Network proxy), for places where Yahoo, Binance and the
//! rest are blocked. Port of `lib/proxy.mjs` and `desktop/proxy.mjs`. One of:
//!   off     direct connection
//!   system  the computer's own proxy settings
//!   manual  an HTTP(S) or SOCKS5 proxy typed as `host:port`, `http://host:port` or `socks5://host:port`
//! It applies at once to the app's own HTTP requests (Yahoo, Capital.com) and, through WebView2's
//! launch arguments, to the window at the next start.

use crate::capital::Capital;
use crate::yahoo::Yahoo;
use regex::Regex;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

const BAD_ADDRESS: &str = "That isn't a proxy address. Use host:port, e.g. 127.0.0.1:7890.";

/// The proxy as typed, checked: its normalized URL, or the message to show.
#[derive(Debug, PartialEq)]
pub struct ParsedProxy {
    pub url: String,
    pub auth: bool,
}

pub fn parse_proxy_server(text: &str) -> Result<ParsedProxy, String> {
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    static HOST: OnceLock<Regex> = OnceLock::new();
    static PORT: OnceLock<Regex> = OnceLock::new();
    let raw = text.trim();
    if raw.is_empty() {
        return Err("Enter the proxy as host:port, e.g. 127.0.0.1:7890.".into());
    }
    let m = SCHEME.get_or_init(|| Regex::new(r"(?i)^([a-z][a-z0-9+.-]*)://").unwrap()).captures(raw);
    let given = m.as_ref().map_or("http".to_string(), |m| m[1].to_lowercase());
    let scheme = match given.as_str() {
        "http" => "http",
        "https" => "https",
        "socks" | "socks5" | "socks5h" => "socks5",
        _ => return Err(format!("Unsupported proxy type \"{given}\". Use http://, https:// or socks5://.")),
    };
    let rest = m.as_ref().map_or(raw, |m| &raw[m[0].len()..]);
    let u = url::Url::parse(&format!("{scheme}://{rest}")).map_err(|_| BAD_ADDRESS.to_string())?;
    let host = u.host_str().unwrap_or("").to_string();
    if host.is_empty() {
        return Err("The proxy address needs a host.".into());
    }
    // A host name, IPv4 or [IPv6] only: `;`, `,` or `=` would add rules of their own to Chromium's proxy setting.
    if !HOST.get_or_init(|| Regex::new(r"(?i)^(?:[a-z0-9_.-]+|\[[0-9a-f:.]+\])$").unwrap()).is_match(&host) {
        return Err(BAD_ADDRESS.into());
    }
    if (!u.path().is_empty() && u.path() != "/") || u.query().is_some() || u.fragment().is_some() {
        return Err("Enter only the proxy's host and port, no path.".into());
    }
    // `url` drops a port that's the scheme's default (80 for http), so read it from the text.
    let port: u32 = PORT.get_or_init(|| Regex::new(r":([0-9]+)/?$").unwrap()).captures(raw).and_then(|c| c[1].parse().ok()).unwrap_or(0);
    if !(1..=65535).contains(&port) {
        return Err("Add the proxy's port, e.g. 127.0.0.1:7890.".into());
    }
    let auth = !u.username().is_empty() || u.password().is_some();
    let cred = if auth { format!("{}{}@", u.username(), u.password().map(|p| format!(":{p}")).unwrap_or_default()) } else { String::new() };
    Ok(ParsedProxy { url: format!("{scheme}://{cred}{host}:{port}"), auth })
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProxySettings {
    pub mode: String,
    pub server: String,
    pub error: Option<String>,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self { mode: "system".into(), server: String::new(), error: None }
    }
}

/// The saved setting, checked: a manual proxy that can't be used carries `error` (the app then
/// connects directly). The server text is kept in every mode, for switching back.
pub fn normalize(input: &Value) -> ProxySettings {
    let mode = input.get("mode").and_then(Value::as_str).filter(|m| ["off", "system", "manual"].contains(m)).unwrap_or("system").to_string();
    let server: String = input.get("server").and_then(Value::as_str).map(|s| s.trim().chars().take(300).collect()).unwrap_or_default();
    let mut s = ProxySettings { mode, server, error: None };
    if s.mode == "manual" {
        s.error = match parse_proxy_server(&s.server) {
            Err(e) => Some(e),
            // The app's window (Chromium) has no way to send a proxy password without asking for it.
            Ok(p) if p.auth => Some("Proxies that need a password aren't supported. Use a local proxy app, or \"Use system proxy\".".into()),
            Ok(_) => None,
        };
    }
    s
}

/// The proxy URL a setting sends the app's own requests through, or None for the default behaviour.
pub fn manual_proxy_url(s: &ProxySettings) -> Option<String> {
    (s.mode == "manual" && s.error.is_none()).then(|| parse_proxy_server(&s.server).ok().map(|p| p.url)).flatten()
}

/// How an HTTP client reaches the internet.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Direct,
    System,
    Manual(String),
}

pub fn route_of(s: &ProxySettings) -> Route {
    match s.mode.as_str() {
        "off" => Route::Direct,
        "system" => Route::System,
        _ => manual_proxy_url(s).map_or(Route::Direct, Route::Manual),
    }
}

pub fn build_client(route: &Route, timeout: std::time::Duration) -> reqwest::Client {
    let b = reqwest::Client::builder().timeout(timeout);
    let b = match route {
        Route::System => b,
        Route::Direct => b.no_proxy(),
        Route::Manual(url) => match reqwest::Proxy::all(url) {
            Ok(p) => b.no_proxy().proxy(p),
            Err(_) => b.no_proxy(),
        },
    };
    b.build().expect("the HTTP client builds")
}

/// WebView2 (Chromium) launch arguments for a setting. The app's own local server is never proxied.
pub fn webview_args(s: &ProxySettings) -> Vec<String> {
    match route_of(s) {
        Route::System => vec![],
        Route::Direct => vec!["--no-proxy-server".into()],
        Route::Manual(url) => vec![format!("--proxy-server={url}"), "--proxy-bypass-list=<local>;localhost;127.0.0.1;[::1]".into()],
    }
}

/// Holds the saved setting and applies it to the app's HTTP clients.
pub struct ProxyService {
    file: PathBuf,
    settings: Mutex<ProxySettings>,
    yahoo: Arc<Yahoo>,
    capital: Arc<Capital>,
}

impl ProxyService {
    pub fn new(file: PathBuf, yahoo: Arc<Yahoo>, capital: Arc<Capital>) -> Self {
        Self { file, settings: Mutex::new(ProxySettings::default()), yahoo, capital }
    }

    /// The setting saved by a previous run (default: the system's), without applying it.
    pub fn read_saved(file: &std::path::Path) -> ProxySettings {
        std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| normalize(&v)).unwrap_or_default()
    }

    /// Loads the saved setting and applies it to the HTTP clients.
    pub fn load(&self) {
        let s = Self::read_saved(&self.file);
        self.apply(&s);
        *self.settings.lock().unwrap() = s;
    }

    fn apply(&self, s: &ProxySettings) {
        let route = route_of(s);
        self.yahoo.set_route(&route);
        self.capital.set_route(&route);
    }

    pub fn get(&self) -> Value {
        let s = self.settings.lock().unwrap().clone();
        json!({ "mode": s.mode, "server": s.server, "active": manual_proxy_url(&s).unwrap_or_else(|| "direct".into()) })
    }

    pub fn set(&self, input: &Value) -> Value {
        let next = normalize(input);
        if let Some(e) = next.error {
            return json!({ "ok": false, "error": e });
        }
        let _ = std::fs::create_dir_all(self.file.parent().unwrap_or(std::path::Path::new(".")));
        let _ = std::fs::write(&self.file, json!({ "mode": next.mode, "server": next.server }).to_string());
        self.apply(&next);
        *self.settings.lock().unwrap() = next;
        let mut out = self.get();
        out["ok"] = json!(true);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(t: &str) -> String {
        parse_proxy_server(t).unwrap().url
    }
    fn err(t: &str) -> String {
        parse_proxy_server(t).unwrap_err()
    }

    #[test]
    fn typed_addresses_are_normalized() {
        assert_eq!(url("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(url("  proxy.example.com:80  "), "http://proxy.example.com:80");
        assert_eq!(url("http://localhost:8080/"), "http://localhost:8080");
        assert_eq!(url("https://p.example.com:443"), "https://p.example.com:443");
        assert_eq!(url("socks5://127.0.0.1:1080"), "socks5://127.0.0.1:1080");
        assert_eq!(url("SOCKS://127.0.0.1:1080"), "socks5://127.0.0.1:1080");
        assert_eq!(url("socks5h://127.0.0.1:1080"), "socks5://127.0.0.1:1080");
        assert_eq!(url("http://[::1]:3128"), "http://[::1]:3128");
    }

    #[test]
    fn bad_addresses_say_what_to_fix() {
        assert!(err("").contains("host:port"));
        assert!(err("ftp://x:1").contains("Unsupported proxy type \"ftp\""));
        assert!(err("127.0.0.1").contains("port"));
        assert!(err("127.0.0.1:0").contains("port"));
        assert!(err("127.0.0.1:70000").contains("port"));
        assert!(err("127.0.0.1:80/path").contains("no path"));
        assert!(err("a;b:80").contains("isn't a proxy address"));
        assert!(err("a,b:80").contains("isn't a proxy address"));
        assert!(err("not a host:12").contains("isn't a proxy address") || err("not a host:12").contains("host"));
    }

    #[test]
    fn a_password_is_kept_in_the_url_but_the_app_refuses_it() {
        let p = parse_proxy_server("http://me:secret@proxy.example.com:8080").unwrap();
        assert_eq!((p.url.as_str(), p.auth), ("http://me:secret@proxy.example.com:8080", true));
        assert!(normalize(&json!({"mode":"manual","server":"me:secret@proxy.example.com:8080"})).error.unwrap().contains("password"));
    }

    #[test]
    fn the_saved_setting_is_normalized() {
        let n = |v: Value| normalize(&v);
        assert_eq!(n(Value::Null), ProxySettings::default());
        assert_eq!(n(json!({"mode":"bogus","server":5})), ProxySettings::default());
        assert_eq!(n(json!({"mode":"off","server":" 127.0.0.1:7890 "})), ProxySettings { mode: "off".into(), server: "127.0.0.1:7890".into(), error: None });
        assert!(n(json!({"mode":"manual","server":""})).error.unwrap().contains("host:port"));
        assert_eq!(n(json!({"mode":"off","server":"garbage"})).error, None, "only checked when used");
    }

    #[test]
    fn routes_and_webview_arguments_follow_the_mode() {
        let s = |v: Value| normalize(&v);
        assert_eq!(route_of(&s(json!({"mode":"off"}))), Route::Direct);
        assert_eq!(route_of(&s(json!({"mode":"system"}))), Route::System);
        assert_eq!(route_of(&s(json!({"mode":"manual","server":"127.0.0.1:7890"}))), Route::Manual("http://127.0.0.1:7890".into()));
        assert_eq!(route_of(&s(json!({"mode":"manual","server":"bad"}))), Route::Direct, "a proxy that can't be used means direct");
        assert_eq!(manual_proxy_url(&s(json!({"mode":"system","server":"127.0.0.1:7890"}))), None);
        assert!(webview_args(&s(json!({"mode":"system"}))).is_empty());
        assert_eq!(webview_args(&s(json!({"mode":"off"}))), ["--no-proxy-server"]);
        let manual = webview_args(&s(json!({"mode":"manual","server":"socks5://127.0.0.1:1080"})));
        assert_eq!(manual[0], "--proxy-server=socks5://127.0.0.1:1080");
        assert!(manual[1].contains("127.0.0.1"), "the app's own server stays direct");
    }

    #[test]
    fn typed_addresses_and_settings_match_the_node_code() {
        // `tests/fixtures/proxy-golden.json`: what `lib/proxy.mjs` answers (made by make-proxy-golden.mjs).
        let g: Value = serde_json::from_str(include_str!("../tests/fixtures/proxy-golden.json")).unwrap();
        for c in g["typed"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            match parse_proxy_server(text) {
                Ok(p) => assert_eq!((json!(p.url), json!(p.auth)), (c["url"].clone(), c["auth"].clone()), "{text:?}"),
                Err(e) => assert_eq!(json!(e), c["error"], "{text:?}"),
            }
        }
        for c in g["settings"].as_array().unwrap() {
            let n = normalize(&c["input"]);
            assert_eq!((json!(n.mode), json!(n.server), n.error.map(Value::from)), (c["mode"].clone(), c["server"].clone(), c.get("error").cloned()), "{}", c["input"]);
        }
    }

    #[tokio::test]
    async fn a_manual_proxy_really_carries_the_requests_and_direct_does_not() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let proxy = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = proxy.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut sock, _) = proxy.accept().await.unwrap();
            let mut buf = vec![0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
            String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string()
        });
        let client = build_client(&Route::Manual(format!("http://127.0.0.1:{port}")), std::time::Duration::from_secs(5));
        let body = client.get("http://upstream.invalid/api/x?y=1").send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "ok");
        assert_eq!(seen.await.unwrap(), "GET http://upstream.invalid/api/x?y=1 HTTP/1.1", "the proxy was asked for the address");
        // Direct: the same address is not reachable (nothing resolves it), proving the proxy was what answered above.
        let direct = build_client(&Route::Direct, std::time::Duration::from_secs(5));
        assert!(direct.get("http://upstream.invalid/api/x").send().await.is_err());
    }
}
