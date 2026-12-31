// Writes the canned Capital.com answers (capital/) and what the Node server (../../../server.mjs)
// answers to them (golden-capital/). The Rust tests feed the same canned answers to the Rust server
// and compare. Run it again only when the Node routes change:
//   node src-tauri/tests/fixtures/make-capital-golden.mjs
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const CAPITAL = path.join(here, 'capital');
const GOLDEN = path.join(here, 'golden-capital');
for (const dir of [CAPITAL, GOLDEN]) { rmSync(dir, { recursive: true, force: true }); mkdirSync(dir, { recursive: true }); }

const GOOD = { apiKey: 'key-1', identifier: 'user@example.com', password: 'pw-1', env: 'demo' };

// --- canned Capital.com answers --------------------------------------------------------------------
let seed = 20261231;
const rnd = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
const stamp = (t) => new Date(t * 1000).toISOString().slice(0, 19);
const quote = (v, spread) => ({ bid: +v.toFixed(5), ask: +(v + spread).toFixed(5) });

function prices({ from, step, count, start, spread, decimals = 1, holes = [] }) {
  let px = start;
  const out = [];
  for (let i = 0; i < count; i++) {
    const o = px, c = +(px + (rnd() - 0.5) * start * 0.002).toFixed(decimals);
    const h = +(Math.max(o, c) + rnd() * start * 0.0008).toFixed(decimals), l = +(Math.min(o, c) - rnd() * start * 0.0008).toFixed(decimals);
    const row = {
      snapshotTime: stamp(from + i * step), snapshotTimeUTC: stamp(from + i * step),
      openPrice: quote(o, spread), closePrice: quote(c, spread), highPrice: quote(h, spread), lowPrice: quote(l, spread),
      lastTradedVolume: holes.includes(i) ? 0 : 50 + Math.floor(rnd() * 500),
    };
    if (holes.includes(i)) { row.openPrice = { ask: row.openPrice.ask }; row.highPrice = {}; delete row.lowPrice; } // bid missing, or nothing at all
    out.push(row);
    px = c;
  }
  return { prices: out, instrumentType: 'INDICES' };
}

const utc = (y, m, d, h = 0, mi = 0) => Date.UTC(y, m - 1, d, h, mi) / 1000;
const fixtures = {
  'session': { currentAccountId: 'ACC-1' },
  'search-nasdaq': { markets: [
    { epic: 'US100', instrumentName: 'US Tech 100', instrumentType: 'INDICES', bid: 21034.5, offer: 21035.5, percentageChange: 0.42, marketStatus: 'TRADEABLE' },
    { epic: 'NASDAQ', instrumentName: 'Nasdaq Inc.', instrumentType: 'SHARES', bid: 77.1, offer: 77.2, percentageChange: -1.1, marketStatus: 'EDITS_ONLY' },
    { epic: 'ODD', instrumentType: 'SOMETHING', percentageChange: 'n/a' },
    { instrumentName: 'No epic', instrumentType: 'CURRENCIES' },
  ] },
  'quotes-US100_BTCUSD_GBPUSD': { marketDetails: [
    { instrument: { epic: 'US100', name: 'US Tech 100' }, snapshot: { bid: 21034.5, offer: 21035.5, percentageChange: 0.42, decimalPlacesFactor: 1 } },
    { instrument: { epic: 'BTCUSD', name: 'Bitcoin' }, snapshot: { bid: 49098.9, offer: 49120.1, percentageChange: -2.5 } },
    { instrument: { epic: 'GBPUSD', name: 'GBP/USD' }, snapshot: { offer: 1.26512, percentageChange: 0 } },
  ] },
  'quotes-OLD': { markets: [{ epic: 'OLD', instrumentName: 'Old shape', bid: 10.25, offer: 10.3, percentageChange: 5 }] },
  'market-US100': { instrument: { name: 'US Tech 100', type: 'INDICES', currency: 'USD' }, snapshot: { bid: 21034.5, offer: 21035.5, decimalPlacesFactor: 1 } },
  'market-GBPUSD': { instrument: { name: 'GBP/USD', type: 'CURRENCIES', currency: 'USD' }, snapshot: { bid: 1.26512, offer: 1.26522 } },
  'market-NOPE': { __status: 404, errorCode: 'error.not-found.epic' },
  'market-BTCUSD': { instrument: { type: 'CRYPTOCURRENCIES' }, snapshot: {} },
  // 15-minute bars from Monday 2026-12-28 22:00 UTC (the CFD week opens Sunday evening), with two bad rows
  'prices-US100-MINUTE_15': prices({ from: utc(2026, 12, 28, 22), step: 900, count: 240, start: 21000, spread: 1, holes: [37, 150] }),
  'prices-US100-HOUR': prices({ from: utc(2026, 12, 22, 22), step: 3600, count: 160, start: 20900, spread: 1 }),
  'prices-US100-MINUTE': prices({ from: utc(2026, 12, 30, 12), step: 60, count: 200, start: 21010, spread: 1 }),
  'prices-US100-MINUTE_5': prices({ from: utc(2026, 12, 30, 12), step: 300, count: 120, start: 21010, spread: 1 }),
  'prices-US100-DAY': prices({ from: utc(2026, 10, 25, 22), step: 86400, count: 60, start: 20000, spread: 1 }),
  'prices-US100-WEEK': prices({ from: utc(2026, 7, 5, 22), step: 7 * 86400, count: 25, start: 19000, spread: 1 }),
  'prices-GBPUSD-MINUTE': prices({ from: utc(2026, 12, 30, 20), step: 60, count: 180, start: 1.265, spread: 0.0001, decimals: 5 }),
  'prices-BTCUSD-HOUR': prices({ from: utc(2026, 12, 29), step: 3600, count: 70, start: 49000, spread: 20 }),
  'prices-NOPE-MINUTE_15': { __status: 404, errorCode: 'error.prices.not-found' },
  'prices-NOPE-HOUR': { __status: 400, errorCode: 'error.invalid.from' },
};
for (const [key, body] of Object.entries(fixtures)) writeFileSync(path.join(CAPITAL, `${key}.json`), JSON.stringify(body));

