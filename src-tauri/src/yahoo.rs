//! The Yahoo Finance relay: chart bars, quotes and symbol search (port of `server.mjs`).

use crate::bars::{normalize_chart, Chart, ChartCfg};
use crate::error::ApiError;
use crate::timeframes::{parse_tf, yahoo_plan};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
pub const YAHOO_HOSTS: [&str; 2] = ["https://query1.finance.yahoo.com", "https://query2.finance.yahoo.com"];

/// JavaScript's `encodeURIComponent`.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');

fn component(s: &str) -> String {
    utf8_percent_encode(s, COMPONENT).to_string()
}

/// A query string the way `URLSearchParams` writes it.
fn query(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

const TIMEOUT: Duration = Duration::from_secs(12);

pub struct Yahoo {
    hosts: Vec<String>,
    client: std::sync::RwLock<reqwest::Client>,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
}

impl Default for Yahoo {
    fn default() -> Self {
        Self::with_hosts(YAHOO_HOSTS.iter().map(|h| h.to_string()).collect())
    }
}

impl Yahoo {
    pub fn with_hosts(hosts: Vec<String>) -> Self {
        let client = std::sync::RwLock::new(crate::proxy::build_client(&crate::proxy::Route::System, TIMEOUT));
        Self { hosts, client, cache: Mutex::new(HashMap::new()) }
    }

    /// Sends the next requests through another route (the network proxy setting).
    pub fn set_route(&self, route: &crate::proxy::Route) {
        *self.client.write().unwrap() = crate::proxy::build_client(route, TIMEOUT);
    }

    /// GET with a short cache and a fallback host. Yahoo rate-limits bursts, so the last good copy
    /// is served rather than failing.
    pub async fn get(&self, path_and_query: &str, ttl: Duration) -> Result<Value, ApiError> {
        let hit = self.cache.lock().unwrap().get(path_and_query).cloned();
        if let Some((t, data)) = &hit {
            if t.elapsed() < ttl {
                return Ok(data.clone());
            }
        }
        let mut last = ApiError::bad_gateway("Yahoo request failed");
        for host in &self.hosts {
            let client = self.client.read().unwrap().clone();
            let sent = client.get(format!("{host}{path_and_query}")).header("User-Agent", UA).header("Accept", "application/json").send().await;
            let r = match sent {
                Ok(r) => r,
                Err(e) => {
                    last = ApiError::bad_gateway(e.to_string());
                    continue;
                }
            };
            let status = r.status();
            let data: Option<Value> = r.json::<Value>().await.ok().filter(|v| !v.is_null());
            if let (true, Some(d)) = (status.is_success(), &data) {
                let mut cache = self.cache.lock().unwrap();
                if cache.len() > 400 {
                    cache.clear();
                }
                cache.insert(path_and_query.to_string(), (Instant::now(), d.clone()));
                return Ok(d.clone());
            }
            let desc = data
                .as_ref()
                .and_then(|d| d.pointer("/chart/error/description").or_else(|| d.pointer("/finance/error/description")))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let msg = desc.map(str::to_string).unwrap_or_else(|| format!("Yahoo HTTP {}", status.as_u16()));
            let not_found = status.as_u16() == 404;
            last = ApiError::new(if not_found { 404 } else { 502 }, msg);
            if not_found {
                break;
            }
        }
        match hit {
            Some((_, data)) if last.status != 404 => Ok(data),
            _ => Err(last),
        }
    }

    /// Bars for a symbol and timeframe. `live` asks for a few recent days only; `prepost` adds
    /// pre-market and after-hours bars (intraday only).
    pub async fn chart(&self, symbol: &str, tf: &str, live: bool, prepost: bool) -> Result<Value, ApiError> {
        let plan = parse_tf(tf).map(|t| yahoo_plan(&t)).ok_or_else(|| ApiError::new(400, format!("Unsupported timeframe {tf}")))?;
        let include = if prepost && !plan.daily { "true" } else { "false" };
        let period2 = (now_ms() / 60_000 * 60).to_string(); // rounded so the cache key is stable for a minute
        let range = plan.range.clone().unwrap_or_default();
        let mut pairs: Vec<(&str, &str)> = vec![("interval", &plan.interval), ("includePrePost", include)];
        if live {
            pairs.push(("range", &plan.live));
        } else if plan.full {
            pairs.push(("period1", "0"));
            pairs.push(("period2", &period2));
        } else {
            pairs.push(("range", &range));
        }
        // Yahoo keeps an option contract's intraday history only as 1-minute bars (the last 7 days):
        // other intraday timeframes are built from those.
        let from_minutes = !plan.daily && plan.interval != "1m";
        let enc = component(symbol);
        let minutes = || async {
            let one = query(&[("interval", "1m"), ("range", if live { "1d" } else { "7d" }), ("includePrePost", "false")]);
            let size = if plan.aggregate > 0 { plan.aggregate } else { plan.spacing };
            let json = self.get(&format!("/v8/finance/chart/{enc}?{one}"), Duration::from_millis(if live { 8000 } else { 60_000 })).await?;
            normalize_chart(&json, &ChartCfg { daily: false, spacing: 60, aggregate: if size > 60 { size } else { 0 }, prepost: false })
        };
        static OPTION: OnceLock<Regex> = OnceLock::new();
        let option = OPTION.get_or_init(|| Regex::new(r"^[A-Z.]{1,6}\d{6}[CP]\d{8}$").expect("valid regex"));
        if from_minutes && option.is_match(symbol) {
            return Ok(minutes().await?.to_json());
        }
        let json = self.get(&format!("/v8/finance/chart/{enc}?{}", query(&pairs)), Duration::from_millis(if live { 8000 } else { 60_000 })).await?;
        let cfg = ChartCfg { daily: plan.daily, spacing: plan.spacing, aggregate: plan.aggregate, prepost: prepost && !plan.daily };
        let mut out: Chart = normalize_chart(&json, &cfg)?;
        if from_minutes && out.bars.is_empty() && out.meta.kind == "OPTION" {
            out.bars = minutes().await?.bars;
        }
        Ok(out.to_json())
    }

    /// Last price, previous close and name for many symbols (Yahoo's spark endpoint, 20 per request).
    pub async fn quotes(&self, symbols: &[String]) -> Vec<Value> {
        let jobs = symbols.chunks(20).map(|chunk| async move {
            let path = format!("/v7/finance/spark?symbols={}&range=1d&interval=1d", component(&chunk.join(",")));
            let json = self.get(&path, Duration::from_secs(15)).await.ok()?;
            let results = json.pointer("/spark/result").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut out = Vec::new();
            for r in results {
                let empty = Value::Null;
                let m = r.pointer("/response/0/meta").unwrap_or(&empty);
                let symbol = r.get("symbol").and_then(Value::as_str).unwrap_or("").to_string();
                let Some(price) = m.get("regularMarketPrice").and_then(Value::as_f64).filter(|p| p.is_finite()) else { continue };
                let prev = m.get("chartPreviousClose").filter(|v| !v.is_null()).or_else(|| m.get("previousClose")).and_then(Value::as_f64);
                let text = |keys: &[&str]| keys.iter().find_map(|k| m.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty())).map(str::to_string);
                let hint = m.get("priceHint").and_then(Value::as_f64).filter(|p| p.fract() == 0.0).map(|p| p as i64).unwrap_or(2);
                out.push(json!({
                    "symbol": symbol,
                    "name": text(&["shortName", "longName"]).unwrap_or_else(|| symbol.clone()),
                    "price": price,
                    "prevClose": prev,
                    "change": prev.filter(|p| *p != 0.0).map(|p| (price - p) / p * 100.0),
                    "precision": hint,
                    "exchange": text(&["fullExchangeName", "exchangeName"]).unwrap_or_default(),
                }));
            }
            Some(out)
        });
        futures_util::future::join_all(jobs).await.into_iter().flatten().flatten().collect()
    }

    pub async fn search(&self, q: &str) -> Result<Value, ApiError> {
        let params = query(&[("q", q), ("quotesCount", "25"), ("newsCount", "0"), ("listsCount", "0"), ("enableFuzzyQuery", "false")]);
        let json = self.get(&format!("/v1/finance/search?{params}"), Duration::from_secs(300)).await?;
        let text = |x: &Value, keys: &[&str]| keys.iter().find_map(|k| x.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty())).map(str::to_string);
        let rows: Vec<Value> = json
            .get("quotes")
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|x| {
                let symbol = text(x, &["symbol"])?;
                if x.get("quoteType").and_then(Value::as_str) == Some("OPTION") {
                    return None;
                }
                Some(json!({
                    "symbol": symbol,
                    "name": text(x, &["shortname", "longname"]).unwrap_or_else(|| symbol.clone()),
                    "exchange": text(x, &["exchDisp", "exchange"]).unwrap_or_default(),
                    "type": text(x, &["typeDisp", "quoteType"]).unwrap_or_default(),
                    "quoteType": text(x, &["quoteType"]).unwrap_or_default(),
                }))
            })
            .collect();
        Ok(Value::Array(rows))
    }
}
