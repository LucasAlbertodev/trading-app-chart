//! Local historical data: candles imported from CSV files (Dukascopy's "Historical Data Feed",
//! MetaTrader exports, or any Date/Open/High/Low/Close/Volume file), stored on this computer for
//! replay and backtesting at any timeframe, offline. Port of `lib/history.mjs`; the files it writes
//! are byte for byte the ones the Node app writes, so datasets are portable.
//!
//! Storage (in the app's data folder): `history/<SYMBOL>@<seconds>/`
//!   `meta.json`  `{ symbol, name, res, first, last, count, source, updated, ... }`
//!   `YYYY-MM.bin` one month of bars, sorted by time, 24 bytes each (big-endian):
//!                uint32 time (UTC seconds), float32 open, high, low, close, volume.
//!
//! Everything here is blocking file work: callers run it on a blocking thread.

use crate::bars::BarOut;
use crate::error::ApiError;
use crate::timeframes::{aggregate_utc, civil_from_days, days_from_civil, parse_tf, utc_bucket, Bar, DAY};
use chrono::TimeZone;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const REC: usize = 24;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

pub fn is_symbol(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^[A-Z0-9._-]{2,24}$").is_match(s)
}

/// JavaScript's `trim`: whitespace, and the byte order mark Excel puts at the start of a file.
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `replace(/^"|"$/g, '')`: one quote off each end.
fn unquote(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// Friendly names for the most used Dukascopy instruments.
fn known_name(symbol: &str) -> Option<&'static str> {
    Some(match symbol {
        "EURUSD" => "EUR/USD",
        "GBPUSD" => "GBP/USD",
        "USDJPY" => "USD/JPY",
        "XAUUSD" => "Gold (XAU/USD)",
        "XAGUSD" => "Silver (XAG/USD)",
        "USA500IDXUSD" => "US 500 (S&P 500 CFD)",
        "USATECHIDXUSD" => "US Tech 100 (Nasdaq 100 CFD)",
        "USA30IDXUSD" => "US 30 (Dow CFD)",
        "DEUIDXEUR" => "Germany 40 (DAX CFD)",
        "BTCUSD" => "Bitcoin (BTC/USD)",
        _ => return None,
    })
}

/// "USA500.IDX-USD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv" -> "USA500IDXUSD".
pub fn symbol_from_filename(file: &str) -> Option<String> {
    static EXT: OnceLock<Regex> = OnceLock::new();
    static CUT: OnceLock<Regex> = OnceLock::new();
    let base = Path::new(file).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let base = re(&EXT, r"(?i)\.(csv|txt)$").replace(&base, "").into_owned();
    let first = re(&CUT, r"(?i)_Candlestick|_[0-9]|\s").split(&base).next().filter(|s| !s.is_empty()).unwrap_or(&base).to_string();
    let s: String = first.to_uppercase().chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).collect();
    is_symbol(&s).then_some(s)
}

// --- CSV parsing -----------------------------------------------------------------------------

/// `Date.UTC(y, mo - 1, d, h, mi, s) / 1000`: out-of-range parts roll over, years 0-99 mean 19xx.
fn date_utc(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    let y = if (0..=99).contains(&y) { 1900 + y } else { y };
    let m0 = mo - 1;
    let (y, m0) = (y + m0.div_euclid(12), m0.rem_euclid(12));
    (days_from_civil(y, m0 + 1, 1) + d - 1) * DAY + h * 3600 + mi * 60 + s
}

/// A date/time cell -> UTC seconds. Understands Dukascopy ("02.01.2024 00:05:00.000", with an
/// optional "GMT+0100"), MetaTrader ("2024.01.02 00:05"), ISO ("2024-01-02T00:05:00Z") and Unix
/// seconds or milliseconds.
pub fn parse_time(text: &str) -> Option<i64> {
    static SECS: OnceLock<Regex> = OnceLock::new();
    static MILLIS: OnceLock<Regex> = OnceLock::new();
    static DMY: OnceLock<Regex> = OnceLock::new();
    static YMD: OnceLock<Regex> = OnceLock::new();
    static MON: OnceLock<Regex> = OnceLock::new();
    let s = unquote(trim(text));
    if re(&SECS, r"^[0-9]{9,10}$").is_match(s) {
        return s.parse().ok();
    }
    if re(&MILLIS, r"^[0-9]{12,13}$").is_match(s) {
        return s.parse::<i64>().ok().map(|ms| ms.div_euclid(1000));
    }
    let int = |m: &regex::Captures, i: usize| m.get(i).map_or(0, |g| g.as_str().parse::<i64>().unwrap_or(0));
    let offset = |m: &regex::Captures, sign: usize| -> i64 {
        match m.get(sign) {
            Some(sg) => (if sg.as_str() == "+" { 1 } else { -1 }) * (int(m, sign + 1) * 3600 + int(m, sign + 2) * 60),
            None => 0,
        }
    };
    if let Some(m) = re(&DMY, r"(?i)^([0-9]{1,2})[./-]([0-9]{1,2})[./-]([0-9]{4})[ T]+([0-9]{1,2}):([0-9]{2})(?::([0-9]{2}))?(?:\.[0-9]+)?(?:\s*(?:GMT|UTC)?\s*([+-])([0-9]{2}):?([0-9]{2}))?$").captures(s) {
        return Some(date_utc(int(&m, 3), int(&m, 2), int(&m, 1), int(&m, 4), int(&m, 5), int(&m, 6)) - offset(&m, 7));
    }
    if let Some(m) = re(&YMD, r"(?i)^([0-9]{4})[./-]([0-9]{1,2})[./-]([0-9]{1,2})(?:[ T,]+([0-9]{1,2}):([0-9]{2})(?::([0-9]{2}))?(?:\.[0-9]+)?)?\s*(?:Z|(?:GMT|UTC)?\s*([+-])([0-9]{2}):?([0-9]{2}))?$").captures(s) {
        return Some(date_utc(int(&m, 1), int(&m, 2), int(&m, 3), int(&m, 4), int(&m, 5), int(&m, 6)) - offset(&m, 7));
    }
    let m = re(&MON, r"^([0-9]{1,2})-([A-Za-z]{3})-([0-9]{4})[ T]+([0-9]{1,2}):([0-9]{2})(?::([0-9]{2}))?").captures(s)?;
    let months = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    let mo = months.iter().position(|n| *n == m[2].to_uppercase())? as i64 + 1;
    Some(date_utc(int(&m, 3), mo, int(&m, 1), int(&m, 4), int(&m, 5), int(&m, 6)))
}

