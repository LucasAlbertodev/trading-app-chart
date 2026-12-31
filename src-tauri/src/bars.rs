//! Turning a Yahoo chart answer into the bars the UI draws: the port of `normalizeChart` in
//! `server.mjs` and of `lib/clean-bars.mjs`.

use crate::error::ApiError;
use crate::timeframes::{aggregate_sessions, session_start, Bar, DAY};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// How a timeframe's bars are built (from `yahoo_plan`).
#[derive(Clone, Debug, Default)]
pub struct ChartCfg {
    pub daily: bool,
    /// Base bar length in seconds; points closer together than this are merged.
    pub spacing: i64,
    /// Seconds to group the base bars into, or 0.
    pub aggregate: i64,
    pub prepost: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Meta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub currency: String,
    pub exchange: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub precision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(rename = "tzOffset")]
    pub tz_offset: i64,
    /// Seconds after midnight, chart time.
    #[serde(rename = "sessionOpen")]
    pub session_open: Option<f64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct BarOut {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl From<&Bar> for BarOut {
    fn from(b: &Bar) -> Self {
        Self { time: b.time, open: b.open, high: b.high, low: b.low, close: b.close, volume: b.volume }
    }
}

#[derive(Debug)]
pub struct Chart {
    pub meta: Meta,
    pub bars: Vec<Bar>,
}

impl Chart {
    pub fn to_json(&self) -> Value {
        let bars: Vec<BarOut> = self.bars.iter().map(BarOut::from).collect();
        serde_json::json!({ "meta": self.meta, "bars": bars })
    }
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}

/// Removes bad prints from intraday bars (see the notes in `lib/clean-bars.mjs`): a wick or an
/// open/close that reaches far beyond the neighbouring bars is clipped back to their range.
pub fn clean_spikes(bars: Vec<Bar>) -> Vec<Bar> {
    const K: usize = 5;
    const MIN_TOL: f64 = 0.02;
    const VOL_MULT: f64 = 6.0;
    const SKIP_LAST: usize = 2;
    let n = bars.len();
    if n < 2 * K + 1 {
        return bars;
    }
    let rel: Vec<f64> = bars.iter().map(|b| if b.close > 0.0 { (b.close - b.open).abs() / b.close } else { 0.0 }).collect();
    let mut out = bars.clone();
    for i in 0..n.saturating_sub(SKIP_LAST) {
        let a = i.saturating_sub(K);
        let z = (i + K).min(n - 1);
        let mut bodies: Vec<f64> = Vec::new();
        let mut ranges: Vec<f64> = Vec::new();
        for j in a..=z {
            if j == i {
                continue;
            }
            bodies.push(bars[j].open);
            bodies.push(bars[j].close);
            ranges.push(rel[j]);
        }
        // The neighbours' price band, ignoring their two most extreme values on each side.
        bodies.sort_by(|x, y| x.total_cmp(y));
        let trim = if bodies.len() >= 12 { 2 } else { 0 };
        let lo = bodies[trim];
        let hi = bodies[bodies.len() - 1 - trim];
        ranges.sort_by(|x, y| x.total_cmp(y));
        let median = ranges[ranges.len() >> 1];
        let tol = MIN_TOL.max(if median.is_finite() { median } else { 0.0 } * VOL_MULT);
        let b = &mut out[i];
        let max_ok = hi * (1.0 + tol);
        let min_ok = lo * (1.0 - tol);
        if b.open > max_ok || b.open < min_ok {
            b.open = clamp(b.open, lo, hi);
        }
        if b.close > max_ok || b.close < min_ok {
            b.close = clamp(b.close, lo, hi);
        }
        let top = b.open.max(b.close);
        let bot = b.open.min(b.close);
        if b.high > top.max(hi) * (1.0 + tol) {
            b.high = top.max(hi);
        }
        if b.low < bot.min(lo) * (1.0 - tol) {
            b.low = bot.min(lo);
        }
        b.high = b.high.max(top);
        b.low = b.low.min(bot);
    }
    out
}

fn finite(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|x| x.is_finite())
}

/// `a || b || c` over strings: the first that is present and not empty.
fn first_text<'a>(m: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| m.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()))
}

