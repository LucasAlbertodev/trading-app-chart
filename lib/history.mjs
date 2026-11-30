// Local historical data: candles imported from CSV files (Dukascopy's "Historical Data Feed"
// export, MetaTrader exports, or any Date/Open/High/Low/Close/Volume file), stored on this
// computer for replay and backtesting at any timeframe, years back, offline.
//
// Storage (in the app's data folder): history/<SYMBOL>@<seconds>/
//   meta.json          { symbol, name, res, first, last, count, source, updated }
//   YYYY-MM.bin        one month of bars, sorted by time, 24 bytes each (big-endian):
//                      uint32 time (UTC seconds), float32 open, high, low, close, volume
// float32 keeps 7 significant digits: 1.08512 (EUR/USD), 21034.5 (Nasdaq), 2650.45 (gold).

import { createReadStream } from 'node:fs';
import { mkdir, readFile, writeFile, readdir, rm, stat } from 'node:fs/promises';
import path from 'node:path';
import readline from 'node:readline';
import { parseTf, utcBucket, aggregateUtc } from '../public/js/timeframes.js';

const REC = 24;
const SYMBOL = /^[A-Z0-9._-]{2,24}$/;
let root = null;

/** Where datasets live (the desktop app passes its data folder; tests a temp folder). */
export function setHistoryDir(dir) { root = dir ? path.join(dir, 'history') : null; }
const need = () => { if (!root) throw Object.assign(new Error('History storage is not available'), { status: 503 }); return root; };

// --- names ------------------------------------------------------------------------
/** Friendly names for the most used Dukascopy instruments. */
export const KNOWN = {
  EURUSD: 'EUR/USD', GBPUSD: 'GBP/USD', USDJPY: 'USD/JPY', XAUUSD: 'Gold (XAU/USD)', XAGUSD: 'Silver (XAG/USD)',
  USA500IDXUSD: 'US 500 (S&P 500 CFD)', USATECHIDXUSD: 'US Tech 100 (Nasdaq 100 CFD)', USA30IDXUSD: 'US 30 (Dow CFD)',
  DEUIDXEUR: 'Germany 40 (DAX CFD)', BTCUSD: 'Bitcoin (BTC/USD)',
};

/** "USA500.IDX-USD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv" → "USA500IDXUSD". */
export function symbolFromFilename(file) {
  const base = path.basename(String(file)).replace(/\.(csv|txt)$/i, '');
  const first = base.split(/_Candlestick|_\d|\s/i)[0] || base;
  const s = first.toUpperCase().replace(/[^A-Z0-9]/g, '');
  return SYMBOL.test(s) ? s : null;
}

// --- CSV parsing ------------------------------------------------------------------
const MONTHS = { JAN: 1, FEB: 2, MAR: 3, APR: 4, MAY: 5, JUN: 6, JUL: 7, AUG: 8, SEP: 9, OCT: 10, NOV: 11, DEC: 12 };

/**
 * A date/time cell → UTC seconds, or NaN. Understands:
 *   Dukascopy   "02.01.2024 00:05:00.000"  and  "02.01.2024 00:05:00.000 GMT+0100"
 *   MetaTrader  "2024.01.02 00:05"  (or date and time in two cells, joined before)
 *   ISO         "2024-01-02 00:05:00", "2024-01-02T00:05:00Z"
 *   Unix        seconds or milliseconds
 */
export function parseTime(text) {
  const s = String(text).trim().replace(/^"|"$/g, '');
  if (/^\d{9,10}$/.test(s)) return Number(s);
  if (/^\d{12,13}$/.test(s)) return Math.floor(Number(s) / 1000);
  let m = /^(\d{1,2})[./-](\d{1,2})[./-](\d{4})[ T]+(\d{1,2}):(\d{2})(?::(\d{2}))?(?:\.\d+)?(?:\s*(?:GMT|UTC)?\s*([+-])(\d{2}):?(\d{2}))?$/i.exec(s);
  let y, mo, d, h, mi, se, sign, oh, om;
  if (m) [, d, mo, y, h, mi, se, sign, oh, om] = m;
  else {
    m = /^(\d{4})[./-](\d{1,2})[./-](\d{1,2})(?:[ T,]+(\d{1,2}):(\d{2})(?::(\d{2}))?(?:\.\d+)?)?\s*(?:Z|(?:GMT|UTC)?\s*([+-])(\d{2}):?(\d{2}))?$/i.exec(s);
    if (m) [, y, mo, d, h = 0, mi = 0, se, sign, oh, om] = m;
    else {
      m = /^(\d{1,2})-([A-Za-z]{3})-(\d{4})[ T]+(\d{1,2}):(\d{2})(?::(\d{2}))?/.exec(s);
      if (!m) return NaN;
      [, d, mo, y, h, mi, se] = m;
      mo = MONTHS[mo.toUpperCase()];
    }
  }
  let t = Date.UTC(+y, +mo - 1, +d, +h, +mi, +(se || 0)) / 1000;
  if (sign) t -= (sign === '+' ? 1 : -1) * (+oh * 3600 + +om * 60); // local time with an offset → UTC
  return Number.isFinite(t) ? t : NaN;
}