/// `Number(text)` for the plain cases: blank is 0, junk is NaN.
fn num(cell: Option<&String>) -> f64 {
    let Some(cell) = cell else { return f64::NAN };
    let s = unquote(trim(cell));
    if s.is_empty() {
        return 0.0;
    }
    match s.to_ascii_lowercase().as_str() {
        "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan" | "+infinity" | "-infinity" | "infinity" => {
            return if s == "Infinity" { f64::INFINITY } else if s == "-Infinity" { f64::NEG_INFINITY } else { f64::NAN };
        }
        _ => {}
    }
    s.parse().unwrap_or(f64::NAN)
}

/// The time zone a header cell such as "Time (EET)" or "Gmt time" names: `Some(None)` = UTC,
/// `Some(Some(zone))` = that zone, `None` = not said.
pub fn zone_from_header(cell: &str) -> Option<Option<String>> {
    static UTC: OnceLock<Regex> = OnceLock::new();
    static PAREN: OnceLock<Regex> = OnceLock::new();
    let c = trim(cell);
    if re(&UTC, r"(?i)^gmt(?-u:\b)|(?-u:\b)(utc|gmt)(?-u:\b)").is_match(c) {
        return Some(None);
    }
    let m = re(&PAREN, r"\(([A-Za-z]+(?:/[A-Za-z_]+)?)\)").captures(c)?;
    let name = &m[1];
    if name.contains('/') {
        return Some(Some(name.to_string()));
    }
    match name.to_uppercase().as_str() {
        "UTC" | "GMT" => Some(None),
        "EET" | "EEST" => Some(Some("Europe/Athens".into())),
        "CET" | "CEST" => Some(Some("Europe/Berlin".into())),
        "EST" | "EDT" | "ET" | "NY" => Some(Some("America/New_York".into())),
        _ => None,
    }
}

/// A wall-clock time in a zone (read as if it were UTC) -> real UTC seconds. Offsets are cached per
/// hour: imports of millions of rows stay fast.
pub struct ZoneConverter {
    zone: Option<chrono_tz::Tz>,
    cache: HashMap<i64, i64>,
}

impl ZoneConverter {
    pub fn new(zone: Option<&str>) -> Result<Self, ApiError> {
        let zone = match zone {
            None => None,
            Some(name) => Some(name.parse::<chrono_tz::Tz>().map_err(|_| ApiError::new(400, format!("Invalid time zone specified: {name}")))?),
        };
        Ok(Self { zone, cache: HashMap::new() })
    }

    fn offset(zone: chrono_tz::Tz, t: i64) -> i64 {
        use chrono::Offset;
        let utc = chrono::DateTime::from_timestamp(t, 0).map(|d| d.naive_utc()).unwrap_or_default();
        i64::from(zone.offset_from_utc_datetime(&utc).fix().local_minus_utc())
    }

