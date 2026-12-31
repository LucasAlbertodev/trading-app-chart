// Writes sample CSV files (history-csv/), imports them with the Node code (../../../lib/history.mjs)
// and records what it returned and the files it wrote (golden-history/). The Rust tests import the
// same CSVs and must produce the same results and the same bytes. Run it again only when
// lib/history.mjs changes:  node src-tauri/tests/fixtures/make-history-golden.mjs
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { importCsv, listDatasets, historyCandles, setHistoryDir } from '../../../lib/history.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const CSV = path.join(here, 'history-csv');
const GOLDEN = path.join(here, 'golden-history');
for (const dir of [CSV, GOLDEN]) { rmSync(dir, { recursive: true, force: true }); mkdirSync(dir, { recursive: true }); }

let seed = 20261231;
const rnd = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
const pad = (n, w = 2) => String(n).padStart(w, '0');
const utc = (y, m, d, h = 0, mi = 0) => Date.UTC(y, m - 1, d, h, mi) / 1000;
const parts = (t) => { const d = new Date(t * 1000); return { y: d.getUTCFullYear(), m: d.getUTCMonth() + 1, d: d.getUTCDate(), h: d.getUTCHours(), mi: d.getUTCMinutes(), wd: d.getUTCDay() }; };
const duka = (t) => { const p = parts(t); return `${pad(p.d)}.${pad(p.m)}.${p.y} ${pad(p.h)}:${pad(p.mi)}:00.000`; };
const mt = (t) => { const p = parts(t); return [`${p.y}.${pad(p.m)}.${pad(p.d)}`, `${pad(p.h)}:${pad(p.mi)}`]; };
const iso = (t) => new Date(t * 1000).toISOString().slice(0, 19) + 'Z';

/** OHLCV rows: [t, o, h, l, c, v] at the given times, decimals digits. */
function walk(times, start, decimals, { flatWhen = () => false } = {}) {
  let p = start;
  return times.map((t, i) => {
    if (flatWhen(t)) return [t, p, p, p, p, 0];
    const o = p, c = +(p + (rnd() - 0.5) * start * 0.001).toFixed(decimals);
    const h = +(Math.max(o, c) + rnd() * start * 0.0004).toFixed(decimals), l = +(Math.min(o, c) - rnd() * start * 0.0004).toFixed(decimals);
    p = c;
    return [t, o, h, l, c, 10 + Math.floor(rnd() * 90)];
  });
}
const every = (from, step, count) => Array.from({ length: count }, (_, i) => from + i * step);
const days = (from, n) => Array.from({ length: n }, (_, i) => from + i * 86400);
const session = (day, bars, step) => every(day + 8 * 3600, step, bars); // 08:00 UTC onwards

const files = [];
const add = (name, text, opts = {}) => { writeFileSync(path.join(CSV, name), text); files.push({ name, opts }); };

