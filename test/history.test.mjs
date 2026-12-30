// Tests for imported historical data (lib/history.mjs): CSV formats (Dukascopy, MetaTrader,
// ISO, Unix), import into the local store, and queries for replay (around / after / before).
// Run: node test/history.test.mjs
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  parseTime, detectColumns, parseRow, symbolFromFilename, setHistoryDir, importCsv, listDatasets, historyCandles, deleteDataset,
} from '../lib/history.mjs';

let failed = 0;
const tests = [];
const test = (name, fn) => tests.push([name, fn]);
const utc = (s) => Date.parse(`${s}Z`) / 1000;
const dir = mkdtempSync(path.join(os.tmpdir(), 'ac-history-test-'));
setHistoryDir(dir);

const pad = (n) => String(n).padStart(2, '0');
const duka = (t) => { const d = new Date(t * 1000); return `${pad(d.getUTCDate())}.${pad(d.getUTCMonth() + 1)}.${d.getUTCFullYear()} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:00.000`; };
/** A Dukascopy-style 1-minute export: weekend rows flat with no volume. */
function dukascopyCsv(file, startISO, days, base = 1.1) {
  const rows = ['Gmt time,Open,High,Low,Close,Volume'];
  let t = utc(startISO), p = base;
  for (let i = 0; i < days * 1440; i++, t += 60) {
    const wd = new Date(t * 1000).getUTCDay();
    if (wd === 6 || (wd === 0 && new Date(t * 1000).getUTCHours() < 22)) { rows.push(`${duka(t)},${p},${p},${p},${p},0`); continue; }
    const o = p; p = +(p + ((i % 7) - 3) * 0.00001).toFixed(5);
    rows.push(`${duka(t)},${o},${(Math.max(o, p) + 0.00002).toFixed(5)},${(Math.min(o, p) - 0.00002).toFixed(5)},${p},${100 + (i % 9)}`);
  }
  writeFileSync(file, rows.join('\r\n'));
  return rows.length - 1;
}

test('times: Dukascopy, Dukascopy local with offset, MetaTrader, ISO, Unix', () => {
  assert.equal(parseTime('02.01.2024 00:05:00.000'), utc('2024-01-02T00:05:00'));
  assert.equal(parseTime('02.01.2024 01:05:00.000 GMT+0100'), utc('2024-01-02T00:05:00'));
  assert.equal(parseTime('2024.01.02 00:05'), utc('2024-01-02T00:05:00'));
  assert.equal(parseTime('2024-01-02T00:05:00Z'), utc('2024-01-02T00:05:00'));
  assert.equal(parseTime('1704153900'), utc('2024-01-02T00:05:00'));
  assert.equal(parseTime('1704153900000'), utc('2024-01-02T00:05:00'));
  assert.ok(Number.isNaN(parseTime('not a date')));
});

test('columns: header detection and the usual orders without one', () => {
  assert.deepEqual(detectColumns(['Gmt time', 'Open', 'High', 'Low', 'Close', 'Volume']), { time: 0, open: 1, high: 2, low: 3, close: 4, volume: 5, zone: null });
  const mt = detectColumns(['<DATE>', '<TIME>', '<OPEN>', '<HIGH>', '<LOW>', '<CLOSE>', '<TICKVOL>']);
  assert.deepEqual([mt.time, mt.time2, mt.open, mt.close], [0, 1, 2, 5]);
  assert.equal(detectColumns(['02.01.2024 00:05:00.000', '1.1', '1.2', '1.0', '1.1', '5']), null, 'data row, not a header');
  assert.equal(detectColumns(['Name', 'Price']), 'bad');
  assert.deepEqual(parseRow(['2024.01.02', '00:05', '1.1', '1.2', '1.0', '1.15', '42'], null),
    { time: utc('2024-01-02T00:05:00'), open: 1.1, high: 1.2, low: 1, close: 1.15, volume: 42 });
  assert.equal(parseRow(['02.01.2024 00:05:00.000', '1.1', '1.0', '1.2', '1.1', '1'], null), null, 'high below low');
});

test('JForex exports: "Time (EET)" with EU summer time is converted to UTC', async () => {
  const { zoneFromHeader, makeZoneConverter } = await import('../lib/history.mjs');
  assert.equal(zoneFromHeader('Time (EET)'), 'Europe/Athens');
  assert.equal(zoneFromHeader('Gmt time'), null);
  assert.equal(zoneFromHeader('Time (UTC)'), null);
  assert.equal(zoneFromHeader('Date'), undefined);
  const eet = makeZoneConverter('Europe/Athens');
  assert.equal(eet(utc('2024-01-08T00:00:00')), utc('2024-01-07T22:00:00'), 'winter: EET = UTC+2');
  assert.equal(eet(utc('2024-07-08T00:00:00')), utc('2024-07-07T21:00:00'), 'summer: EEST = UTC+3');
  const file = path.join(dir, 'XAGUSD_1 Min_Bid_2024.07.08_2024.07.08.csv');
  writeFileSync(file, ['Time (EET),Open,High,Low,Close,Volume ', '2024.07.08 00:00:00,30.1,30.2,30.0,30.15,5', '2024.07.08 00:01:00,30.15,30.2,30.1,30.12,4'].join('\n'));
  const r = await importCsv(file);
  assert.deepEqual([r.symbol, r.zone, r.first], ['XAGUSD', 'Europe/Athens', utc('2024-07-07T21:00:00')]);
  await deleteDataset('XAGUSD', r.res);
});