    pub fn to_utc(&mut self, wall: i64) -> i64 {
        let Some(zone) = self.zone else { return wall };
        let h = wall.div_euclid(3600);
        let off = match self.cache.get(&h) {
            Some(o) => *o,
            None => {
                let guess = wall - Self::offset(zone, wall);
                let off = Self::offset(zone, guess);
                if self.cache.len() > 200_000 {
                    self.cache.clear();
                }
                self.cache.insert(h, off);
                off
            }
        };
        wall - off
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    pub time: usize,
    pub time2: Option<usize>,
    pub open: usize,
    pub high: usize,
    pub low: usize,
    pub close: usize,
    pub volume: Option<usize>,
    pub zone: Option<Option<String>>,
}

/// Header row -> column positions, `Ok(None)` when the first row is data (then the usual order
/// Date[,Time],Open,High,Low,Close[,Volume] is assumed), `Err` when it is a header without the columns.
pub fn detect_columns(cells: &[String]) -> Result<Option<Columns>, ()> {
    let h: Vec<String> = cells
        .iter()
        .map(|c| {
            let c = unquote(trim(c));
            let c = c.strip_prefix('<').unwrap_or(c);
            c.strip_suffix('>').unwrap_or(c).to_lowercase()
        })
        .collect();
    if h.iter().all(|c| !c.chars().any(|ch| ch.is_ascii_lowercase()) || c.starts_with(|ch: char| ch.is_ascii_digit())) {
        return Ok(None);
    }
    let find = |names: &[&str]| h.iter().position(|c| names.iter().any(|n| c == n || c.starts_with(n)));
    let (time, open, high, low, close) = (find(&["gmt time", "local time", "datetime", "timestamp", "date", "time"]), find(&["open", "o"]), find(&["high", "h"]), find(&["low", "l"]), find(&["close", "c"]));
    let volume = find(&["volume", "vol", "tickvol", "v"]);
    let (Some(time), Some(open), Some(high), Some(low), Some(close)) = (time, open, high, low, close) else { return Err(()) };
    let time_only = h.iter().enumerate().position(|(i, c)| i != time && c == "time");
    let time2 = if h[time] == "date" { time_only } else { None };
    Ok(Some(Columns { time, time2, open, high, low, close, volume, zone: zone_from_header(&cells[time]) }))
}

/// One CSV line -> a bar, or None.
pub fn parse_row(cells: &[String], cols: Option<&Columns>) -> Option<Bar> {
    let default;
    let c = match cols {
        Some(c) => c,
        None => {
            let split_time = cells.len() >= 7 && !cells[0].contains(':') && cells[1].contains(':');
            default = if split_time {
                Columns { time: 0, time2: Some(1), open: 2, high: 3, low: 4, close: 5, volume: Some(6), zone: None }
            } else {
                Columns { time: 0, time2: None, open: 1, high: 2, low: 3, close: 4, volume: Some(5), zone: None }
            };
            &default
        }
    };
    let cell = |i: usize| cells.get(i);
    let text = |i: usize| cell(i).map(String::as_str).unwrap_or("undefined");
    let time = match c.time2 {
        Some(t2) => parse_time(&format!("{} {}", text(c.time), text(t2))),
        None => parse_time(text(c.time)),
    }?;
    let (open, high, low, close) = (num(cell(c.open)), num(cell(c.high)), num(cell(c.low)), num(cell(c.close)));
    let volume = match c.volume.and_then(cell) {
        Some(_) => {
            let v = num(c.volume.and_then(cell));
            if v.is_nan() || v == 0.0 { 0.0 } else { v }
        }
        None => 0.0,
    };
    if ![open, high, low, close].iter().all(|v| v.is_finite()) || high < low {
        return None;
    }
    Some(Bar { time, open, high, low, close, volume })
}

fn split_line(line: &str) -> Vec<String> {
    let sep = if line.contains(';') && !line.contains(',') { ';' } else if line.contains('\t') { '\t' } else { ',' };
    line.split(sep).map(str::to_string).collect()
}

/// Lines the way Node's readline splits them: `\n`, `\r\n` and a lone `\r`.
fn for_each_line(file: &Path, mut each: impl FnMut(&str) -> Result<(), ApiError>) -> Result<(), ApiError> {
    let f = fs::File::open(file).map_err(|e| ApiError::new(502, e.to_string()))?;
    let mut reader = BufReader::with_capacity(1 << 20, f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).map_err(|e| ApiError::new(502, e.to_string()))? == 0 {
            return Ok(());
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        let text = String::from_utf8_lossy(&buf);
        for piece in text.split('\r') {
            each(piece)?;
        }
    }
}

// --- storage ---------------------------------------------------------------------------------

fn month_key(t: i64) -> String {
    let (y, m, _) = civil_from_days(t.div_euclid(DAY));
    format!("{y:04}-{m:02}")
}

fn encode(bars: &[Bar]) -> Result<Vec<u8>, ApiError> {
    let mut out = Vec::with_capacity(bars.len() * REC);
    for b in bars {
        let t = u32::try_from(b.time).map_err(|_| ApiError::new(502, format!("The value of \"value\" is out of range. Received {}", b.time)))?;
        out.extend(t.to_be_bytes());
        for v in [b.open, b.high, b.low, b.close, b.volume] {
            out.extend((v as f32).to_be_bytes());
        }
    }
    Ok(out)
}

/// float32 -> the decimals it was written with (7 significant digits).
fn r6(v: f32) -> f64 {
    format!("{:.6e}", f64::from(v)).parse().unwrap_or(f64::NAN)
}

fn decode(buf: &[u8]) -> Vec<Bar> {
    buf.chunks_exact(REC)
        .map(|c| {
            let f = |o: usize| r6(f32::from_be_bytes([c[o], c[o + 1], c[o + 2], c[o + 3]]));
            Bar { time: i64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]])), open: f(4), high: f(8), low: f(12), close: f(16), volume: f(20) }
        })
        .collect()
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// A number printed the way JavaScript prints it (`60`, not `60.0`).
fn js(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{}", x as i64) } else { x.to_string() }
}

