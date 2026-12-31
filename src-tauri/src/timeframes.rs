//! Timeframes and bar grouping: the parts of `public/js/timeframes.js` the server uses.
//! Any number of minutes (1-1440) or hours (1-24), plus D, W and M. Ids are short and stable
//! ("1m", "45m", "1h", "4h", "1D", "1W", "1M").

use std::collections::HashMap;

pub const DAY: i64 = 86_400;
const MONTH_SEC: i64 = 2_629_800; // an average month

#[derive(Clone, Debug, PartialEq)]
pub struct Tf {
    pub id: String,
    pub n: i64,
    pub unit: char,
    pub sec: i64,
    pub daily: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

fn unit_seconds(unit: char) -> Option<i64> {
    match unit {
        'm' => Some(60),
        'h' => Some(3600),
        'D' => Some(DAY),
        'W' => Some(7 * DAY),
        'M' => Some(MONTH_SEC),
        _ => None,
    }
}

/// The timeframe of n units (m, h, D, W or M) in its canonical form, or None if it isn't one.
pub fn make_tf(n: i64, unit: char) -> Option<Tf> {
    let per = unit_seconds(unit)?;
    if n < 1 {
        return None;
    }
    if unit == 'm' {
        if n > 1440 {
            return None;
        }
        if n % 60 == 0 {
            return make_tf(n / 60, 'h'); // 60 -> 1h, 240 -> 4h
        }
    }
    if unit == 'h' {
        if n > 24 {
            return None;
        }
        if n == 24 {
            return make_tf(1, 'D');
        }
    }
    let daily = matches!(unit, 'D' | 'W' | 'M');
    if daily && n != 1 {
        return None; // no 2D, 2W, 3M (yet)
    }
    Some(Tf { id: format!("{n}{unit}"), n, unit, sec: n * per, daily })
}

fn unit_word(word: &str) -> Option<char> {
    Some(match word {
        "min" | "mins" | "minute" | "minutes" => 'm',
        "h" | "hr" | "hrs" | "hour" | "hours" => 'h',
        "d" | "day" | "days" => 'D',
        "w" | "wk" | "wks" | "week" | "weeks" => 'W',
        "mo" | "mon" | "mos" | "mth" | "month" | "months" => 'M',
        _ => return None,
    })
}

/// A typed timeframe -> timeframe, or None. '45' and '45m' are 45 minutes, '4h' 4 hours,
/// 'D' / '1D' a day, 'W' a week, 'M' / '1M' a month (but '1m' a minute).
pub fn parse_tf(text: &str) -> Option<Tf> {
    let s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    let word = &s[digits.len()..];
    if digits.len() > 4 || word.len() > 7 || !word.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    if digits.is_empty() && word.is_empty() {
        return None;
    }
    let n: i64 = if digits.is_empty() { 1 } else { digits.parse().ok()? };
    let unit = if word.is_empty() {
        if digits.is_empty() { return None } else { 'm' }
    } else if word == "m" {
        'm'
    } else if word == "M" {
        'M'
    } else {
        unit_word(&word.to_ascii_lowercase())?
    };
    make_tf(n, unit)
}

/// Yahoo's own intervals: (timeframe id, Yahoo interval).
const YAHOO_NATIVE: [(&str, &str); 9] = [
    ("1m", "1m"), ("2m", "2m"), ("5m", "5m"), ("15m", "15m"), ("30m", "30m"),
    ("1h", "60m"), ("1D", "1d"), ("1W", "1wk"), ("1M", "1mo"),
];

fn yahoo_native(id: &str) -> Option<&'static str> {
    YAHOO_NATIVE.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

/// Days of intraday history Yahoo serves per interval: 1m about a week, hourly two years, the rest 60 days.
fn yahoo_days(base: &Tf) -> i64 {
    match base.id.as_str() {
        "1m" => 7,
        "1h" => 730,
        _ => 60,
    }
}

/// Yahoo request settings for a timeframe. `spacing` is the base bar length in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct YahooPlan {
    pub interval: String,
    pub range: Option<String>,
    pub full: bool,
    pub live: String,
    pub spacing: i64,
    pub daily: bool,
    /// Seconds to group the base bars into, or 0 for no grouping.
    pub aggregate: i64,
}