/// Session opens from a chart answer's meta, in chart time: `starts` (each day's open) and `open`
/// (today's, as seconds after midnight). US option contracts trade from 9:30 New York.
fn session_opens(m: &Value, off: f64, prepost: bool) -> (Vec<i64>, Option<f64>) {
    let day = DAY as f64;
    let option = m.get("instrumentType").and_then(Value::as_str) == Some("OPTION");
    let at = |p: Option<&Value>| -> Option<f64> {
        let p = p?;
        let start = finite(p.get("start"))?;
        if let Some(end) = finite(p.get("end")) {
            if end <= start {
                return None;
            }
        }
        if !option {
            return Some(start + off);
        }
        let g = finite(p.get("gmtoffset")).unwrap_or(off);
        Some(((start + g) / day).floor() * day + 9.5 * 3600.0 - g + off)
    };
    let mut lists: Vec<&Value> = Vec::new();
    match m.get("tradingPeriods") {
        Some(tp) if tp.is_array() => lists.push(tp),
        Some(tp) if tp.is_object() => {
            if prepost && !option {
                if let Some(pre) = tp.get("pre") {
                    lists.push(pre);
                }
            }
            if let Some(regular) = tp.get("regular") {
                lists.push(regular);
            }
        }
        _ => {}
    }
    fn flatten<'a>(list: &'a Value, out: &mut Vec<&'a Value>) {
        if let Some(items) = list.as_array() {
            for it in items {
                if it.is_array() { flatten(it, out) } else { out.push(it) }
            }
        }
    }
    let mut by_day: BTreeMap<i64, f64> = BTreeMap::new(); // chart day -> its earliest open
    for list in lists {
        let mut periods = Vec::new();
        flatten(list, &mut periods);
        for p in periods {
            let Some(s) = at(Some(p)) else { continue };
            let d = (s / day).floor() as i64;
            match by_day.get(&d) {
                Some(&cur) if cur <= s => {}
                _ => {
                    by_day.insert(d, s);
                }
            }
        }
    }
    let cur = m.get("currentTradingPeriod");
    let today = if prepost && !option { at(cur.and_then(|c| c.get("pre"))) } else { None }.or_else(|| at(cur.and_then(|c| c.get("regular"))));
    let mut starts: Vec<f64> = by_day.into_values().collect();
    starts.sort_by(|a, b| a.total_cmp(b));
    (starts.into_iter().map(|s| s as i64).collect(), today.map(|t| ((t % day) + day) % day))
}

