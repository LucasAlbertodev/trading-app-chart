//! Capital.com Public API: CFD indices, commodities, forex, shares and crypto (port of
//! `lib/capital.mjs`). Only read endpoints are used (session, markets, prices): no orders are
//! ever sent. The user-facing error texts are the same as the Node server's.

use crate::bars::BarOut;
use crate::error::ApiError;
use crate::timeframes::{aggregate_utc, base_plan, civil_from_days, days_from_civil, js_max, js_min, month_start, parse_tf, Agg, Bar, DAY};
use futures_util::future::{BoxFuture, Shared};
use futures_util::FutureExt;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

pub const DEMO_HOST: &str = "https://demo-api-capital.backend-capital.com";
pub const LIVE_HOST: &str = "https://api-capital.backend-capital.com";

/// Capital.com's own resolutions: (timeframe id, resolution).
const NATIVE: [(&str, &str); 8] = [
    ("1m", "MINUTE"), ("5m", "MINUTE_5"), ("15m", "MINUTE_15"), ("30m", "MINUTE_30"),
    ("1h", "HOUR"), ("4h", "HOUR_4"), ("1D", "DAY"), ("1W", "WEEK"),
];

fn res_seconds(res: &str) -> i64 {
    match res {
        "MINUTE" => 60,
        "MINUTE_5" => 300,
        "MINUTE_15" => 900,
        "MINUTE_30" => 1800,
        "HOUR" => 3600,
        "HOUR_4" => 14_400,
        "WEEK" => 7 * DAY,
        _ => DAY,
    }
}

pub fn is_epic(s: &str) -> bool {
    static EPIC: OnceLock<Regex> = OnceLock::new();
    EPIC.get_or_init(|| Regex::new(r"^[A-Za-z0-9._-]{1,40}$").expect("valid regex")).is_match(s)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub api_key: String,
    pub identifier: String,
    pub password: String,
    pub live: bool,
}

impl Config {
    pub fn configured(&self) -> bool {
        !self.api_key.is_empty() && !self.identifier.is_empty() && !self.password.is_empty()
    }

    pub fn env(&self) -> &'static str {
        if self.live { "live" } else { "demo" }
    }
}

#[derive(Clone)]
struct Session {
    cst: String,
    token: String,
    used: Instant,
    account_id: String,
}

/// What a request or the streaming socket needs to authenticate.
#[derive(Clone, Debug)]
pub struct Tokens {
    pub cst: String,
    pub token: String,
    pub account_id: String,
}

/// Limits of the API: 10 requests per second per user and 1 `POST /session` per second.
#[derive(Clone, Copy)]
pub struct Pacing {
    pub login_gap: Duration,
    pub slot_gap: Duration,
    pub retry_wait: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Self { login_gap: Duration::from_millis(1100), slot_gap: Duration::from_millis(120), retry_wait: Duration::from_millis(1500) }
    }
}

type LoginFuture = Shared<BoxFuture<'static, Result<Tokens, ApiError>>>;

#[derive(Default)]
struct State {
    session: Option<Session>,
    generation: u64, // bumped by every config change: a login that started before it is discarded
    info: HashMap<String, Info>,
}

#[derive(Clone)]
struct Info {
    name: String,
    kind: Option<String>,
    precision: Value,
    currency: String,
}

pub struct Capital {
    hosts: (String, String),
    client: std::sync::RwLock<reqwest::Client>,
    pacing: Pacing,
    config: Mutex<Config>,
    state: Mutex<State>,
    inflight: Mutex<Option<LoginFuture>>,
    last_login: Mutex<Option<Instant>>,
    next_slot: Mutex<Instant>,
    changes: watch::Sender<u64>,
}

/// Capital.com's error codes, in the language of the UI.
fn known_error(code: &str) -> Option<&'static str> {
    Some(match code {
        "error.invalid.details" => "Email/login o contraseña de la API key incorrectos.",
        "error.invalid.api.key" => "La API key no es válida (¿es de la cuenta demo o de la real?).",
        "error.null.api.key" => "Falta la API key.",
        "error.null.client.token" => "La sesión de Capital.com caducó.",
        "error.too-many.requests" => "Capital.com pide menos peticiones; reintentando en breve.",
        "error.not-found.epic" => "Ese instrumento no existe en Capital.com.",
        "error.invalid.from" | "error.invalid.to" => "Rango de fechas no válido.",
        "error.prices.not-found" => "Capital.com no tiene precios para ese período.",
        _ => return None,
    })
}