pub fn yahoo_plan(tf: &Tf) -> YahooPlan {
    if let Some(native) = yahoo_native(&tf.id) {
        if tf.daily {
            let (live, spacing) = match tf.id.as_str() {
                "1D" => ("5d", DAY),
                "1W" => ("1mo", 7 * DAY),
                _ => ("3mo", 28 * DAY),
            };
            return YahooPlan { interval: native.into(), range: None, full: true, live: live.into(), spacing, daily: true, aggregate: 0 };
        }
        return intraday_plan(tf, tf.clone(), native, 1);
    }
    // The largest interval that divides the timeframe, preferring the one with the deepest history.
    let mut best: Option<Tf> = None;
    for (id, _) in YAHOO_NATIVE {
        let Some(b) = parse_tf(id) else { continue };
        if b.daily || tf.sec % b.sec != 0 {
            continue;
        }
        let better = match &best {
            None => true,
            Some(cur) => yahoo_days(&b) > yahoo_days(cur) || (yahoo_days(&b) == yahoo_days(cur) && b.sec > cur.sec),
        };
        if better {
            best = Some(b);
        }
    }
    let base = best.expect("1m divides every intraday timeframe");
    let native = yahoo_native(&base.id).expect("base comes from the native list");
    let factor = tf.sec / base.sec;
    intraday_plan(tf, base, native, factor)
}

fn intraday_plan(tf: &Tf, base: Tf, native: &str, factor: i64) -> YahooPlan {
    YahooPlan {
        interval: native.into(),
        range: Some(format!("{}d", yahoo_days(&base))),
        full: false,
        live: if base.sec >= 3600 { "5d" } else { "1d" }.into(),
        spacing: base.sec,
        daily: false,
        aggregate: if factor > 1 { tf.sec } else { 0 },
    }
}

/// `Math.max` / `Math.min`: a NaN anywhere makes the result NaN (Rust's `f64::max` would skip it).
/// Kept so a bar with a missing price comes out the same as from the Node server.
pub fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

pub fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

/// Groups time-sorted bars by bucket(time) -> bucket start.
pub fn group_bars(bars: &[Bar], bucket: impl Fn(i64) -> i64) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    for b in bars {
        let t = bucket(b.time);
        match out.last_mut() {
            Some(cur) if cur.time == t => {
                cur.high = js_max(cur.high, b.high);
                cur.low = js_min(cur.low, b.low);
                cur.close = b.close;
                cur.volume += b.volume;
            }
            _ => out.push(Bar { time: t, ..*b }),
        }
    }
    out
}

/// Where the session holding chart time t began: the latest of `starts` (sorted session opens in
/// chart time) less than a day before t. None when they don't say.
pub fn session_start(t: i64, starts: &[i64]) -> Option<i64> {
    let after = starts.partition_point(|&s| s <= t); // the first start after t
    if after > 0 && t - starts[after - 1] < DAY {
        return Some(starts[after - 1]);
    }
    None
}

fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// Stocks: groups intraday bars (in exchange time) into bars of `size` seconds that restart with
/// each session, so they line up with its open. `anchor(t)` says where t's session began; the
/// first bucket is then kept. Without it, or where it doesn't know, a day starts at its first
/// bar, and a first bar missing its start is dropped.
pub fn aggregate_sessions(bars: &[Bar], size: i64, anchor: Option<&dyn Fn(i64) -> Option<i64>>) -> Vec<Bar> {
    if bars.is_empty() {
        return Vec::new();
    }
    let trim_first = anchor.is_none();
    let mut days: Vec<i64> = Vec::new();
    let mut anchors: HashMap<i64, i64> = HashMap::new(); // day number -> its first bar's time
    for b in bars {
        let d = floor_div(b.time, DAY);
        if !anchors.contains_key(&d) {
            anchors.insert(d, b.time);
            days.push(d);
        }
    }
    if days.len() > 1 {
        let tod = |t: i64| t - floor_div(t, DAY) * DAY;
        let first = anchors[&days[0]];
        let next = anchors[&days[1]];
        if tod(next) < tod(first) {
            anchors.insert(days[0], days[0] * DAY + tod(next));
        }
    }
    let bucket = |t: i64| {
        let a = anchor.and_then(|f| f(t)).unwrap_or_else(|| anchors[&floor_div(t, DAY)]);
        a + floor_div(t - a, size) * size
    };
    let mut out = group_bars(bars, bucket);
    if trim_first && out.len() > 1 && out[0].time < bars[0].time {
        out.remove(0);
    }
    out
}