// 1. Dukascopy 5-minute export, CRLF, 60 days, weekends flat with no volume.
{
  const times = days(utc(2023, 11, 27), 70).flatMap((d) => session(d, 30, 300));
  const rows = walk(times, 1.1, 5, { flatWhen: (t) => { const w = parts(t).wd; return w === 6 || w === 0; } });
  add('EURUSD_Candlestick_5_M_BID_27.11.2023-05.02.2024.csv', ['Gmt time,Open,High,Low,Close,Volume', ...rows.map(([t, o, h, l, c, v]) => `${duka(t)},${o},${h},${l},${c},${v}`)].join('\r\n'));
}
// 2. The same instrument again: overlapping times with other prices replace the stored bars.
{
  const rows = walk(session(utc(2024, 1, 10), 30, 300).concat(session(utc(2024, 2, 6), 30, 300)), 1.2, 5);
  add('EURUSD_part2.csv', ['Gmt time,Open,High,Low,Close,Volume', ...rows.map(([t, o, h, l, c, v]) => `${duka(t)},${o},${h},${l},${c},${v}`)].join('\n'), { symbol: 'eurusd' });
}
// 3. Hourly gold with a byte order mark (Excel) and quoted cells.
{
  const rows = walk(every(utc(2024, 1, 2), 3600, 120), 2050, 2);
  add('XAUUSD_Candlestick_1_Hour_BID.csv', '\uFEFF' + ['"Gmt time","Open","High","Low","Close","Volume"', ...rows.map(([t, o, h, l, c, v]) => `"${duka(t)}","${o}","${h}","${l}","${c}","${v}"`)].join('\n'));
}
// 4. MetaTrader, no header: date and time in two cells.
{
  const rows = walk(every(utc(2024, 1, 2), 60, 200), 1.27, 5);
  add('GBPUSD.csv', rows.map(([t, o, h, l, c, v]) => `${mt(t).join(',')},${o},${h},${l},${c},${v}`).join('\n'));
}
// 5. MetaTrader export with <DATE> <TIME> headers, tab separated.
{
  const rows = walk(every(utc(2024, 1, 3), 60, 150), 148.2, 3);
  add('USDJPY_M1.csv', ['<DATE>\t<TIME>\t<OPEN>\t<HIGH>\t<LOW>\t<CLOSE>\t<TICKVOL>\t<VOL>\t<SPREAD>', ...rows.map(([t, o, h, l, c, v]) => `${mt(t).join('\t')}\t${o}\t${h}\t${l}\t${c}\t${v}\t0\t2`)].join('\n'), { symbol: 'USDJPY' });
}
// 6. JForex "Time (EET)" across the EU summer time change (31 March 2024).
{
  const wall = (y, m, d, h, mi) => `${y}.${pad(m)}.${pad(d)} ${pad(h)}:${pad(mi)}:00`;
  const rows = [];
  let p = 27.5;
  for (const [d, hs] of [[30, [22, 23]], [31, [0, 1, 2, 3, 4, 5]], [1, [0, 1]]]) for (const h of hs) for (let mi = 0; mi < 60; mi += 15) { const c = +(p + (rnd() - 0.5) * 0.1).toFixed(3); rows.push(`${wall(2024, d === 1 ? 4 : 3, d, h, mi)},${p},${Math.max(p, c) + 0.01},${Math.min(p, c) - 0.01},${c},${5 + mi}`); p = c; }
  add('XAGUSD_1 Min_Bid_2024.csv', ['Time (EET),Open,High,Low,Close,Volume ', ...rows].join('\n'));
}
// 7. ISO times, semicolons, junk and blank lines, a lone CR line break.
{
  const rows = walk(every(utc(2024, 1, 2), 3600, 100), 42000, 1).map(([t, o, h, l, c, v]) => `${iso(t)};${o};${h};${l};${c};${v}`);
  rows.splice(10, 0, 'garbage;;;;;', '', '2024-01-02T10:00:00Z;5;4;6;5;1' /* high below low */, '2024-13-45T99:99:00Z;1;2;1;2;3');
  add('BTCUSD_iso.csv', ['datetime;open;high;low;close;volume', ...rows].join('\n') + '\n\n', { symbol: 'BTCUSD' });
  add('BTCUSD_cr.csv', ['datetime;open;high;low;close;volume', ...walk(every(utc(2024, 1, 9), 3600, 60), 43000, 1).map(([t, o, h, l, c, v]) => `${iso(t)};${o};${h};${l};${c};${v}`)].join('\r'), { symbol: 'BTCUSD' });
}
// 8. Unix seconds with no header; milliseconds in another file.
{
  const rows = walk(every(utc(2024, 1, 2), 300, 120), 17000, 1);
  add('NASDAQ.csv', rows.map(([t, o, h, l, c, v]) => `${t},${o},${h},${l},${c},${v}`).join('\n'));
  add('USA500_unix_ms.csv', walk(every(utc(2024, 1, 2), 900, 80), 4800, 2).map(([t, o, h, l, c, v]) => `${t * 1000},${o},${h},${l},${c},${v}`).join('\n'), { symbol: 'USA500' });
}
// 9. Dukascopy local time with an offset, and day-month-name dates.
{
  const rows = walk(every(utc(2024, 2, 1), 60, 90), 2.75, 4);
  add('NGAS_offset.csv', rows.map(([t, o, h, l, c, v]) => `${duka(t + 3600).replace('.000', '.000 GMT+0100')},${o},${h},${l},${c},${v}`).join('\n'), { symbol: 'NGAS' });
  const months = ['JAN', 'FEB', 'MAR'];
  add('COPPER_names.csv', walk(every(utc(2024, 2, 5), 600, 70), 3.9, 4).map(([t, o, h, l, c, v]) => { const p = parts(t); return `${pad(p.d)}-${months[p.m - 1].replace(/^./, (x) => x)}-${p.y} ${pad(p.h)}:${pad(p.mi)}:00,${o},${h},${l},${c},${v}`; }).join('\n'), { symbol: 'COPPER' });
}
// 10. Flat bars kept on request.
{
  const rows = walk(every(utc(2024, 1, 2), 60, 120), 10, 2, { flatWhen: (t) => parts(t).mi % 10 < 4 });
  add('FLATTEST.csv', rows.map(([t, o, h, l, c, v]) => `${iso(t)},${o},${h},${l},${c},${v}`).join('\n'), { keepFlat: true });
  add('FLATSKIP.csv', rows.map(([t, o, h, l, c, v]) => `${iso(t)},${o},${h},${l},${c},${v}`).join('\n'));
}
// 11. Files that fail.
add('bad_header.csv', 'Name,Price\nfoo,1\n', { symbol: 'FOO' });
add('empty_rows.csv', 'Date,Open,High,Low,Close\nnot,a,row,at,all\n', { symbol: 'EMPTY' });
add('___.csv', '02.01.2024 00:05:00.000,1,2,0.5,1.5,3\n');

