// Writes the canned Yahoo answers (yahoo/) and what the Node server (../../../server.mjs) answers
// to them (golden/). The Rust tests feed the same canned answers to the Rust server and compare.
// Run it again only when the Node routes change:  node src-tauri/tests/fixtures/make-golden.mjs
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const YAHOO = path.join(here, 'yahoo');
const GOLDEN = path.join(here, 'golden');
for (const dir of [YAHOO, GOLDEN]) { rmSync(dir, { recursive: true, force: true }); mkdirSync(dir, { recursive: true }); }

// --- canned Yahoo answers --------------------------------------------------------------------
let seed = 20261218;
const rnd = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
const OFF = -18000; // New York, winter
const DAY = 86400;
const DAYS = [7, 8, 9, 10, 11, 14, 15, 16, 17, 18].map((d) => Date.UTC(2026, 11, d) / 1000); // 00:00 UTC, Mon-Fri
const period = (day, from, to) => ({ timezone: 'EST', start: day + from, end: day + to, gmtoffset: OFF });
const OPEN = 52200, CLOSE = 75600, PRE = 32400, POST = 90000; // 9:30, 16:00, 4:00, 20:00 New York, in seconds after 00:00 UTC

function meta(symbol, extra = {}) {
  const last = DAYS[DAYS.length - 1];
  return {
    currency: 'USD', symbol, exchangeName: 'NMS', fullExchangeName: 'NasdaqGS', instrumentType: 'EQUITY', gmtoffset: OFF, timezone: 'EST',
    regularMarketPrice: 190.12, chartPreviousClose: 188.4, priceHint: 2, longName: 'Apple Inc.', shortName: 'Apple',
    currentTradingPeriod: { pre: period(last, PRE, OPEN), regular: period(last, OPEN, CLOSE), post: period(last, CLOSE, POST) },
    tradingPeriods: {
      pre: DAYS.map((d) => [period(d, PRE, OPEN)]), regular: DAYS.map((d) => [period(d, OPEN, CLOSE)]), post: DAYS.map((d) => [period(d, CLOSE, POST)]),
    },
    ...extra,
  };
}

/** Bars every `step` seconds from `from` to `to` (seconds after 00:00 UTC) on each day. */
function intraday({ symbol, step, from = OPEN, to = CLOSE, closePrint = true, spike = null, livePoint = true, hole = null }) {
  const ts = [], open = [], high = [], low = [], close = [], volume = [];
  let px = 180;
  DAYS.forEach((day, di) => {
    for (let t = from, k = 0; t < to; t += step, k++) {
      const o = px, c = +(px + (rnd() - 0.5) * 1.2).toFixed(2);
      let h = +(Math.max(o, c) + rnd() * 0.4).toFixed(2), l = +(Math.min(o, c) - rnd() * 0.4).toFixed(2);
      if (spike && di === spike.day && k === spike.bar) l = spike.low;
      ts.push(day + t); open.push(+o.toFixed(2)); high.push(h); low.push(l); close.push(c); volume.push(1000 + Math.floor(rnd() * 4000));
      if (hole && di === hole.day && k === hole.bar) { open[open.length - 1] = null; high[high.length - 1] = null; low[low.length - 1] = null; close[close.length - 1] = null; volume[volume.length - 1] = null; }
      px = c;
    }
    if (closePrint) { ts.push(day + to); open.push(px); high.push(px); low.push(px); close.push(px); volume.push(0); }
  });
  if (livePoint) { // Yahoo's last point is "now", a little after the last bar
    const lastDay = DAYS[DAYS.length - 1];
    ts.push(lastDay + to - step + Math.min(120, step - 1)); open.push(px); high.push(+(px + 0.3).toFixed(2)); low.push(+(px - 0.1).toFixed(2)); close.push(+(px + 0.2).toFixed(2)); volume.push(777);
  }
  return { chart: { result: [{ meta: meta(symbol), timestamp: ts, indicators: { quote: [{ open, high, low, close, volume }] } }], error: null } };
}

function daily(symbol) {
  const ts = [], open = [], high = [], low = [], close = [], volume = [];
  let px = 150;
  for (let i = 0; i < 40; i++) {
    const day = Date.UTC(2026, 10, 2) / 1000 + i * DAY; // calendar days, fine for a fixture
    const c = +(px + (rnd() - 0.45) * 3).toFixed(2);
    ts.push(day + OPEN); open.push(+px.toFixed(2)); high.push(+(Math.max(px, c) + 1).toFixed(2)); low.push(+(Math.min(px, c) - 1).toFixed(2)); close.push(c); volume.push(5e7 + Math.floor(rnd() * 1e7));
    px = c;
  }
  ts.push(ts[ts.length - 1] + 3 * 3600); open.push(px); high.push(px + 0.5); low.push(px - 0.5); close.push(px + 0.1); volume.push(1234); // today's live point
  return { chart: { result: [{ meta: meta(symbol), timestamp: ts, indicators: { quote: [{ open, high, low, close, volume }] } }], error: null } };
}