#[derive(Default)]
pub struct ImportOptions {
    pub symbol: Option<String>,
    pub keep_flat: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub rows: u64,
    pub bytes: u64,
    pub total: u64,
}

#[derive(Default, Clone, Copy)]
pub struct Query {
    pub before: Option<f64>,
    pub after: Option<f64>,
    pub around: Option<f64>,
    pub count: f64,
}

/// The data folder's `history/` directory, or nothing when storage is not available.
pub struct History {
    root: Option<PathBuf>,
}

impl History {
    /// `dir` is the app's data folder (the datasets live in its `history/` subfolder).
    pub fn new(dir: Option<&Path>) -> Self {
        Self { root: dir.map(|d| d.join("history")) }
    }

    fn need(&self) -> Result<&Path, ApiError> {
        self.root.as_deref().ok_or_else(|| ApiError::new(503, "History storage is not available"))
    }

    fn ds_dir(&self, symbol: &str, res: i64) -> Result<PathBuf, ApiError> {
        Ok(self.need()?.join(format!("{symbol}@{res}")))
    }

    fn read_month(&self, symbol: &str, res: i64, key: &str) -> Vec<Bar> {
        self.ds_dir(symbol, res).ok().and_then(|d| fs::read(d.join(format!("{key}.bin"))).ok()).map(|b| decode(&b)).unwrap_or_default()
    }

    fn write_month(&self, symbol: &str, res: i64, key: &str, bars: &[Bar]) -> Result<(), ApiError> {
        fs::write(self.ds_dir(symbol, res)?.join(format!("{key}.bin")), encode(bars)?).map_err(|e| ApiError::new(502, e.to_string()))
    }