// --- run the Node importer ------------------------------------------------------------------------
const tmp = mkdtempSync(path.join(os.tmpdir(), 'ac-history-golden-'));
setHistoryDir(tmp);
const imports = [];
for (const { name, opts } of files) {
  const entry = { file: name, opts };
  try { entry.result = await importCsv(path.join(CSV, name), opts); } catch (e) { entry.error = e.message; }
  imports.push(entry);
  console.log(entry.error ? `error  ${name}: ${entry.error}` : `ok     ${name}: ${entry.result.symbol}@${entry.result.res} +${entry.result.added} (${entry.result.skipped} skipped) zone=${entry.result.zone}`);
}
writeFileSync(path.join(GOLDEN, 'imports.json'), JSON.stringify(imports, null, 1));
writeFileSync(path.join(GOLDEN, 'list.json'), JSON.stringify(await listDatasets(), null, 1));
cpSync(path.join(tmp, 'history'), path.join(GOLDEN, 'store'), { recursive: true });

const queries = [
  ['EURUSD', '5m', { count: 100 }], ['EURUSD', '5m', {}], ['EURUSD', '15m', { around: utc(2024, 1, 10, 8, 40), count: 200 }],
  ['EURUSD', '1h', { after: utc(2024, 1, 10, 8, 40), count: 10 }], ['EURUSD', '1h', { before: utc(2024, 1, 10, 9, 0), count: 10 }],
  ['EURUSD', '10m', { before: utc(2024, 2, 1), count: 50 }], ['EURUSD', '1D', { count: 30 }], ['EURUSD', '1W', { count: 10 }],
  ['EURUSD', '1M', { count: 12 }], ['EURUSD', '45m', { count: 40 }], ['EURUSD', '1m', { count: 10 }], ['EURUSD', '2D', {}],
  ['EURUSD', '5m', { around: utc(2023, 11, 1), count: 20 }], ['EURUSD', '5m', { after: utc(2030, 1, 1), count: 20 }],
  ['EURUSD', '5m', { before: utc(2023, 11, 28), count: 20 }],
  ['XAUUSD', '4h', { count: 10 }], ['XAUUSD', '1h', { count: 500 }], ['XAUUSD', '5m', {}], ['XAUUSD', '1D', {}],
  ['GBPUSD', '1m', { count: 50 }], ['GBPUSD', '30m', { count: 3 }], ['USDJPY', '1m', { count: 500 }], ['XAGUSD', '15m', {}],
  ['BTCUSD', '1h', { count: 300 }], ['BTCUSD', '6h', { count: 100 }], ['NASDAQ', '5m', { count: 50 }], ['NASDAQ', '1h', {}],
  ['USA500', '15m', {}], ['NGAS', '1m', {}], ['COPPER', '10m', {}], ['FLATTEST', '1m', {}], ['FLATSKIP', '1m', {}],
  ['NOPE', '5m', {}], ['../x', '5m', {}], ['EURUSD', 'zzz', {}],
];
const results = [];
for (const [symbol, tf, q] of queries) {
  const entry = { symbol, tf, query: q };
  try { entry.result = await historyCandles(symbol, tf, q.count ? q : { ...q, count: 1500 }); } catch (e) { entry.error = e.message; entry.status = e.status; }
  results.push(entry);
}
writeFileSync(path.join(GOLDEN, 'queries.json'), JSON.stringify(results, null, 1));
console.log(`${results.filter((r) => r.result).length} queries ok, ${results.filter((r) => r.error).length} errors`);
rmSync(tmp, { recursive: true, force: true });