const num = (s) => Number(String(s).trim().replace(/^"|"$/g, ''));

// --- time zones of exported files -------------------------------------------------------
// JForex writes "Time (EET)": Eastern European Time with EU summer time (00:00 Monday is the
// weekly open all year). Other exports say UTC/GMT, CET or New York time.
const ZONES = { UTC: null, GMT: null, EET: 'Europe/Athens', EEST: 'Europe/Athens', CET: 'Europe/Berlin', CEST: 'Europe/Berlin', EST: 'America/New_York', EDT: 'America/New_York', ET: 'America/New_York', NY: 'America/New_York' };

/** The time zone named in a header cell such as "Time (EET)" or "Gmt time"; null = UTC; undefined = not said. */
export function zoneFromHeader(cell) {
  const c = String(cell || '').trim();
  if (/^gmt\b|\b(utc|gmt)\b/i.test(c)) return null;
  const m = /\(([A-Za-z]+(?:\/[A-Za-z_]+)?)\)/.exec(c);
  if (!m) return undefined;
  if (m[1].includes('/')) return m[1];
  return Object.hasOwn(ZONES, m[1].toUpperCase()) ? ZONES[m[1].toUpperCase()] : undefined;
}

const zoneFmt = new Map();
function zoneOffset(zone, t) {
  let f = zoneFmt.get(zone);
  if (!f) {
    f = new Intl.DateTimeFormat('en-US', { timeZone: zone, hourCycle: 'h23', year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric' });
    zoneFmt.set(zone, f);
  }
  const p = Object.fromEntries(f.formatToParts(new Date(t * 1000)).map((x) => [x.type, x.value]));
  return Date.UTC(+p.year, +p.month - 1, +p.day, +p.hour, +p.minute) / 1000 - Math.floor(t / 60) * 60;
}

/**
 * A wall-clock time in `zone` (read as if it were UTC) → real UTC seconds. Offsets are cached
 * per hour: imports of millions of rows stay fast.
 */
export function makeZoneConverter(zone) {
  if (!zone) return (t) => t;
  const cache = new Map();
  return (wall) => {
    const h = Math.floor(wall / 3600);
    let off = cache.get(h);
    if (off === undefined) {
      const guess = wall - zoneOffset(zone, wall);
      off = zoneOffset(zone, guess);
      if (cache.size > 200000) cache.clear();
      cache.set(h, off);
    }
    return wall - off;
  };
}

/**
 * Header row → column positions { time, time2?, open, high, low, close, volume? }, or null when the
 * first row is data (then the usual order Date[,Time],Open,High,Low,Close[,Volume] is assumed).
 */
export function detectColumns(cells) {
  const h = cells.map((c) => String(c).trim().replace(/^"|"$/g, '').replace(/^<|>$/g, '').toLowerCase());
  if (h.every((c) => !/[a-z]/.test(c) || /^\d/.test(c))) return null;
  const find = (...names) => h.findIndex((c) => names.some((n) => c === n || c.startsWith(n)));
  const cols = {
    time: find('gmt time', 'local time', 'datetime', 'timestamp', 'date', 'time'),
    open: find('open', 'o'), high: find('high', 'h'), low: find('low', 'l'), close: find('close', 'c'),
    volume: find('volume', 'vol', 'tickvol', 'v'),
  };
  const timeOnly = h.findIndex((c, i) => i !== cols.time && (c === 'time'));
  if (h[cols.time] === 'date' && timeOnly >= 0) cols.time2 = timeOnly;
  if (![cols.time, cols.open, cols.high, cols.low, cols.close].every((i) => i >= 0)) return 'bad';
  const z = zoneFromHeader(cells[cols.time]);
  if (z !== undefined) cols.zone = z;
  return cols;
}

/** One CSV line → a bar { time, open, high, low, close, volume } or null. */
export function parseRow(cells, cols) {
  const c = cols || (cells.length >= 7 && !/[:]/.test(cells[0]) && /:/.test(cells[1])
    ? { time: 0, time2: 1, open: 2, high: 3, low: 4, close: 5, volume: 6 }
    : { time: 0, open: 1, high: 2, low: 3, close: 4, volume: 5 });
  const t = parseTime(c.time2 != null ? `${cells[c.time]} ${cells[c.time2]}` : cells[c.time]);
  const bar = {
    time: t, open: num(cells[c.open]), high: num(cells[c.high]), low: num(cells[c.low]), close: num(cells[c.close]),
    volume: c.volume != null && c.volume >= 0 && cells[c.volume] != null ? num(cells[c.volume]) || 0 : 0,
  };
  if (![bar.time, bar.open, bar.high, bar.low, bar.close].every(Number.isFinite)) return null;
  if (bar.high < bar.low) return null;
  return bar;
}

const splitLine = (line) => (line.includes(';') && !line.includes(',') ? line.split(';') : line.includes('\t') ? line.split('\t') : line.split(','));

// --- storage --------------------------------------------------------------------------
const monthKey = (t) => { const d = new Date(t * 1000); return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, '0')}`; };
const dsDir = (symbol, res) => path.join(need(), `${symbol}@${res}`);

function encode(bars) {
  const buf = Buffer.alloc(bars.length * REC);
  bars.forEach((b, i) => {
    const o = i * REC;
    buf.writeUInt32BE(b.time, o);
    buf.writeFloatBE(b.open, o + 4); buf.writeFloatBE(b.high, o + 8); buf.writeFloatBE(b.low, o + 12);
    buf.writeFloatBE(b.close, o + 16); buf.writeFloatBE(b.volume || 0, o + 20);
  });
  return buf;
}
const r6 = (v) => Number(v.toPrecision(7)); // float32 → the decimals it was written with
function decode(buf) {
  const out = new Array(Math.floor(buf.length / REC));
  for (let i = 0; i < out.length; i++) {
    const o = i * REC;
    out[i] = { time: buf.readUInt32BE(o), open: r6(buf.readFloatBE(o + 4)), high: r6(buf.readFloatBE(o + 8)), low: r6(buf.readFloatBE(o + 12)), close: r6(buf.readFloatBE(o + 16)), volume: r6(buf.readFloatBE(o + 20)) };
  }
  return out;
}

async function readMonth(symbol, res, key) {
  try { return decode(await readFile(path.join(dsDir(symbol, res), `${key}.bin`))); } catch { return []; }
}
async function writeMonth(symbol, res, key, bars) {
  await writeFile(path.join(dsDir(symbol, res), `${key}.bin`), encode(bars));
}

async function readMeta(dir) { try { return JSON.parse(await readFile(path.join(dir, 'meta.json'), 'utf8')); } catch { return null; } }
async function monthsOf(symbol, res) {
  try { return (await readdir(dsDir(symbol, res))).filter((f) => /^\d{4}-\d{2}\.bin$/.test(f)).map((f) => f.slice(0, 7)).sort(); } catch { return []; }
}

/** Recomputes a dataset's meta.json from its month files. */
async function refreshMeta(symbol, res, extra = {}) {
  const dir = dsDir(symbol, res);
  const months = await monthsOf(symbol, res);
  if (!months.length) { await rm(dir, { recursive: true, force: true }); return null; }
  let count = 0, size = 0;
  for (const m of months) { const s = await stat(path.join(dir, `${m}.bin`)); count += s.size / REC; size += s.size; }
  const first = (await readMonth(symbol, res, months[0]))[0]?.time;
  const lastBars = await readMonth(symbol, res, months.at(-1));
  const old = (await readMeta(dir)) || {};
  const meta = { ...old, ...extra, symbol, res, name: extra.name || old.name || KNOWN[symbol] || symbol, first, last: lastBars.at(-1)?.time, count, size, updated: Date.now() };
  await writeFile(path.join(dir, 'meta.json'), JSON.stringify(meta));
  return meta;
}

/** Every dataset: [{ symbol, name, res, first, last, count, size }], by symbol. */
export async function listDatasets() {
  let dirs = [];
  try { dirs = await readdir(need()); } catch { return []; }
  const out = [];
  for (const d of dirs) {
    if (!/^[A-Z0-9._-]+@\d+$/.test(d)) continue;
    const m = await readMeta(path.join(root, d));
    if (m) out.push(m);
  }
  return out.sort((a, b) => a.symbol.localeCompare(b.symbol) || a.res - b.res);
}

export async function deleteDataset(symbol, res) {
  if (!SYMBOL.test(symbol) || !(res > 0)) throw Object.assign(new Error('Bad dataset'), { status: 400 });
  await rm(dsDir(symbol, res), { recursive: true, force: true });
}

/**
 * Imports one CSV file (streamed, any size) into the dataset of `symbol`. The candle size is
 * detected from the data (the smallest gap between rows). Flat bars with no volume (weekends
 * and closed hours in Dukascopy exports) are skipped unless keepFlat. Existing bars at the same
 * times are replaced; others are kept. onProgress({ rows, bytes, total }) now and then.
 * Returns { symbol, res, added, skipped, first, last }.
 */
export async function importCsv(file, { symbol = null, name = null, keepFlat = false, onProgress = null, zone = undefined } = {}) {
  const sym = (symbol || symbolFromFilename(file) || '').toUpperCase().replace(/[^A-Z0-9._-]/g, '');
  if (!SYMBOL.test(sym)) throw Object.assign(new Error('Name the instrument (e.g. EURUSD)'), { status: 400 });
  const total = (await stat(file)).size;
  const rl = readline.createInterface({ input: createReadStream(file), crlfDelay: Infinity });
  let cols, first = true, rows = 0, skipped = 0, bytes = 0, res = null;
  let toUtc = makeZoneConverter(zone || null);
  const pending = new Map(); // month → Map(time → bar)
  let prev = null;
  let minGap = Infinity;
  const months = new Set();
  // The candle size isn't known until a few rows are read: keep rows in memory per month and
  // write a month as soon as the file has moved past it.
  const flush = async (key) => {
    const m = pending.get(key);
    if (!m) return;
    pending.delete(key);
    const r = res || 60;
    await mkdir(dsDir(sym, r), { recursive: true });
    const old = await readMonth(sym, r, key);
    for (const b of old) if (!m.has(b.time)) m.set(b.time, b);
    await writeMonth(sym, r, key, [...m.values()].sort((a, b) => a.time - b.time));
  };
  for await (const line of rl) {
    bytes += line.length + 1;
    if (!line.trim()) continue;
    const cells = splitLine(line);
    if (first) {
      first = false;
      cols = detectColumns(cells);
      if (cols === 'bad') throw Object.assign(new Error('This file has no Date/Open/High/Low/Close columns'), { status: 400 });
      if (zone === undefined && cols?.zone) toUtc = makeZoneConverter(cols.zone); // e.g. JForex "Time (EET)"
      if (cols) continue; // a header
    }
    const b = parseRow(cells, cols);
    if (!b) { skipped++; continue; }
    b.time = toUtc(b.time);
    if (prev != null && b.time > prev) minGap = Math.min(minGap, b.time - prev);
    prev = b.time;
    if (!keepFlat && !b.volume && b.open === b.high && b.high === b.low && b.low === b.close) { skipped++; continue; }
    if (res == null && rows >= 50 && Number.isFinite(minGap)) res = minGap;
    const key = monthKey(b.time);
    if (!pending.has(key)) pending.set(key, new Map());
    pending.get(key).set(b.time, b);
    months.add(key);
    rows++;
    if (res != null && pending.size > 2) {
      const done = [...pending.keys()].filter((k) => k !== key).sort();
      for (const k of done.slice(0, -1)) await flush(k);
    }
    if (onProgress && rows % 50000 === 0) onProgress({ rows, bytes, total });
  }
  if (!rows) throw Object.assign(new Error('No candles found in this file'), { status: 400 });
  if (res == null) res = Number.isFinite(minGap) ? minGap : 60;
  for (const k of [...pending.keys()].sort()) await flush(k);
  const meta = await refreshMeta(sym, res, { source: 'csv', ...(name ? { name } : {}) });
  onProgress?.({ rows, bytes: total, total });
  return { symbol: sym, res, added: rows, skipped, first: meta.first, last: meta.last, months: months.size, zone: zone === undefined ? (cols?.zone ?? null) : zone };
}

// --- queries ----------------------------------------------------------------------------
/** The best dataset for a timeframe: the largest candle size that divides it. */
async function pickDataset(symbol, tf) {
  const all = (await listDatasets()).filter((d) => d.symbol === symbol);
  if (!all.length) throw Object.assign(new Error(`No imported data for ${symbol}`), { status: 404 });
  const usable = all.filter((d) => (tf.daily ? d.res <= 86400 && 86400 % d.res === 0 : tf.sec % d.res === 0 && d.res <= tf.sec));
  if (!usable.length) throw Object.assign(new Error(`The imported ${symbol} data is in ${all[0].res / 60}-minute candles: choose that timeframe or a larger one`), { status: 400 });
  return usable.sort((a, b) => b.res - a.res)[0];
}

function nextMonth(key, dir) {
  let [y, m] = key.split('-').map(Number);
  m += dir;
  if (m === 0) { m = 12; y--; } else if (m === 13) { m = 1; y++; }
  return `${y}-${String(m).padStart(2, '0')}`;
}

/** Groups base bars into the timeframe (UTC grid: days, weeks from Monday, months). */
const toTf = (bars, tf, res) => (!tf.daily && tf.sec === res ? bars : aggregateUtc(bars, tf));

/**
 * Candles of an imported symbol in any timeframe (UTC times):
 *   before: the `count` bars before this time (scrolling back);
 *   after:  the `count` bars after this time (a replay moving forward);
 *   around: bars on both sides of this time (a replay starting there);
 *   none:   the latest `count` bars of the dataset.
 * Returns { meta, bars, more: { older, newer } }.
 */
export async function historyCandles(symbol, tfId, { before = null, after = null, around = null, count = 1500 } = {}) {
  if (!SYMBOL.test(symbol)) throw Object.assign(new Error('Bad symbol'), { status: 400 });
  const tf = parseTf(tfId);
  if (!tf) throw Object.assign(new Error('Bad timeframe'), { status: 400 });
  const ds = await pickDataset(symbol, tf);
  const months = await monthsOf(symbol, ds.res);
  const factor = tf.daily ? (tf.unit === 'D' ? 86400 : tf.unit === 'W' ? 7 * 86400 : 31 * 86400) / ds.res : tf.sec / ds.res;
  const want = Math.min(20000, Math.max(10, count)) * factor;
  const collect = async (start, dir, stop) => {
    let key = start, got = [];
    while (months.includes(key) || (dir < 0 ? key >= months[0] : key <= months.at(-1))) {
      const bars = (await readMonth(symbol, ds.res, key)).filter(stop);
      got = dir < 0 ? bars.concat(got) : got.concat(bars);
      if (got.length >= want) break;
      key = nextMonth(key, dir);
    }
    return dir < 0 ? got.slice(-want) : got.slice(0, want);
  };
  let raw;
  if (around != null) {
    const older = await collect(monthKey(around), -1, (b) => b.time <= around);
    const newer = await collect(monthKey(around), 1, (b) => b.time > around);
    raw = older.slice(-Math.ceil(want / 2)).concat(newer.slice(0, Math.ceil(want / 2)));
  } else if (after != null) raw = await collect(monthKey(after), 1, (b) => b.time > after);
  else if (before != null) raw = await collect(monthKey(before), -1, (b) => b.time < before);
  else raw = await collect(months.at(-1), -1, () => true);
  // A bar of the timeframe cut at the end of what was read would be incomplete: leave it out
  // (unless it is the dataset's last bar, which is simply the latest).
  const readLast = raw.at(-1)?.time;
  if (raw.length && (tf.daily || tf.sec !== ds.res) && raw.at(-1).time < ds.last) {
    const cut = utcBucket(raw.at(-1).time, tf);
    raw = raw.filter((b) => b.time < cut);
  }
  let bars = toTf(raw, tf, ds.res);
  if (before != null) bars = bars.filter((b) => b.time < before);
  if (after != null) bars = bars.filter((b) => b.time > after);
  return {
    meta: {
      symbol, name: ds.name, exchange: 'Imported data', type: 'cfd', currency: '',
      precision: Math.min(6, Math.max(0, ...bars.slice(-50).map((b) => (String(b.close).split('.')[1] || '').length))),
      first: ds.first, last: ds.last, res: ds.res,
    },
    bars,
    more: { older: !!raw.length && raw[0].time > ds.first, newer: readLast != null && readLast < ds.last },
  };
}