    fn months_of(&self, symbol: &str, res: i64) -> Vec<String> {
        static R: OnceLock<Regex> = OnceLock::new();
        let Ok(dir) = self.ds_dir(symbol, res) else { return vec![] };
        let mut months: Vec<String> = fs::read_dir(dir)
            .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|f| re(&R, r"^[0-9]{4}-[0-9]{2}\.bin$").is_match(f)).map(|f| f[..7].to_string()).collect())
            .unwrap_or_default();
        months.sort();
        months
    }

    fn read_meta(dir: &Path) -> Option<Map<String, Value>> {
        match serde_json::from_str::<Value>(&fs::read_to_string(dir.join("meta.json")).ok()?).ok()? {
            Value::Object(m) => Some(m),
            _ => None,
        }
    }

    /// Recomputes a dataset's meta.json from its month files, keeping the fields it doesn't know.
    fn refresh_meta(&self, symbol: &str, res: i64, extra: Vec<(&str, Value)>) -> Result<Option<Map<String, Value>>, ApiError> {
        let dir = self.ds_dir(symbol, res)?;
        let months = self.months_of(symbol, res);
        if months.is_empty() {
            let _ = fs::remove_dir_all(&dir);
            return Ok(None);
        }
        let (mut count, mut size) = (0u64, 0u64);
        for m in &months {
            let len = fs::metadata(dir.join(format!("{m}.bin"))).map_err(|e| ApiError::new(502, e.to_string()))?.len();
            count += len / REC as u64;
            size += len;
        }
        let first = self.read_month(symbol, res, &months[0]).first().map(|b| b.time);
        let last = self.read_month(symbol, res, &months[months.len() - 1]).last().map(|b| b.time);
        let mut meta = Self::read_meta(&dir).unwrap_or_default();
        let old_name = meta.get("name").cloned();
        for (k, v) in &extra {
            meta.insert((*k).into(), v.clone());
        }
        let name = extra.iter().find(|(k, _)| *k == "name").map(|(_, v)| v.clone()).filter(|v| v.as_str().map_or(true, |s| !s.is_empty()));
        let name = name.or(old_name.filter(|v| v.as_str().map_or(false, |s| !s.is_empty()))).unwrap_or_else(|| json!(known_name(symbol).unwrap_or(symbol)));
        meta.insert("symbol".into(), json!(symbol));
        meta.insert("res".into(), json!(res));
        meta.insert("name".into(), name);
        if let Some(f) = first {
            meta.insert("first".into(), json!(f));
        }
        if let Some(l) = last {
            meta.insert("last".into(), json!(l));
        }
        meta.insert("count".into(), json!(count));
        meta.insert("size".into(), json!(size));
        meta.insert("updated".into(), json!(now_ms() as u64));
        fs::write(dir.join("meta.json"), Value::Object(meta.clone()).to_string()).map_err(|e| ApiError::new(502, e.to_string()))?;
        Ok(Some(meta))
    }

    /// Every dataset's meta, by symbol and candle size.
    pub fn list(&self) -> Result<Vec<Value>, ApiError> {
        static R: OnceLock<Regex> = OnceLock::new();
        let root = self.need()?;
        let Ok(dirs) = fs::read_dir(root) else { return Ok(vec![]) };
        let mut out: Vec<Map<String, Value>> = Vec::new();
        for d in dirs.filter_map(Result::ok) {
            let name = d.file_name().to_string_lossy().into_owned();
            if !re(&R, r"^[A-Z0-9._-]+@[0-9]+$").is_match(&name) {
                continue;
            }
            if let Some(m) = Self::read_meta(&d.path()) {
                out.push(m);
            }
        }
        let key = |m: &Map<String, Value>| (m.get("symbol").and_then(Value::as_str).unwrap_or("").to_string(), m.get("res").and_then(Value::as_f64).unwrap_or(0.0));
        out.sort_by(|a, b| {
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
        });
        Ok(out.into_iter().map(Value::Object).collect())
    }

    pub fn delete(&self, symbol: &str, res: f64) -> Result<(), ApiError> {
        if !is_symbol(symbol) || !(res > 0.0) {
            return Err(ApiError::new(400, "Bad dataset"));
        }
        let dir = self.need()?.join(format!("{symbol}@{}", js(res)));
        match fs::remove_dir_all(dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ApiError::new(502, e.to_string())),
        }
    }

    fn flush(&self, sym: &str, res: i64, key: &str, month: BTreeMap<i64, Bar>) -> Result<(), ApiError> {
        fs::create_dir_all(self.ds_dir(sym, res)?).map_err(|e| ApiError::new(502, e.to_string()))?;
        let mut merged = month;
        for b in self.read_month(sym, res, key) {
            merged.entry(b.time).or_insert(b);
        }
        let bars: Vec<Bar> = merged.into_values().collect();
        self.write_month(sym, res, key, &bars)
    }

    /// Imports one CSV file (streamed, any size) into the dataset of its instrument. The candle size
    /// is detected from the data (the smallest gap between rows). Flat bars with no volume (weekends
    /// and closed hours in Dukascopy exports) are skipped unless `keep_flat`. Bars at times already
    /// stored are replaced; others are kept. `on_progress` is called now and then.
    pub fn import_csv(&self, file: &Path, opts: &ImportOptions, on_progress: &mut dyn FnMut(Progress)) -> Result<Value, ApiError> {
        let chosen = opts.symbol.clone().or_else(|| symbol_from_filename(&file.to_string_lossy())).unwrap_or_default();
        let sym: String = chosen.to_uppercase().chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')).collect();
        if !is_symbol(&sym) {
            return Err(ApiError::new(400, "Name the instrument (e.g. EURUSD)"));
        }
        self.need()?;
        let total = fs::metadata(file).map_err(|e| ApiError::new(502, e.to_string()))?.len();
        let (mut cols, mut first_line) = (None, true);
        let (mut rows, mut skipped, mut bytes) = (0u64, 0u64, 0u64);
        let mut res: Option<i64> = None;
        let mut converter = ZoneConverter::new(None)?;
        let mut header_zone: Option<String> = None;
        let mut pending: BTreeMap<String, BTreeMap<i64, Bar>> = BTreeMap::new();
        let (mut prev, mut min_gap): (Option<i64>, Option<i64>) = (None, None);
        let mut months: BTreeSet<String> = BTreeSet::new();
        for_each_line(file, |line| {
            bytes += line.len() as u64 + 1;
            if trim(line).is_empty() {
                return Ok(());
            }
            let cells = split_line(line);
            if first_line {
                first_line = false;
                cols = detect_columns(&cells).map_err(|()| ApiError::new(400, "This file has no Date/Open/High/Low/Close columns"))?;
                if let Some(Some(Some(zone))) = cols.as_ref().map(|c| c.zone.clone()) {
                    converter = ZoneConverter::new(Some(&zone))?; // e.g. JForex "Time (EET)"
                    header_zone = Some(zone);
                }
                if cols.is_some() {
                    return Ok(()); // a header
                }
            }
            let Some(mut b) = parse_row(&cells, cols.as_ref()) else {
                skipped += 1;
                return Ok(());
            };
            b.time = converter.to_utc(b.time);
            if let Some(p) = prev {
                if b.time > p {
                    min_gap = Some(min_gap.map_or(b.time - p, |g| g.min(b.time - p)));
                }
            }
            prev = Some(b.time);
            if !opts.keep_flat && b.volume == 0.0 && b.open == b.high && b.high == b.low && b.low == b.close {
                skipped += 1;
                return Ok(());
            }
            if res.is_none() && rows >= 50 {
                res = min_gap;
            }
            let key = month_key(b.time);
            pending.entry(key.clone()).or_default().insert(b.time, b);
            months.insert(key.clone());
            rows += 1;
            // The candle size isn't known until a few rows are read: months stay in memory and one
            // is written as soon as the file has moved past it.
            if let Some(r) = res {
                if pending.len() > 2 {
                    let done: Vec<String> = pending.keys().filter(|k| **k != key).cloned().collect();
                    for k in done.iter().take(done.len().saturating_sub(1)) {
                        if let Some(m) = pending.remove(k) {
                            self.flush(&sym, r, k, m)?;
                        }
                    }
                }
            }
            if rows % 50_000 == 0 {
                on_progress(Progress { rows, bytes, total });
            }
            Ok(())
        })?;
        if rows == 0 {
            return Err(ApiError::new(400, "No candles found in this file"));
        }
        let res = res.or(min_gap).unwrap_or(60);
        for (k, m) in std::mem::take(&mut pending) {
            self.flush(&sym, res, &k, m)?;
        }
        let meta = self.refresh_meta(&sym, res, vec![("source", json!("csv"))])?.unwrap_or_default();
        on_progress(Progress { rows, bytes: total, total });
        Ok(json!({
            "symbol": sym, "res": res, "added": rows, "skipped": skipped, "first": meta.get("first"), "last": meta.get("last"),
            "months": months.len(), "zone": header_zone,
        }))
    }

    /// The best dataset for a timeframe: the largest candle size that divides it.
    fn pick_dataset(&self, symbol: &str, tf: &crate::timeframes::Tf) -> Result<Map<String, Value>, ApiError> {
        let all: Vec<Map<String, Value>> = self.list()?.into_iter().filter_map(|v| if let Value::Object(m) = v { Some(m) } else { None }).filter(|m| m.get("symbol").and_then(Value::as_str) == Some(symbol)).collect();
        let res_of = |m: &Map<String, Value>| m.get("res").and_then(Value::as_f64).unwrap_or(0.0);
        if all.is_empty() {
            return Err(ApiError::new(404, format!("No imported data for {symbol}")));
        }
        let mut usable: Vec<&Map<String, Value>> = all
            .iter()
            .filter(|d| {
                let r = res_of(d);
                if tf.daily { r <= 86400.0 && (86400.0 % r) == 0.0 } else { (tf.sec as f64 % r) == 0.0 && r <= tf.sec as f64 }
            })
            .collect();
        if usable.is_empty() {
            return Err(ApiError::new(400, format!("The imported {symbol} data is in {}-minute candles: choose that timeframe or a larger one", js(res_of(&all[0]) / 60.0))));
        }
        usable.sort_by(|a, b| res_of(b).total_cmp(&res_of(a)));
        Ok(usable[0].clone())
    }

    /// Candles of an imported symbol in any timeframe (UTC times): `before` the `count` bars before a
    /// time (scrolling back), `after` the bars after it (a replay moving forward), `around` bars on
    /// both sides (a replay starting there), else the latest. Returns `{ meta, bars, more }`.
    pub fn candles(&self, symbol: &str, tf_id: &str, q: Query) -> Result<Value, ApiError> {
        if !is_symbol(symbol) {
            return Err(ApiError::new(400, "Bad symbol"));
        }
        let tf = parse_tf(tf_id).ok_or_else(|| ApiError::new(400, "Bad timeframe"))?;
        let ds = self.pick_dataset(symbol, &tf)?;
        let res = ds.get("res").and_then(Value::as_f64).unwrap_or(60.0);
        let (ds_first, ds_last) = (ds.get("first").and_then(Value::as_f64), ds.get("last").and_then(Value::as_f64));
        let months = self.months_of(symbol, res as i64);
        let factor = if tf.daily { (if tf.unit == 'D' { 86400.0 } else if tf.unit == 'W' { 7.0 * 86400.0 } else { 31.0 * 86400.0 }) / res } else { tf.sec as f64 / res };
        let want = 20000f64.min(10f64.max(q.count)) * factor;
        let collect = |start: &str, dir: i32, stop: &dyn Fn(&Bar) -> bool| -> Vec<Bar> {
            let (Some(lowest), Some(highest)) = (months.first(), months.last()) else { return vec![] };
            let mut key = start.to_string();
            let mut got: Vec<Bar> = Vec::new();
            while months.contains(&key) || (if dir < 0 { key >= *lowest } else { key <= *highest }) {
                let bars: Vec<Bar> = self.read_month(symbol, res as i64, &key).into_iter().filter(|b| stop(b)).collect();
                got = if dir < 0 { [bars, got].concat() } else { [got, bars].concat() };
                if got.len() as f64 >= want {
                    break;
                }
                key = next_month(&key, dir);
            }
            let n = want.trunc() as usize;
            if dir < 0 { got.split_off(got.len().saturating_sub(n)) } else { got.truncate(n); got }
        };
        let key_of = |t: f64| month_key(t.floor() as i64);
        let last_key = months.last().cloned().unwrap_or_default();
        let mut raw: Vec<Bar> = if let Some(at) = q.around {
            let older = collect(&key_of(at), -1, &|b| b.time as f64 <= at);
            let newer = collect(&key_of(at), 1, &|b| b.time as f64 > at);
            let half = (want / 2.0).ceil() as usize;
            let mut out = older[older.len().saturating_sub(half)..].to_vec();
            out.extend(newer.into_iter().take(half));
            out
        } else if let Some(after) = q.after {
            collect(&key_of(after), 1, &|b| b.time as f64 > after)
        } else if let Some(before) = q.before {
            collect(&key_of(before), -1, &|b| (b.time as f64) < before)
        } else {
            collect(&last_key, -1, &|_| true)
        };
        // A bar of the timeframe cut at the end of what was read would be incomplete: leave it out
        // (unless it is the dataset's last bar, which is simply the latest).
        let read_last = raw.last().map(|b| b.time);
        if let (Some(last), Some(ds_last)) = (raw.last(), ds_last) {
            if (tf.daily || tf.sec as f64 != res) && (last.time as f64) < ds_last {
                let cut = utc_bucket(last.time, &tf);
                raw.retain(|b| b.time < cut);
            }
        }
        let mut bars = if !tf.daily && tf.sec as f64 == res { raw.clone() } else { aggregate_utc(&raw, &tf) };
        if let Some(b) = q.before {
            bars.retain(|x| (x.time as f64) < b);
        }
        if let Some(a) = q.after {
            bars.retain(|x| x.time as f64 > a);
        }
        let decimals = bars.iter().rev().take(50).map(|b| b.close.to_string().split_once('.').map_or(0, |(_, d)| d.len())).max().unwrap_or(0);
        let out: Vec<BarOut> = bars.iter().map(BarOut::from).collect();
        let mut meta = Map::new();
        meta.insert("symbol".into(), json!(symbol));
        if let Some(n) = ds.get("name") {
            meta.insert("name".into(), n.clone());
        }
        for (k, v) in [("exchange", json!("Imported data")), ("type", json!("cfd")), ("currency", json!("")), ("precision", json!(decimals.min(6)))] {
            meta.insert(k.into(), v);
        }
        for k in ["first", "last", "res"] {
            if let Some(v) = ds.get(k) {
                meta.insert(k.into(), v.clone());
            }
        }
        Ok(json!({
            "meta": meta,
            "bars": out,
            "more": {
                "older": raw.first().map_or(false, |b| ds_first.map_or(false, |f| b.time as f64 > f)),
                "newer": read_last.map_or(false, |l| ds_last.map_or(false, |d| (l as f64) < d)),
            },
        }))
    }
}