// --- the Node server, answering from those files ----------------------------------------------------
const realFetch = globalThis.fetch;
const files = new Set(readdirSync(CAPITAL));
const answer = (key, extra) => {
  const file = files.has(`${key}.json`) ? JSON.parse(readFileSync(path.join(CAPITAL, `${key}.json`), 'utf8')) : { __status: 404, errorCode: 'error.prices.not-found' };
  const { __status: status = 200, ...body } = file;
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...extra } });
};
globalThis.fetch = async (input, init = {}) => {
  const u = new URL(String(input));
  if (u.hostname === '127.0.0.1') return realFetch(input, init);
  const headers = Object.fromEntries(Object.entries(init.headers || {}).map(([k, v]) => [k.toLowerCase(), v]));
  if (u.pathname === '/api/v1/session') {
    if (headers['x-cap-api-key'] !== GOOD.apiKey) return new Response(JSON.stringify({ errorCode: 'error.invalid.api.key' }), { status: 401 });
    const body = JSON.parse(init.body);
    if (body.identifier !== GOOD.identifier || body.password !== GOOD.password) return new Response(JSON.stringify({ errorCode: 'error.invalid.details' }), { status: 401 });
    return answer('session', { CST: 'cst-1', 'X-SECURITY-TOKEN': 'token-1' });
  }
  if (headers.cst !== 'cst-1' || headers['x-security-token'] !== 'token-1') return new Response(JSON.stringify({ errorCode: 'error.null.client.token' }), { status: 401 });
  const epic = decodeURIComponent(u.pathname.split('/').pop());
  if (u.pathname === '/api/v1/markets') {
    if (u.searchParams.has('searchTerm')) return answer(`search-${u.searchParams.get('searchTerm')}`);
    return answer(`quotes-${u.searchParams.get('epics').replaceAll(',', '_')}`);
  }
  if (u.pathname.startsWith('/api/v1/markets/')) return answer(`market-${epic}`);
  if (u.pathname.startsWith('/api/v1/prices/')) return answer(`prices-${epic}-${u.searchParams.get('resolution')}`);
  return new Response('{}', { status: 404 });
};