const fixtures = {
  'chart-AAPL-1d': daily('AAPL'),
  'chart-AAPL-5m': intraday({ symbol: 'AAPL', step: 300, spike: { day: 3, bar: 20, low: 40 }, hole: { day: 5, bar: 7 } }),
  'chart-AAPL-60m': intraday({ symbol: 'AAPL', step: 3600, from: OPEN, to: CLOSE }),
  'chart-AAPL-60m-pp': intraday({ symbol: 'AAPL', step: 3600, from: PRE, to: POST - 3600 * 0 }),
  'chart-NOPE-1d': { __status: 404, chart: { result: null, error: { code: 'Not Found', description: 'No data found, symbol may be delisted' } } },
  'chart-RATE-1d': { __status: 429, finance: { error: { description: 'Too Many Requests' } } },
  'spark-AAPL_MSFT_BAD': { spark: { result: [
    { symbol: 'AAPL', response: [{ meta: { regularMarketPrice: 187.5, chartPreviousClose: 185.2, priceHint: 2, shortName: 'Apple', fullExchangeName: 'NasdaqGS' } }] },
    { symbol: 'MSFT', response: [{ meta: { regularMarketPrice: 421.1, previousClose: 420, longName: 'Microsoft Corporation', exchangeName: 'NMS', priceHint: 4 } }] },
    { symbol: 'BAD', response: [{ meta: {} }] },
    { symbol: 'ZERO', response: [{ meta: { regularMarketPrice: 5, chartPreviousClose: 0 } }] },
  ], error: null } },
  'search-apple': { quotes: [
    { symbol: 'AAPL', shortname: 'Apple Inc.', exchDisp: 'NASDAQ', typeDisp: 'Equity', quoteType: 'EQUITY' },
    { symbol: 'AAPL261218C00200000', shortname: 'AAPL call', quoteType: 'OPTION' },
    { symbol: 'APLE', longname: 'Apple Hospitality REIT', exchange: 'NYQ', quoteType: 'EQUITY' },
    { name: 'no symbol' },
  ] },
};
for (const [key, body] of Object.entries(fixtures)) writeFileSync(path.join(YAHOO, `${key}.json`), JSON.stringify(body));

// --- the Node server, answering from those files ----------------------------------------------
const realFetch = globalThis.fetch;
globalThis.fetch = async (input, init) => {
  const u = new URL(String(input));
  if (u.hostname === '127.0.0.1') return realFetch(input, init);
  let key;
  if (u.pathname.startsWith('/v8/finance/chart/')) {
    key = `chart-${decodeURIComponent(u.pathname.split('/').pop())}-${u.searchParams.get('interval')}${u.searchParams.get('includePrePost') === 'true' ? '-pp' : ''}`;
    if (!fixtureExists(key)) key = key.replace(/-pp$/, '');
  } else if (u.pathname === '/v7/finance/spark') key = `spark-${u.searchParams.get('symbols').replaceAll(',', '_')}`;
  else if (u.pathname === '/v1/finance/search') key = `search-${u.searchParams.get('q')}`;
  const file = key && readdirSync(YAHOO).includes(`${key}.json`) ? JSON.parse(readFileSync(path.join(YAHOO, `${key}.json`), 'utf8')) : null;
  if (!file) return new Response(JSON.stringify({ chart: { error: { description: `no fixture for ${key}` } } }), { status: 404 });
  const { __status: status = 200, ...body } = file;
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
};
function fixtureExists(key) { return readdirSync(YAHOO).includes(`${key}.json`); }

const { startServer } = await import('../../../server.mjs');
const { server, port } = await startServer({ port: 0, host: '127.0.0.1' });

const cases = {
  'chart-1d-default': '/api/yahoo/chart?symbol=AAPL',
  'chart-5m': '/api/yahoo/chart?symbol=AAPL&tf=5m',
  'chart-2h': '/api/yahoo/chart?symbol=AAPL&tf=2h',
  'chart-1h-live-prepost': '/api/yahoo/chart?symbol=AAPL&tf=1h&live=1&prepost=1',
  'chart-1h': '/api/yahoo/chart?symbol=AAPL&tf=1h',
  'chart-symbol-missing': '/api/yahoo/chart?tf=1D',
  'chart-bad-timeframe': '/api/yahoo/chart?symbol=AAPL&tf=zzz',
  'chart-not-found': '/api/yahoo/chart?symbol=NOPE',
  'chart-rate-limited': '/api/yahoo/chart?symbol=RATE',
  'quotes': '/api/yahoo/quotes?symbols=AAPL,MSFT,BAD,ZERO',
  'quotes-none': '/api/yahoo/quotes',
  'search': '/api/yahoo/search?q=apple',
  'search-empty': '/api/yahoo/search?q=',
};
for (const [name, url] of Object.entries(cases)) {
  const r = await realFetch(`http://127.0.0.1:${port}${url}`);
  writeFileSync(path.join(GOLDEN, `${name}.json`), JSON.stringify({ url, status: r.status, body: await r.json() }, null, 1));
  console.log(String(r.status), name);
}
server.close();