fn cap_error(code: Option<&str>, status: u16) -> ApiError {
    let code = code.filter(|c| !c.is_empty());
    let message = code.and_then(known_error).map(str::to_string).unwrap_or_else(|| format!("Capital.com: {}", code.map(str::to_string).unwrap_or_else(|| format!("HTTP {status}"))));
    ApiError::new(status, message)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map_or(false, |x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `a || b || c` over the named fields of an object.
fn first_truthy<'a>(m: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().filter_map(|k| m.get(*k)).find(|v| truthy(v))
}

fn finite(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|x| x.is_finite())
}

/// Decimals seen in prices like 21034.5 or 1.08512 (at most 6).
fn decimals_of(prices: &[f64]) -> i64 {
    let mut d = 0usize;
    for p in prices.iter().filter(|p| p.is_finite()) {
        let s = p.to_string();
        if let Some(i) = s.find('.') {
            d = d.max(s.len() - i - 1);
        }
    }
    d.min(6) as i64
}

fn type_name(t: &str) -> Option<&'static str> {
    Some(match t {
        "INDICES" => "Index CFD",
        "COMMODITIES" => "Commodity CFD",
        "CURRENCIES" => "Forex CFD",
        "SHARES" => "Stock CFD",
        "CRYPTOCURRENCIES" => "Crypto CFD",
        _ => return None,
    })
}

fn category(t: &str) -> &'static str {
    match t {
        "CURRENCIES" => "forex",
        "SHARES" => "stocks",
        "CRYPTOCURRENCIES" => "crypto",
        _ => "cfd",
    }
}

/// An object in which fields that are `None` are left out, like JSON of a JavaScript object with
/// `undefined` values.
fn object(fields: Vec<(&str, Option<Value>)>) -> Value {
    let mut m = Map::new();
    for (k, v) in fields {
        if let Some(v) = v {
            m.insert(k.to_string(), v);
        }
    }
    Value::Object(m)
}

fn shape_market(m: &Value) -> Value {
    let kind = m.get("instrumentType").and_then(Value::as_str);
    let change = finite(m.get("percentageChange"));
    object(vec![
        ("epic", m.get("epic").cloned()),
        ("name", first_truthy(m, &["instrumentName", "epic"]).cloned()),
        ("type", Some(json!(kind.and_then(type_name).map(str::to_string).or_else(|| kind.filter(|k| !k.is_empty()).map(str::to_string)).unwrap_or_else(|| "CFD".into())))),
        ("category", Some(json!(category(kind.unwrap_or(""))))),
        ("bid", m.get("bid").cloned()),
        ("offer", m.get("offer").cloned()),
        ("change", Some(change.map_or(Value::Null, |c| json!(c)))),
        ("status", m.get("marketStatus").cloned()),
    ])
}

/// `Date.parse("<snapshotTimeUTC>Z")` in whole seconds: `2026-12-30T14:15:00`, with an optional
/// fraction, or without seconds.
pub fn parse_utc(s: &str) -> Option<i64> {
    let (date, time) = s.split_once(['T', ' '])?;
    let mut d = date.splitn(3, '-');
    let (y, m, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let mut t = time.split(':');
    let h: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: i64 = match t.next() {
        Some(x) => x.split('.').next()?.parse().ok()?,
        None => 0,
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || h > 24 || min > 59 || sec > 59 {
        return None;
    }
    Some(days_from_civil(y, m, day) * DAY + h * 3600 + min * 60 + sec)
}

/// `new Date(t * 1000).toISOString().slice(0, 19)`.
pub fn iso(t: f64) -> String {
    let secs = t.floor() as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(DAY));
    let r = secs.rem_euclid(DAY);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", r / 3600, r % 3600 / 60, r % 60)
}

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// The price the platform draws: bid, else ask.
fn bid_or_ask(p: Option<&Value>) -> f64 {
    let p = match p {
        Some(p) => p,
        None => return f64::NAN,
    };
    finite(p.get("bid")).or_else(|| finite(p.get("ask"))).unwrap_or(f64::NAN)
}

fn bars_of(body: &Value) -> Vec<Bar> {
    let mut bars: Vec<Bar> = body
        .get("prices")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            let time = parse_utc(p.get("snapshotTimeUTC").and_then(Value::as_str)?)?;
            let close = bid_or_ask(p.get("closePrice"));
            if !close.is_finite() {
                return None;
            }
            Some(Bar {
                time,
                open: bid_or_ask(p.get("openPrice")),
                high: bid_or_ask(p.get("highPrice")),
                low: bid_or_ask(p.get("lowPrice")),
                close,
                volume: first_truthy(p, &["lastTradedVolume"]).and_then(Value::as_f64).unwrap_or(0.0),
            })
        })
        .collect();
    bars.sort_by_key(|b| b.time);
    bars
}