pub fn normalize_chart(json: &Value, cfg: &ChartCfg) -> Result<Chart, ApiError> {
    let res = json.pointer("/chart/result/0").filter(|v| !v.is_null());
    let Some(res) = res else {
        let desc = json.pointer("/chart/error/description").and_then(Value::as_str).filter(|s| !s.is_empty());
        return Err(ApiError::new(404, desc.unwrap_or("No data")));
    };
    let empty = Value::Null;
    let m = res.get("meta").filter(|v| v.is_object()).unwrap_or(&empty);
    let ts = res.get("timestamp").and_then(Value::as_array).cloned().unwrap_or_default();
    let q = res.pointer("/indicators/quote/0").unwrap_or(&empty);
    let off = finite(m.get("gmtoffset")).unwrap_or(0.0); // show times in the exchange's local time

    let at = |name: &str, i: usize| finite(q.get(name).and_then(|a| a.get(i)));
    let mut bars: Vec<Bar> = Vec::new();
    for (i, stamp) in ts.iter().enumerate() {
        let (Some(o), Some(h), Some(l), Some(c)) = (at("open", i), at("high", i), at("low", i), at("close", i)) else { continue };
        let Some(stamp) = finite(Some(stamp)) else { continue };
        let mut t = stamp + off;
        if cfg.daily {
            t = (t / DAY as f64).floor() * DAY as f64;
        }
        bars.push(Bar { time: t as i64, open: o, high: h, low: l, close: c, volume: at("volume", i).unwrap_or(0.0) });
    }
    bars.sort_by_key(|b| b.time);

    // Merge points that are closer together than one bar (Yahoo appends a live/closing point).
    let mut merged: Vec<Bar> = Vec::new();
    for b in &bars {
        match merged.last_mut() {
            Some(prev) if b.time - prev.time < cfg.spacing => {
                prev.high = prev.high.max(b.high);
                prev.low = prev.low.min(b.low);
                prev.close = b.close;
                prev.volume = prev.volume.max(b.volume);
            }
            _ => merged.push(*b),
        }
    }
    bars = merged;

    // Yahoo adds a zero-volume "official close" point at the end of a session: fold it into the
    // session's last real bar instead of showing a flat extra candle.
    if !cfg.daily {
        let mut keep = vec![true; bars.len()];
        for i in 0..bars.len() {
            let b = bars[i];
            if i == 0 {
                continue;
            }
            let prev = bars[i - 1];
            let next_other_day = bars.get(i + 1).map(|n| n.time.div_euclid(DAY) != b.time.div_euclid(DAY));
            let is_close_print = b.volume == 0.0 && b.open == b.close && b.high == b.low && prev.volume > 0.0 && next_other_day.unwrap_or(true);
            if is_close_print {
                let p = &mut bars[i - 1];
                p.close = b.close;
                p.high = p.high.max(b.close);
                p.low = p.low.min(b.close);
                keep[i] = false;
            }
        }
        let mut it = keep.into_iter();
        bars.retain(|_| it.next().unwrap_or(true));
    }

    // Bad prints (mostly pre-market / after-hours) would squash the chart; clip them.
    if !cfg.daily {
        bars = clean_spikes(bars);
    }

    // Grouped timeframes restart at each session's open (from Yahoo's trading periods).
    let sess = if cfg.daily { None } else { Some(session_opens(m, off, cfg.prepost)) };
    if cfg.aggregate > 0 {
        let (starts, _) = sess.as_ref().expect("grouped timeframes are intraday");
        let anchor = |t: i64| session_start(t, starts);
        bars = if starts.is_empty() { aggregate_sessions(&bars, cfg.aggregate, None) } else { aggregate_sessions(&bars, cfg.aggregate, Some(&anchor)) };
    }

    let price_hint = finite(m.get("priceHint")).filter(|p| p.fract() == 0.0).map(|p| p as i64).unwrap_or(2);
    let symbol = m.get("symbol").and_then(Value::as_str).map(str::to_string);
    let meta = Meta {
        name: first_text(m, &["longName", "shortName", "symbol"]).map(str::to_string),
        symbol,
        currency: first_text(m, &["currency"]).unwrap_or("").to_string(),
        exchange: first_text(m, &["fullExchangeName", "exchangeName"]).unwrap_or("").to_string(),
        kind: first_text(m, &["instrumentType"]).unwrap_or("").to_string(),
        precision: price_hint,
        price: finite(m.get("regularMarketPrice")),
        tz_offset: off as i64,
        session_open: sess.and_then(|(_, open)| open),
    };
    Ok(Chart { meta, bars })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bar(time: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { time, open: o, high: h, low: l, close: c, volume: v }
    }

    #[test]
    fn a_stray_wick_is_clipped_but_a_real_jump_survives() {
        let mut bars: Vec<Bar> = (0..30).map(|i| bar(i * 300, 100.0, 101.0, 99.0, 100.5, 10.0)).collect();
        bars[10].low = 20.0; // a bad print far below
        let out = clean_spikes(bars.clone());
        assert!(out[10].low >= 99.0, "{}", out[10].low);
        // A genuine jump moves the bars around it too, so it stays.
        let mut jump = bars.clone();
        for b in jump.iter_mut().skip(15) {
            b.open = 130.0; b.high = 131.0; b.low = 129.0; b.close = 130.5;
        }
        let out = clean_spikes(jump);
        assert_eq!(out[20].close, 130.5);
        // Too few bars: nothing to compare with.
        assert_eq!(clean_spikes(bars[..8].to_vec()).len(), 8);
    }

    #[test]
    fn no_result_is_a_404_with_yahoos_description() {
        let err = normalize_chart(&json!({ "chart": { "result": null, "error": { "description": "No data found" } } }), &ChartCfg::default()).unwrap_err();
        assert_eq!((err.status, err.message.as_str()), (404, "No data found"));
        let err = normalize_chart(&json!({}), &ChartCfg::default()).unwrap_err();
        assert_eq!(err.message, "No data");
    }

    #[test]
    fn rows_with_missing_values_are_skipped_and_times_use_the_exchange_offset() {
        let j = json!({ "chart": { "result": [{
            "meta": { "symbol": "X", "gmtoffset": -18000, "priceHint": 3, "regularMarketPrice": 5.5, "longName": "Ex Corp" },
            "timestamp": [1000, 1300, 1600],
            "indicators": { "quote": [{ "open": [1.0, null, 3.0], "high": [2.0, 2.0, 4.0], "low": [0.5, 0.5, 2.5], "close": [1.5, 1.5, 3.5], "volume": [10, 20, null] }] }
        }] } });
        let c = normalize_chart(&j, &ChartCfg { spacing: 300, ..Default::default() }).unwrap();
        assert_eq!(c.bars.iter().map(|b| b.time).collect::<Vec<_>>(), vec![1000 - 18000, 1600 - 18000]);
        assert_eq!(c.bars[1].volume, 0.0);
        let meta = serde_json::to_value(&c.meta).unwrap();
        assert_eq!(meta["precision"], 3);
        assert_eq!(meta["name"], "Ex Corp");
        assert_eq!(meta["tzOffset"], -18000);
        assert!(meta["sessionOpen"].is_null());
        assert_eq!(meta["currency"], "");
    }

    #[test]
    fn cleaning_matches_the_node_code_on_series_with_bad_prints() {
        // `tests/fixtures/clean-bars-golden.json`: inputs and what `lib/clean-bars.mjs` made of them.
        let text = include_str!("../tests/fixtures/clean-bars-golden.json");
        let cases: Vec<serde_json::Value> = serde_json::from_str(text).unwrap();
        let read = |v: &serde_json::Value| -> Vec<Bar> {
            v.as_array().unwrap().iter().map(|b| bar(b["time"].as_i64().unwrap(), b["open"].as_f64().unwrap(), b["high"].as_f64().unwrap(), b["low"].as_f64().unwrap(), b["close"].as_f64().unwrap(), b["volume"].as_f64().unwrap())).collect()
        };
        let mut changed = 0;
        for (n, case) in cases.iter().enumerate() {
            let (input, want) = (read(&case["bars"]), read(&case["cleaned"]));
            let got = clean_spikes(input.clone());
            assert_eq!(got.len(), want.len(), "series {n}");
            for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                assert!(((g.open - w.open).abs() + (g.high - w.high).abs() + (g.low - w.low).abs() + (g.close - w.close).abs()) < 1e-9 * w.close.max(1.0), "series {n} bar {i}: {g:?} != {w:?}");
            }
            changed += got.iter().zip(&input).filter(|(g, i)| g != i).count();
        }
        assert!(changed >= 6, "the series must contain bad prints to clean, only {changed} bars changed");
    }
}