const { startServer, setCapitalConfig } = await import('../../../server.mjs');
const { server, port } = await startServer({ port: 0, host: '127.0.0.1' });

const before = utc(2026, 12, 30, 6); // the first bar the chart already has
const after = utc(2026, 12, 29, 12);
const cases = [
  ['status', '/api/capital/status'],
  ['search', '/api/capital/search?q=nasdaq'],
  ['search-empty', '/api/capital/search?q=%20'],
  ['search-unknown-term', '/api/capital/search?q=zzz'],
  ['quotes', '/api/capital/quotes?symbols=US100,BTCUSD,GBPUSD'],
  ['quotes-old-shape', '/api/capital/quotes?symbols=OLD'],
  ['quotes-none', '/api/capital/quotes?symbols=a%20b,'],
  ['candles-15m', '/api/capital/candles?instrument=US100&tf=15m'],
  ['candles-45m', '/api/capital/candles?instrument=US100&tf=45m'],
  ['candles-5m-native', '/api/capital/candles?instrument=US100&tf=5m'],
  ['candles-10m-from-5m', '/api/capital/candles?instrument=US100&tf=10m'],
  ['candles-7m-from-1m', '/api/capital/candles?instrument=US100&tf=7m'],
  ['candles-1h-before', `/api/capital/candles?instrument=US100&tf=1h&before=${before}`],
  ['candles-3h-from-1h', '/api/capital/candles?instrument=US100&tf=3h'],
  ['candles-1D', '/api/capital/candles?instrument=US100&tf=1D'],
  ['candles-1W', '/api/capital/candles?instrument=US100&tf=1W'],
  ['candles-1M', '/api/capital/candles?instrument=US100&tf=1M'],
  ['candles-1D-before', `/api/capital/candles?instrument=US100&tf=1D&before=${utc(2026, 12, 1)}`],
  ['candles-want', '/api/capital/candles?instrument=US100&tf=15m&count=50'],
  ['candles-want-junk', '/api/capital/candles?instrument=US100&tf=15m&count=abc'],
  ['candles-after', `/api/capital/candles?instrument=US100&tf=15m&after=${after}`],
  ['candles-forex', '/api/capital/candles?instrument=GBPUSD&tf=1m'],
  ['candles-crypto-no-info-name', '/api/capital/candles?instrument=BTCUSD&tf=2h'],
  ['candles-unknown-epic', '/api/capital/candles?instrument=NOPE&tf=15m'],
  ['candles-bad-range', '/api/capital/candles?instrument=NOPE&tf=1h'],
  ['candles-bad-instrument', '/api/capital/candles?instrument=a%20b&tf=15m'],
  ['candles-no-instrument', '/api/capital/candles?tf=15m'],
  ['candles-bad-timeframe', '/api/capital/candles?instrument=US100&tf=zzz'],
  ['candles-bad-before', '/api/capital/candles?instrument=US100&tf=15m&before=5'],
  ['candles-bad-after', '/api/capital/candles?instrument=US100&tf=15m&after=5'],
  ['unknown-route', '/api/capital/orders'],
  ['status-wrong-password', '/api/capital/status', { ...GOOD, password: 'nope' }],
  ['status-wrong-key', '/api/capital/status', { ...GOOD, apiKey: 'other' }],
  ['search-wrong-password', '/api/capital/search?q=nasdaq', { ...GOOD, password: 'nope' }],
  ['status-not-configured', '/api/capital/status', { apiKey: '', identifier: '', password: '', env: 'demo' }],
  ['search-not-configured', '/api/capital/search?q=nasdaq', { apiKey: '', identifier: '', password: '', env: 'demo' }],
];
setCapitalConfig(GOOD);
for (const [name, url, config] of cases) {
  if (config) setCapitalConfig(config); else setCapitalConfig(GOOD);
  const r = await realFetch(`http://127.0.0.1:${port}${url}`);
  const body = await r.json();
  writeFileSync(path.join(GOLDEN, `${name}.json`), JSON.stringify({ url, config: config || GOOD, status: r.status, body }, null, 1));
  console.log(String(r.status), name, r.headers.get('access-control-allow-origin') ?? '(no CORS)');
}
server.close();
process.exit(0);