test('instrument names from Dukascopy file names', () => {
  assert.equal(symbolFromFilename('EURUSD_1 Min_Bid_2003.05.05_2026.11.30.csv'), 'EURUSD');
  assert.equal(symbolFromFilename('USA500IDXUSD_1 Min_Bid_2011.09.19_2026.11.30.csv'), 'USA500IDXUSD');
  assert.equal(symbolFromFilename('EURUSD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv'), 'EURUSD');
  assert.equal(symbolFromFilename('/x/USA500.IDX-USD_Candlestick_1_M_BID_01.01.2024-31.01.2024.csv'), 'USA500IDXUSD');
  assert.equal(symbolFromFilename('USATECH.IDX-USD_Candlestick_1_M_BID.csv'), 'USATECHIDXUSD');
  assert.equal(symbolFromFilename('XAUUSD_Candlestick_1_M_BID_01.01.2003-31.12.2003.csv'), 'XAUUSD');
});

test('import: 1-minute candles, flat weekend rows skipped, months stored, no duplicates on re-import', async () => {
  const file = path.join(dir, 'EURUSD_Candlestick_1_M_BID_29.12.2023-12.01.2024.csv');
  const total = dukascopyCsv(file, '2023-12-29T20:00:00', 14);
  const r = await importCsv(file);
  assert.equal(r.symbol, 'EURUSD');
  assert.equal(r.res, 60);
  assert.ok(r.skipped > 2000 && r.added + r.skipped === total, `${r.added}+${r.skipped}=${total}`);
  const [ds] = await listDatasets();
  assert.deepEqual([ds.symbol, ds.res, ds.count, ds.name], ['EURUSD', 60, r.added, 'EUR/USD']);
  await importCsv(file);
  assert.equal((await listDatasets())[0].count, r.added);
});

test('a second file extends the same dataset (Dukascopy exports by year)', async () => {
  const file = path.join(dir, 'EURUSD_Candlestick_1_M_BID_13.01.2024-19.01.2024.csv');
  dukascopyCsv(file, '2024-01-13T00:00:00', 7, 1.09);
  await importCsv(file);
  const [ds] = await listDatasets();
  assert.equal(ds.last, utc('2024-01-19T23:59:00'));
  assert.equal(ds.first, utc('2023-12-29T20:00:00'));
});

test('queries: latest, around a date, after (replay forward), before (scrolling back)', async () => {
  const latest = await historyCandles('EURUSD', '5m', { count: 100 });
  assert.equal(latest.bars.length, 100);
  assert.equal(latest.more.newer, false);
  assert.ok(latest.bars.every((b) => b.time % 300 === 0));
  const at = utc('2024-01-10T12:00:00');
  const around = await historyCandles('EURUSD', '15m', { around: at, count: 200 });
  assert.ok(around.bars.some((b) => b.time === at));
  assert.ok(around.bars[0].time < at && around.bars.at(-1).time > at);
  const after = await historyCandles('EURUSD', '1h', { after: at, count: 10 });
  assert.ok(after.bars.length >= 9 && after.bars[0].time === at + 3600, JSON.stringify(after.bars[0]));
  const before = await historyCandles('EURUSD', '1m', { before: at, count: 30 });
  assert.equal(before.bars.length, 30);
  assert.equal(before.bars.at(-1).time, at - 60);
  const days = await historyCandles('EURUSD', '1D', { count: 30 });
  assert.ok(days.bars.every((b) => b.time % 86400 === 0));
  assert.equal(days.meta.precision, 5);
});

test('errors: unknown symbol, timeframe smaller than the data, bad input', async () => {
  await assert.rejects(historyCandles('NOPE', '5m'), /No imported data/);
  const hourly = path.join(dir, 'XAUUSD_Candlestick_1_Hour_BID.csv');
  writeFileSync(hourly, ['Gmt time,Open,High,Low,Close,Volume', ...Array.from({ length: 80 }, (_, i) => `${duka(utc('2024-01-02T00:00:00') + i * 3600)},2050.10,2051.00,2049.50,2050.40,10`)].join('\n'));
  const r = await importCsv(hourly);
  assert.equal(r.res, 3600);
  await assert.rejects(historyCandles('XAUUSD', '5m'), /60-minute candles|choose that timeframe/);
  assert.equal((await historyCandles('XAUUSD', '4h', { count: 10 })).bars.length, 10, 'hourly data grouped into 4h');
  await assert.rejects(historyCandles('../x', '5m'), /Bad symbol/);
  const bad = path.join(dir, 'bad.csv');
  writeFileSync(bad, 'Name,Price\nfoo,1\n');
  await assert.rejects(importCsv(bad, { symbol: 'FOO' }), /no Date\/Open\/High\/Low\/Close/);
  await deleteDataset('XAUUSD', 3600);
  assert.ok(!(await listDatasets()).some((d) => d.symbol === 'XAUUSD'));
});

for (const [name, fn] of tests) {
  try { await fn(); console.log(`  ok   ${name}`); } catch (e) { failed++; console.log(`  FAIL ${name}\n       ${e.stack.split('\n').slice(0, 3).join('\n       ')}`); }
}
rmSync(dir, { recursive: true, force: true });
console.log(failed ? `\n${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