fn next_month(key: &str, dir: i32) -> String {
    let (y, m) = key.split_once('-').map(|(y, m)| (y.parse::<i64>().unwrap_or(1970), m.parse::<i64>().unwrap_or(1))).unwrap_or((1970, 1));
    let m = m + i64::from(dir);
    let (y, m) = if m == 0 { (y - 1, 12) } else if m == 13 { (y + 1, 1) } else { (y, m) };
    format!("{y}-{m:02}")
}

/// Imports several files one after another (what the import button does after the file picker).
/// `progress` gets `{ file, index, files, rows, bytes, total }`. Each file succeeds or fails on its own.
pub fn import_files(history: &History, files: &[PathBuf], opts: &ImportOptions, progress: &mut dyn FnMut(Value)) -> Value {
    let mut results = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let r = history.import_csv(file, opts, &mut |p| {
            progress(json!({ "file": name, "index": i, "files": files.len(), "rows": p.rows, "bytes": p.bytes, "total": p.total }));
        });
        results.push(match r {
            Ok(Value::Object(mut m)) => {
                let mut out = Map::new();
                out.insert("file".into(), json!(name));
                out.insert("ok".into(), json!(true));
                out.append(&mut m);
                Value::Object(out)
            }
            Ok(other) => other,
            Err(e) => json!({ "file": name, "ok": false, "error": e.message }),
        });
    }
    json!({ "ok": true, "results": results })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        date_utc(y, mo, d, h, mi, 0)
    }

    fn cells(s: &[&str]) -> Vec<String> {
        s.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn times_dukascopy_offset_metatrader_iso_unix() {
        let want = utc(2024, 1, 2, 0, 5);
        assert_eq!(parse_time("02.01.2024 00:05:00.000"), Some(want));
        assert_eq!(parse_time("02.01.2024 01:05:00.000 GMT+0100"), Some(want));
        assert_eq!(parse_time("2024.01.02 00:05"), Some(want));
        assert_eq!(parse_time("2024-01-02T00:05:00Z"), Some(want));
        assert_eq!(parse_time("2024-01-02 00:05:00"), Some(want));
        assert_eq!(parse_time("\"2024-01-02 00:05:00\""), Some(want));
        assert_eq!(parse_time("02-JAN-2024 00:05:00"), Some(want));
        assert_eq!(parse_time("1704153900"), Some(want));
        assert_eq!(parse_time("1704153900000"), Some(want));
        assert_eq!(parse_time("2024-01-02"), Some(utc(2024, 1, 2, 0, 0)));
        assert_eq!(parse_time("2024-01-02T05:05:00-05:00"), Some(utc(2024, 1, 2, 10, 5)));
        assert_eq!(parse_time("not a date"), None);
        assert_eq!(parse_time("02-XXX-2024 00:05:00"), None);
        // Like Date.UTC: out-of-range parts roll over instead of failing.
        assert_eq!(parse_time("2024-13-01 00:00:00"), Some(utc(2025, 1, 1, 0, 0)));
    }

    #[test]
    fn columns_header_detection_and_the_usual_orders_without_one() {
        let c = detect_columns(&cells(&["Gmt time", "Open", "High", "Low", "Close", "Volume"])).unwrap().unwrap();
        assert_eq!((c.time, c.open, c.high, c.low, c.close, c.volume, c.time2), (0, 1, 2, 3, 4, Some(5), None));
        assert_eq!(c.zone, Some(None), "\"Gmt time\" says UTC");
        let mt = detect_columns(&cells(&["<DATE>", "<TIME>", "<OPEN>", "<HIGH>", "<LOW>", "<CLOSE>", "<TICKVOL>"])).unwrap().unwrap();
        assert_eq!((mt.time, mt.time2, mt.open, mt.close), (0, Some(1), 2, 5));
        assert_eq!(detect_columns(&cells(&["02.01.2024 00:05:00.000", "1.1", "1.2", "1.0", "1.1", "5"])), Ok(None), "a data row, not a header");
        assert_eq!(detect_columns(&cells(&["Name", "Price"])), Err(()));
        let bar = parse_row(&cells(&["2024.01.02", "00:05", "1.1", "1.2", "1.0", "1.15", "42"]), None).unwrap();
        assert_eq!(bar, Bar { time: utc(2024, 1, 2, 0, 5), open: 1.1, high: 1.2, low: 1.0, close: 1.15, volume: 42.0 });
        assert_eq!(parse_row(&cells(&["02.01.2024 00:05:00.000", "1.1", "1.0", "1.2", "1.1", "1"]), None), None, "high below low");
        // Blank cells are 0 and a missing volume is 0, as in JavaScript.
        let b = parse_row(&cells(&["02.01.2024 00:05:00.000", "1", "2", "0.5", "1.5"]), None).unwrap();
        assert_eq!(b.volume, 0.0);
        assert_eq!(parse_row(&cells(&["02.01.2024 00:05:00.000", "", "2", "0", "1.5", "x"]), None).map(|b| (b.open, b.volume)), Some((0.0, 0.0)));
    }

    #[test]
    fn jforex_exports_use_eastern_european_time_with_summer_time() {
        assert_eq!(zone_from_header("Time (EET)"), Some(Some("Europe/Athens".into())));
        assert_eq!(zone_from_header("Gmt time"), Some(None));
        assert_eq!(zone_from_header("Time (UTC)"), Some(None));
        assert_eq!(zone_from_header("Time (America/Chicago)"), Some(Some("America/Chicago".into())));
        assert_eq!(zone_from_header("Time (XYZ)"), None);
        assert_eq!(zone_from_header("Date"), None);
        let mut eet = ZoneConverter::new(Some("Europe/Athens")).unwrap();
        assert_eq!(eet.to_utc(utc(2024, 1, 8, 0, 0)), utc(2024, 1, 7, 22, 0), "winter: EET = UTC+2");
        assert_eq!(eet.to_utc(utc(2024, 7, 8, 0, 0)), utc(2024, 7, 7, 21, 0), "summer: EEST = UTC+3");
        assert_eq!(ZoneConverter::new(None).unwrap().to_utc(12345), 12345);
        assert_eq!(ZoneConverter::new(Some("Not/AZone")).err().map(|e| e.status), Some(400));
    }

    #[test]
    fn instrument_names_come_from_dukascopy_file_names() {
        let name = |f: &str| symbol_from_filename(f);
        assert_eq!(name("EURUSD_1 Min_Bid_2003.05.05_2026.11.30.csv").as_deref(), Some("EURUSD"));
        assert_eq!(name("USA500IDXUSD_1 Min_Bid_2011.09.19_2026.11.30.csv").as_deref(), Some("USA500IDXUSD"));
        assert_eq!(name("EURUSD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv").as_deref(), Some("EURUSD"));
        assert_eq!(name("/x/USA500.IDX-USD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv").as_deref(), Some("USA500IDXUSD"));
        assert_eq!(name("USATECH.IDX-USD_Candlestick_1_M_BID.csv").as_deref(), Some("USATECHIDXUSD"));
        assert_eq!(name("XAUUSD_Candlestick_1_M_BID_01.01.2003-31.12.2003.csv").as_deref(), Some("XAUUSD"));
        assert_eq!(name("___.csv"), None);
    }

    #[test]
    fn float32_storage_keeps_seven_digits() {
        for v in [1.08512, 21034.5, 2650.45, 0.00012345, 148.203] {
            assert_eq!(r6(v as f32), v, "{v}");
        }
        let bar = Bar { time: 1_704_153_900, open: 1.08512, high: 1.2, low: 1.0, close: 1.1, volume: 42.0 };
        assert_eq!(decode(&encode(&[bar]).unwrap()), vec![bar]);
        assert_eq!(encode(&[Bar { time: -5, ..bar }]).unwrap_err().status, 502, "times before 1970 can't be stored");
    }

    #[test]
    fn lines_split_like_nodes_readline() {
        let dir = std::env::temp_dir().join(format!("albertoscharts-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("l.csv");
        std::fs::write(&file, "a\r\nb\nc\rd\n\ne").unwrap();
        let mut lines = Vec::new();
        for_each_line(&file, |l| { lines.push(l.to_string()); Ok(()) }).unwrap();
        assert_eq!(lines, ["a", "b", "c", "d", "", "e"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