fn query(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

/// JavaScript's `encodeURIComponent`.
fn component(s: &str) -> String {
    use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
    const SET: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');
    utf8_percent_encode(s, SET).to_string()
}

impl Default for Capital {
    fn default() -> Self {
        Self::new(DEMO_HOST, LIVE_HOST, Pacing::default())
    }
}

const TIMEOUT: Duration = Duration::from_secs(15);

impl Capital {
    /// Sends the next requests through another route (the network proxy setting).
    pub fn set_route(&self, route: &crate::proxy::Route) {
        *self.client.write().unwrap() = crate::proxy::build_client(route, TIMEOUT);
    }

    pub fn new(demo_host: impl Into<String>, live_host: impl Into<String>, pacing: Pacing) -> Self {
        let client = std::sync::RwLock::new(crate::proxy::build_client(&crate::proxy::Route::System, TIMEOUT));
        Self {
            hosts: (demo_host.into(), live_host.into()),
            client,
            pacing,
            config: Mutex::new(Config::default()),
            state: Mutex::new(State::default()),
            inflight: Mutex::new(None),
            last_login: Mutex::new(None),
            next_slot: Mutex::new(Instant::now()),
            changes: watch::channel(0).0,
        }
    }

    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn configured(&self) -> bool {
        self.config.lock().unwrap().configured()
    }

    /// Replaces the credentials and forgets the session. Everything listening (the tick stream) is told.
    pub fn set_config(&self, c: Config) {
        *self.config.lock().unwrap() = Config { api_key: c.api_key.trim().to_string(), identifier: c.identifier.trim().to_string(), ..c };
        {
            let mut s = self.state.lock().unwrap();
            s.session = None;
            s.generation += 1;
            s.info.clear();
        }
        *self.inflight.lock().unwrap() = None;
        self.changes.send_modify(|n| *n += 1);
    }

    pub fn on_change(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn host(&self) -> &str {
        if self.config.lock().unwrap().live { &self.hosts.1 } else { &self.hosts.0 }
    }

    async fn sleep_until_slot(&self) {
        let at = {
            let mut next = self.next_slot.lock().unwrap();
            let at = (*next).max(Instant::now());
            *next = at + self.pacing.slot_gap;
            at
        };
        tokio::time::sleep_until(at.into()).await;
    }

    async fn do_login(self: Arc<Self>, generation: u64) -> Result<Tokens, ApiError> {
        let cfg = self.config();
        if !cfg.configured() {
            return Err(ApiError::new(401, "Capital.com no está configurado: añade email, API key y contraseña en ⚙ Fuentes de datos."));
        }
        let wait = {
            let last = self.last_login.lock().unwrap();
            last.map(|t| (t + self.pacing.login_gap).saturating_duration_since(Instant::now()))
        };
        if let Some(w) = wait.filter(|w| !w.is_zero()) {
            tokio::time::sleep(w).await;
        }
        *self.last_login.lock().unwrap() = Some(Instant::now());
        let client = self.client.read().unwrap().clone();
        let r = client
            .post(format!("{}/api/v1/session", self.host()))
            .header("X-CAP-API-KEY", &cfg.api_key)
            .json(&json!({ "identifier": cfg.identifier, "password": cfg.password, "encryptedPassword": false }))
            .send()
            .await
            .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
        let status = r.status();
        let header = |name: &str| r.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let (cst, token) = (header("cst"), header("x-security-token"));
        let body: Option<Value> = r.json().await.ok();
        if !status.is_success() {
            return Err(cap_error(body.as_ref().and_then(|b| b.get("errorCode")).and_then(Value::as_str), status.as_u16()));
        }
        let (Some(cst), Some(token)) = (cst.filter(|s| !s.is_empty()), token.filter(|s| !s.is_empty())) else {
            return Err(ApiError::bad_gateway("Capital.com no devolvió los tokens de sesión."));
        };
        let account_id = body.as_ref().and_then(|b| b.get("currentAccountId")).and_then(Value::as_str).unwrap_or("").to_string();
        let mut s = self.state.lock().unwrap();
        if s.generation == generation {
            s.session = Some(Session { cst: cst.clone(), token: token.clone(), used: Instant::now(), account_id: account_id.clone() });
        }
        Ok(Tokens { cst, token, account_id })
    }

    /// A valid session: the tokens last 10 minutes from their last use. Callers that ask while a
    /// login is under way share its result (a failed one too).
    pub async fn tokens(self: &Arc<Self>) -> Result<Tokens, ApiError> {
        {
            let s = self.state.lock().unwrap();
            if let Some(sess) = s.session.as_ref().filter(|x| x.used.elapsed() < Duration::from_secs(9 * 60)) {
                return Ok(Tokens { cst: sess.cst.clone(), token: sess.token.clone(), account_id: sess.account_id.clone() });
            }
        }
        let fut = {
            let mut slot = self.inflight.lock().unwrap();
            match slot.as_ref() {
                Some(f) => f.clone(),
                None => {
                    let generation = self.state.lock().unwrap().generation;
                    let me = self.clone();
                    let f: LoginFuture = async move {
                        let r = me.clone().do_login(generation).await;
                        if me.state.lock().unwrap().generation == generation {
                            *me.inflight.lock().unwrap() = None;
                        }
                        r
                    }
                    .boxed()
                    .shared();
                    *slot = Some(f.clone());
                    f
                }
            }
        };
        fut.await
    }

    /// The session was used just now (a ping on the socket counts).
    pub fn touch(&self) {
        if let Some(s) = self.state.lock().unwrap().session.as_mut() {
            s.used = Instant::now();
        }
    }

    /// The socket closed: the session may have expired, so the next call logs in again.
    pub fn forget_session(&self) {
        self.state.lock().unwrap().session = None;
    }

    async fn get(self: &Arc<Self>, path: &str) -> Result<Value, ApiError> {
        let mut retry = true;
        loop {
            let t = self.tokens().await?;
            self.sleep_until_slot().await;
            let client = self.client.read().unwrap().clone();
            let r = client
                .get(format!("{}{path}", self.host()))
                .header("CST", &t.cst)
                .header("X-SECURITY-TOKEN", &t.token)
                .send()
                .await
                .map_err(|e| ApiError::bad_gateway(e.to_string()))?;
            self.touch();
            let status = r.status();
            let body: Option<Value> = r.json().await.ok();
            if status.as_u16() == 401 && retry {
                self.forget_session();
                retry = false;
                continue;
            }
            if status.as_u16() == 429 && retry {
                tokio::time::sleep(self.pacing.retry_wait).await;
                retry = false;
                continue;
            }
            if !status.is_success() {
                return Err(cap_error(body.as_ref().and_then(|b| b.get("errorCode")).and_then(Value::as_str), status.as_u16()));
            }
            return Ok(body.unwrap_or(Value::Null));
        }
    }

    pub async fn status(self: &Arc<Self>) -> Value {
        let cfg = self.config();
        if !cfg.configured() {
            return json!({ "configured": false, "env": cfg.env() });
        }
        match self.tokens().await {
            Ok(t) => json!({ "configured": true, "ok": true, "env": cfg.env(), "account": t.account_id }),
            Err(e) => json!({ "configured": true, "ok": false, "env": cfg.env(), "error": e.message }),
        }
    }

    pub async fn search(self: &Arc<Self>, q: &str) -> Result<Value, ApiError> {
        let term: String = q.trim().chars().take(40).collect();
        if term.is_empty() {
            return Ok(json!([]));
        }
        let body = self.get(&format!("/api/v1/markets?searchTerm={}", component(&term))).await?;
        let rows: Vec<Value> = body.get("markets").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or_default().iter().take(25).map(shape_market).collect();
        Ok(Value::Array(rows))
    }

    async fn market_info(self: &Arc<Self>, epic: &str) -> Result<Info, ApiError> {
        if let Some(i) = self.state.lock().unwrap().info.get(epic) {
            return Ok(i.clone());
        }
        let b = self.get(&format!("/api/v1/markets/{}", component(epic))).await?;
        let snap = b.get("snapshot");
        let instrument = b.get("instrument");
        let precision = match snap.and_then(|s| s.get("decimalPlacesFactor")).filter(|v| finite(Some(v)).is_some()) {
            Some(v) => v.clone(),
            None => json!(decimals_of(&[finite(snap.and_then(|s| s.get("bid"))).unwrap_or(f64::NAN), finite(snap.and_then(|s| s.get("offer"))).unwrap_or(f64::NAN)])),
        };
        let text = |k: &str| instrument.and_then(|i| i.get(k)).filter(|v| truthy(v)).and_then(Value::as_str).map(str::to_string);
        let info = Info {
            name: text("name").unwrap_or_else(|| epic.to_string()),
            kind: instrument.and_then(|i| i.get("type")).and_then(Value::as_str).map(str::to_string),
            precision,
            currency: text("currency").unwrap_or_default(),
        };
        self.state.lock().unwrap().info.insert(epic.to_string(), info.clone());
        Ok(info)
    }

    async fn fetch_prices(self: &Arc<Self>, epic: &str, res: &str, before: Option<f64>) -> Result<Vec<Bar>, ApiError> {
        let mut pairs: Vec<(&str, String)> = vec![("resolution", res.into()), ("max", "1000".into())];
        if let Some(b) = before {
            pairs.push(("to", iso(b - 1.0)));
            pairs.push(("from", iso(b - 1000.0 * res_seconds(res) as f64)));
        }
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let body = self.get(&format!("/api/v1/prices/{}?{}", component(epic), query(&pairs))).await?;
        Ok(bars_of(&body))
    }

    /// Candles of an epic. `before`: time (UTC for intraday, the date for D/W/M) of the first bar the
    /// chart already has; `want`: just the latest bars; `after`: the next page when replaying forward.
    /// The answer is `{ meta, bars, full }`, `full` meaning there may be more history.
    pub async fn candles(self: &Arc<Self>, epic: &str, tf_id: &str, before: Option<f64>, want: Option<f64>, after: Option<f64>) -> Result<Value, ApiError> {
        if !is_epic(epic) {
            return Err(ApiError::new(400, "Instrumento no válido"));
        }
        let Some(tf) = parse_tf(tf_id) else { return Err(ApiError::new(400, "Temporalidad no válida")) };
        if let Some(b) = before {
            if !(b > 315_532_800.0 && b < now_secs() + 7.0 * DAY as f64) {
                return Err(ApiError::new(400, "Fecha no válida"));
            }
        }
        let plan = base_plan(&tf, &NATIVE).ok_or_else(|| ApiError::new(400, "Temporalidad no válida"))?;
        let res = plan.native.as_str();
        let res_sec = res_seconds(res) as f64;
        let info = self.market_info(epic).await.ok();

        let mut raw: Vec<Bar>;
        let mut full = true;
        if let Some(after) = after {
            // Replay moving forward: the next page of candles after a time.
            if !(after > 315_532_800.0 && after < now_secs()) {
                return Err(ApiError::new(400, "Fecha no válida"));
            }
            let (from, to) = (iso(after + 1.0), iso(now_secs().min(after + 1000.0 * res_sec)));
            let path = format!("/api/v1/prices/{}?{}", component(epic), query(&[("resolution", res), ("max", "1000"), ("from", &from), ("to", &to)]));
            let body = match self.get(&path).await {
                Ok(b) => b,
                Err(e) if e.status == 404 => json!({ "prices": [] }),
                Err(e) => return Err(e),
            };
            raw = bars_of(&body).into_iter().filter(|b| b.time as f64 > after).collect();
            full = !raw.is_empty();
        } else if let Some(want) = want {
            let max = (1000.0f64).min((want * plan.factor as f64).ceil() + plan.factor as f64);
            let path = format!("/api/v1/prices/{}?{}", component(epic), query(&[("resolution", res), ("max", &fmt_js(max))]));
            raw = bars_of(&self.get(&path).await?);
            full = false;
        } else {
            // More pages when the timeframe is built by grouping (45m from 15m, M from days).
            let factor = plan.factor;
            let pages = if before.is_none() { 3.min(1.max((factor + 2) / 3)) } else { 2.min(factor) };
            let mut end = before.map(|b| if tf.daily { b - DAY as f64 / 2.0 } else { b });
            raw = Vec::new();
            let (mut k, mut empty) = (0i64, 0i64);
            while k < pages + empty && empty < 4 {
                let page = match self.fetch_prices(epic, res, end).await {
                    Ok(p) => p,
                    Err(e) => {
                        if !raw.is_empty() {
                            break;
                        }
                        static RANGE: OnceLock<Regex> = OnceLock::new();
                        let range_error = RANGE.get_or_init(|| Regex::new("período|fechas").expect("valid regex")).is_match(&e.message);
                        if e.status == 404 || range_error {
                            if end.is_none() {
                                return Err(e);
                            }
                            Vec::new()
                        } else {
                            return Err(e);
                        }
                    }
                };
                if page.is_empty() {
                    let Some(e) = end else { break };
                    empty += 1; // a weekend or a holiday: go back another block
                    end = Some(e - 1000.0 * res_sec);
                    k += 1;
                    continue;
                }
                let last = page[page.len() - 1].time;
                let first = page[0].time;
                let mut merged = page;
                merged.extend(raw.iter().filter(|b| b.time > last));
                raw = merged;
                end = Some(first as f64);
                k += 1;
            }
            if raw.is_empty() && before.is_some() {
                full = false;
            }
        }

        // The time of day (UTC) at which Capital.com's daily candles start, so ticks land in the same bar.
        let mut day_start = None;
        if tf.daily && !raw.is_empty() {
            let mut counts: Vec<(i64, usize)> = Vec::new();
            for b in &raw {
                let s = b.time.rem_euclid(DAY);
                match counts.iter_mut().find(|(k, _)| *k == s) {
                    Some(c) => c.1 += 1,
                    None => counts.push((s, 1)),
                }
            }
            let mut best = counts[0];
            for c in &counts[1..] {
                if c.1 > best.1 {
                    best = *c;
                }
            }
            day_start = Some(best.0);
        }
        if tf.daily {
            for b in raw.iter_mut() {
                b.time = candle_label(b.time, res);
            }
        }
        if let Some(before) = before {
            raw.retain(|b| (b.time as f64) < before);
        }

        let bars: Vec<Bar> = if tf.unit == 'M' {
            let mut order: Vec<i64> = Vec::new();
            let mut groups: HashMap<i64, Bar> = HashMap::new();
            for b in &raw {
                let k = month_start(b.time);
                match groups.get_mut(&k) {
                    None => {
                        order.push(k);
                        groups.insert(k, Bar { time: k, ..*b });
                    }
                    Some(g) => {
                        g.high = js_max(g.high, b.high);
                        g.low = js_min(g.low, b.low);
                        g.close = b.close;
                        g.volume += b.volume;
                    }
                }
            }
            order.iter().map(|k| groups[k]).collect()
        } else if matches!(plan.agg, Agg::Seconds(_)) && !tf.daily {
            aggregate_utc(&raw, &tf)
        } else {
            raw
        };

        let closes: Vec<f64> = bars.iter().rev().take(20).rev().map(|b| b.close).collect();
        let precision = info.as_ref().map(|i| i.precision.clone()).filter(|p| !p.is_null()).unwrap_or_else(|| json!(decimals_of(&closes)));
        let env = self.config().env();
        let out: Vec<BarOut> = bars.iter().map(BarOut::from).collect();
        Ok(json!({
            "meta": {
                "symbol": epic,
                "name": info.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| epic.to_string()),
                "exchange": format!("Capital.com{}", if env == "demo" { " (demo)" } else { "" }),
                "currency": info.as_ref().map(|i| i.currency.clone()).unwrap_or_default(),
                "type": if info.as_ref().and_then(|i| i.kind.as_deref()) == Some("CURRENCIES") { "forex" } else { "cfd" },
                "precision": precision,
                "dayStart": day_start,
            },
            "bars": out,
            "full": full,
        }))
    }

    /// Price, previous close and name for a list of epics (watchlist, alerts).
    pub async fn quotes(self: &Arc<Self>, epics: &[String]) -> Result<Value, ApiError> {
        let list: Vec<&String> = epics.iter().filter(|s| is_epic(s)).take(50).collect();
        if list.is_empty() {
            return Ok(json!([]));
        }
        let joined = list.iter().map(|s| component(s)).collect::<Vec<_>>().join(",");
        let body = self.get(&format!("/api/v1/markets?epics={joined}")).await?;
        let items = body.get("marketDetails").filter(|v| truthy(v)).or_else(|| body.get("markets")).and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or_default();
        let rows: Vec<Value> = items
            .iter()
            .map(|m| {
                let inst = m.get("instrument").filter(|v| truthy(v)).unwrap_or(m);
                let snap = m.get("snapshot").filter(|v| truthy(v)).unwrap_or(m);
                let price = if finite(snap.get("bid")).is_some() { snap.get("bid") } else { snap.get("offer") };
                let pct = finite(snap.get("percentageChange"));
                let price_num = finite(price);
                let precision = match snap.get("decimalPlacesFactor").filter(|v| finite(Some(v)).is_some()) {
                    Some(v) => v.clone(),
                    None => json!(decimals_of(&[finite(snap.get("bid")).unwrap_or(f64::NAN), finite(snap.get("offer")).unwrap_or(f64::NAN)])),
                };
                object(vec![
                    ("symbol", inst.get("epic").cloned()),
                    ("price", price.cloned()),
                    ("change", Some(pct.map_or(Value::Null, |c| json!(c)))),
                    ("prevClose", Some(match (pct, price_num) { (Some(p), Some(x)) => json!(x / (1.0 + p / 100.0)), _ => Value::Null })),
                    ("precision", Some(precision)),
                    ("name", first_truthy(inst, &["name", "instrumentName", "epic"]).cloned()),
                ])
            })
            .collect();
        Ok(Value::Array(rows))
    }
}

/// A number the way JavaScript prints it in a URL (`2000`, not `2000.0`).
fn fmt_js(x: f64) -> String {
    if x.fract() == 0.0 { format!("{}", x as i64) } else { x.to_string() }
}

/// The date label of a daily or weekly candle of Capital.com: it starts at 00:00 UTC or the evening before.
fn candle_label(t: i64, res: &str) -> i64 {
    let day = (t + DAY / 2).div_euclid(DAY) * DAY;
    if res == "WEEK" {
        let d = day / DAY;
        return (d - (d + 3).rem_euclid(7)) * DAY;
    }
    day
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_times_and_iso_round_trip() {
        let t = parse_utc("2026-12-30T14:15:00").unwrap();
        assert_eq!(iso(t as f64), "2026-12-30T14:15:00");
        assert_eq!(parse_utc("2026-12-30T14:15:00.123"), Some(t));
        assert_eq!(parse_utc("2026-12-30T14:15"), Some(t));
        assert_eq!(parse_utc("nonsense"), None);
        assert_eq!(parse_utc("2026-13-30T14:15:00"), None);
    }

    #[test]
    fn errors_use_the_known_texts_and_fall_back_to_the_code() {
        assert_eq!(cap_error(Some("error.invalid.details"), 401).message, "Email/login o contraseña de la API key incorrectos.");
        assert_eq!(cap_error(Some("error.weird"), 400).message, "Capital.com: error.weird");
        assert_eq!(cap_error(None, 503).message, "Capital.com: HTTP 503");
        assert_eq!(cap_error(None, 503).status, 503);
    }

    #[test]
    fn decimals_and_labels() {
        assert_eq!(decimals_of(&[21034.5, 21034.25]), 2);
        assert_eq!(decimals_of(&[1.08512, f64::NAN]), 5);
        assert_eq!(decimals_of(&[100.0]), 0);
        assert_eq!(decimals_of(&[1.23456789]), 6);
        // A daily candle starting the evening before belongs to the next day.
        let evening = days_from_civil(2026, 12, 29) * DAY + 22 * 3600;
        assert_eq!(candle_label(evening, "DAY"), days_from_civil(2026, 12, 30) * DAY);
        assert_eq!(candle_label(evening, "WEEK"), days_from_civil(2026, 12, 28) * DAY);
        assert!(is_epic("US100") && is_epic("BTC.USD") && !is_epic("") && !is_epic("a b") && !is_epic(&"x".repeat(41)));
    }
}