/// How a source with a fixed list of intervals (`natives`: timeframe id -> its own name for it)
/// loads a timeframe: its own interval when it has it, else the largest that divides the timeframe
/// (W and M from days), with the bars grouped afterwards. Port of `basePlan` in `timeframes.js`.
#[derive(Clone, Debug, PartialEq)]
pub struct BasePlan {
    pub native: String,
    pub factor: i64,
    pub agg: Agg,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Agg {
    None,
    /// Group intraday bars into bars of this many seconds.
    Seconds(i64),
    /// Group days into weeks (`'W'`) or months (`'M'`).
    Unit(char),
}

pub fn base_plan(tf: &Tf, natives: &[(&str, &str)]) -> Option<BasePlan> {
    let find = |id: &str| natives.iter().find(|(k, _)| *k == id).map(|(_, v)| v.to_string());
    if let Some(native) = find(&tf.id) {
        return Some(BasePlan { native, factor: 1, agg: Agg::None });
    }
    if tf.daily {
        return Some(BasePlan { native: find("1D")?, factor: if tf.unit == 'W' { 7 } else { 30 }, agg: Agg::Unit(tf.unit) });
    }
    let mut best: Option<Tf> = None;
    for (id, _) in natives {
        let Some(b) = parse_tf(id) else { continue };
        if b.daily || tf.sec % b.sec != 0 {
            continue;
        }
        if best.as_ref().map_or(true, |cur| b.sec > cur.sec) {
            best = Some(b);
        }
    }
    let best = best?;
    Some(BasePlan { native: find(&best.id)?, factor: tf.sec / best.sec, agg: Agg::Seconds(tf.sec) })
}

/// First day (UTC seconds) of the month holding `t`.
pub fn month_start(t: i64) -> i64 {
    let (y, m, _) = civil_from_days(t.div_euclid(DAY));
    days_from_civil(y, m, 1) * DAY
}

/// Start (UTC seconds) of the bar holding time `t` on exchanges that keep bars in UTC (crypto and
/// the CFD brokers): intraday bars restart at 00:00 UTC every day, weeks start on Monday, months
/// on the 1st.
pub fn utc_bucket(t: i64, tf: &Tf) -> i64 {
    if tf.unit == 'M' {
        return month_start(t);
    }
    let day = t.div_euclid(DAY);
    if tf.unit == 'W' {
        return (day - (day + 3).rem_euclid(7)) * DAY;
    }
    day * DAY + (t - day * DAY).div_euclid(tf.sec) * tf.sec
}

/// Groups UTC bars into bars of `tf`; a first bar missing its start (history cut mid-bar) is dropped.
pub fn aggregate_utc(bars: &[Bar], tf: &Tf) -> Vec<Bar> {
    if bars.is_empty() {
        return Vec::new();
    }
    let mut out = group_bars(bars, |t| utc_bucket(t, tf));
    if out.len() > 1 && out[0].time < bars[0].time {
        out.remove(0);
    }
    out
}

/// (year, month, day) of a day number counted from 1970-01-01 (proleptic Gregorian).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Day number from 1970-01-01 of a calendar date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timeframes_like_the_ui() {
        for (text, id) in [("1m", "1m"), ("45", "45m"), ("60", "1h"), ("240", "4h"), ("4H", "4h"), ("4h", "4h"), ("D", "1D"), ("1d", "1D"),
            ("W", "1W"), ("M", "1M"), ("1mo", "1M"), ("24h", "1D"), (" 2 hours ", "2h"), ("90min", "90m"), ("1440", "1D")] {
            assert_eq!(parse_tf(text).map(|t| t.id), Some(id.to_string()), "{text}");
        }
        for text in ["", "0m", "2D", "3M", "25h", "1441", "12345", "abc", "5x", "m5", "1.5h"] {
            assert_eq!(parse_tf(text), None, "{text}");
        }
        assert_eq!(parse_tf("1M").unwrap().daily, true);
        assert_eq!(parse_tf("2h").unwrap().sec, 7200);
    }

    #[test]
    fn yahoo_plan_picks_the_deepest_dividing_interval() {
        let p = yahoo_plan(&parse_tf("5m").unwrap());
        assert_eq!((p.interval.as_str(), p.range.as_deref(), p.live.as_str(), p.spacing, p.aggregate), ("5m", Some("60d"), "1d", 300, 0));
        let p = yahoo_plan(&parse_tf("2h").unwrap());
        assert_eq!((p.interval.as_str(), p.range.as_deref(), p.live.as_str(), p.spacing, p.aggregate), ("60m", Some("730d"), "5d", 3600, 7200));
        let p = yahoo_plan(&parse_tf("45m").unwrap()); // 15m divides it; 30m and 5m do not / are shallower
        assert_eq!((p.interval.as_str(), p.spacing, p.aggregate), ("15m", 900, 2700));
        let p = yahoo_plan(&parse_tf("7m").unwrap());
        assert_eq!((p.interval.as_str(), p.range.as_deref(), p.aggregate), ("1m", Some("7d"), 420));
        let p = yahoo_plan(&parse_tf("1D").unwrap());
        assert_eq!((p.interval.as_str(), p.full, p.live.as_str(), p.spacing, p.daily), ("1d", true, "5d", DAY, true));
        assert_eq!(yahoo_plan(&parse_tf("1W").unwrap()).interval, "1wk");
        assert_eq!(yahoo_plan(&parse_tf("1M").unwrap()).spacing, 28 * DAY);
    }

    fn bar(time: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { time, open: o, high: h, low: l, close: c, volume: v }
    }

    #[test]
    fn sessions_restart_at_the_open() {
        // Two days of hourly bars 9:30..15:30 (chart time); 2h groups restart each morning.
        let open = 9 * 3600 + 1800;
        let mut bars = Vec::new();
        for d in 0..2 {
            for h in 0..7 {
                bars.push(bar(d * DAY + open + h * 3600, 10.0, 11.0, 9.0, 10.5, 100.0));
            }
        }
        let starts = [open, DAY + open];
        let anchor = |t| session_start(t, &starts);
        let out = aggregate_sessions(&bars, 7200, Some(&anchor));
        let times: Vec<i64> = out.iter().map(|b| b.time - floor_div(b.time, DAY) * DAY).collect();
        assert_eq!(times, vec![open, open + 7200, open + 14400, open + 21600, open, open + 7200, open + 14400, open + 21600]);
        assert_eq!(out[0].volume, 200.0);
        assert_eq!(out[3].volume, 100.0); // 15:30 alone
        // Without anchors, a day starts at its first bar and nothing is dropped here.
        assert_eq!(aggregate_sessions(&bars, 7200, None).len(), 8);
    }

    #[test]
    fn session_start_needs_an_open_within_a_day() {
        let starts = [1000, 1000 + DAY];
        assert_eq!(session_start(1000 + 5, &starts), Some(1000));
        assert_eq!(session_start(1000 + DAY + 1, &starts), Some(1000 + DAY));
        assert_eq!(session_start(1000 + 2 * DAY + 5, &starts), None);
        assert_eq!(session_start(5, &starts), None);
    }

    #[test]
    fn a_source_without_the_interval_builds_it_from_the_largest_that_divides() {
        let natives = [("1m", "MINUTE"), ("5m", "MINUTE_5"), ("15m", "MINUTE_15"), ("1h", "HOUR"), ("1D", "DAY"), ("1W", "WEEK")];
        let plan = |id: &str| base_plan(&parse_tf(id).unwrap(), &natives).unwrap();
        assert_eq!(plan("15m"), BasePlan { native: "MINUTE_15".into(), factor: 1, agg: Agg::None });
        assert_eq!(plan("45m"), BasePlan { native: "MINUTE_15".into(), factor: 3, agg: Agg::Seconds(2700) });
        assert_eq!(plan("2h"), BasePlan { native: "HOUR".into(), factor: 2, agg: Agg::Seconds(7200) });
        assert_eq!(plan("7m"), BasePlan { native: "MINUTE".into(), factor: 7, agg: Agg::Seconds(420) });
        assert_eq!(plan("1M"), BasePlan { native: "DAY".into(), factor: 30, agg: Agg::Unit('M') });
    }

    #[test]
    fn utc_buckets_follow_the_calendar() {
        let tf = |id: &str| parse_tf(id).unwrap();
        let t = days_from_civil(2026, 12, 30) * DAY + 13 * 3600 + 20 * 60; // Wednesday 13:20 UTC
        assert_eq!(utc_bucket(t, &tf("1h")), days_from_civil(2026, 12, 30) * DAY + 13 * 3600);
        assert_eq!(utc_bucket(t, &tf("45m")), days_from_civil(2026, 12, 30) * DAY + 12 * 3600 + 45 * 60); // 12:45
        assert_eq!(utc_bucket(t, &tf("1W")), days_from_civil(2026, 12, 28) * DAY);
        assert_eq!(utc_bucket(t, &tf("1M")), days_from_civil(2026, 12, 1) * DAY);
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn grouping_drops_a_first_bar_cut_mid_bucket() {
        let tf = parse_tf("1h").unwrap();
        let b = |time: i64| Bar { time, open: 1.0, high: 2.0, low: 0.5, close: 1.5, volume: 1.0 };
        // History starts at 10:30: the 10:00 bucket is incomplete, so it goes.
        let out = aggregate_utc(&[b(10 * 3600 + 1800), b(11 * 3600), b(11 * 3600 + 1800)], &tf);
        assert_eq!(out.iter().map(|x| x.time).collect::<Vec<_>>(), vec![11 * 3600]);
        assert_eq!(out[0].volume, 2.0);
    }
}
