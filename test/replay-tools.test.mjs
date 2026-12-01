// Replay-trading helpers: risk sizing, risk/reward, skip-to targets, max excursion, and the
// best/worst price paper.js tracks for it. Run: node test/replay-tools.test.mjs
import assert from 'node:assert/strict';
import { capByBuyingPower, sizeForRisk, riskReward, jumpTarget, excursion, fmtR, balanceFor, RISK_PRESETS } from '../public/js/replay-tools.js';
import { PaperAccount } from '../public/js/paper.js';

let n = 0;
const test = (name, fn) => { fn(); n++; console.log(`  ok   ${name}`); };
const utc = (s) => Date.parse(`${s}Z`) / 1000;

test('presets are the FX-Replay-style set', () => assert.deepEqual(RISK_PRESETS, [0.5, 1, 1.5, 3, 5]));

test('sizeForRisk: units that lose riskPct% of the balance at the stop', () => {
  assert.equal(sizeForRisk({ balance: 10000, riskPct: 1, entry: 12107.854, stop: 12141.144 }), 3); // $100 / 33.29 ≈ 3.004
  assert.equal(sizeForRisk({ balance: 10000, riskPct: 1, entry: 100, stop: 99 }), 100);
  assert.equal(sizeForRisk({ balance: 10000, riskPct: 0.5, entry: 1.1, stop: 1.0995 }), 100000);
  assert.equal(sizeForRisk({ balance: 100000, riskPct: 1, entry: 20000, stop: 20003 }), 333);
  assert.equal(sizeForRisk({ balance: 1000, riskPct: 1, entry: 100, stop: 20 }), 0.125, 'fractional units under 10');
  // The stop on the other side of the entry sizes the same: only the distance matters.
  assert.equal(sizeForRisk({ balance: 10000, riskPct: 1, entry: 100, stop: 101 }), 100);
});

test('sizeForRisk: refuses what it cannot size', () => {
  for (const bad of [
    { balance: 10000, riskPct: 1, entry: 100, stop: 100 }, { balance: 0, riskPct: 1, entry: 100, stop: 99 },
    { balance: 10000, riskPct: 0, entry: 100, stop: 99 }, { balance: 10000, riskPct: 1, entry: NaN, stop: 99 },
    { balance: 10000, riskPct: 1, entry: 100, stop: '' }, { balance: 10000, riskPct: 1, entry: 100 },
  ]) assert.equal(sizeForRisk(bad), null, JSON.stringify(bad));
});

test('balanceFor: initial or current', () => {
  assert.equal(balanceFor('initial', { initial: 10000, equity: 9481 }), 10000);
  assert.equal(balanceFor('current', { initial: 10000, equity: 9481 }), 9481);
  assert.equal(balanceFor(undefined, { initial: 10000, equity: 9481 }), 10000);
});

test('riskReward: a sell, as in the video (3 units, entry 12107.854)', () => {
  const r = riskReward({ side: 'sell', entry: 12107.854, sl: 12141.144, tp: 12029.227, qty: 3 });
  assert.ok(Math.abs(r.loss - -99.87) < 0.01, r.loss);
  assert.ok(Math.abs(r.profit - 235.881) < 0.01, r.profit);
  assert.ok(Math.abs(r.rr - 2.362) < 0.01, r.rr);
});

test('riskReward: a buy, missing or wrong-side levels', () => {
  const buy = riskReward({ side: 'buy', entry: 100, sl: 98, tp: 106, qty: 10 });
  assert.deepEqual([buy.loss, buy.profit, buy.rr], [-20, 60, 3]);
  assert.deepEqual(riskReward({ side: 'buy', entry: 100, sl: null, tp: 106, qty: 10 }), { loss: null, profit: 60, rr: null });
  assert.equal(riskReward({ side: 'buy', entry: 100, sl: 102, tp: 106, qty: 10 }).loss, null, 'a stop above a long is not a stop');
  assert.equal(riskReward({ side: 'sell', entry: 100, sl: 102, tp: 104, qty: 1 }).profit, null, 'a target above a short is not a target');
  assert.deepEqual(riskReward({ side: 'buy', entry: 100, sl: 99, tp: 101, qty: 0 }), { loss: null, profit: null, rr: null });
});

test('jumpTarget: next hour, day and Monday week boundary (UTC)', () => {
  assert.equal(jumpTarget(utc('2023-03-15T11:25:00'), 'hour'), utc('2023-03-15T12:00:00'));
  assert.equal(jumpTarget(utc('2023-03-15T12:00:00'), 'hour'), utc('2023-03-15T13:00:00'), 'strictly after');
  assert.equal(jumpTarget(utc('2023-03-15T23:59:00'), 'day'), utc('2023-03-16T00:00:00'));
  assert.equal(jumpTarget(utc('2023-03-15T11:25:00'), 'week'), utc('2023-03-20T00:00:00'), 'Wed 15 Mar 2023 → Mon 20 Mar');
  assert.equal(jumpTarget(utc('2023-03-20T00:00:00'), 'week'), utc('2023-03-27T00:00:00'));
  assert.equal(new Date(jumpTarget(utc('2024-02-03T09:00:00'), 'week') * 1000).getUTCDay(), 1);
});

test('excursion: max TP price and max R of a closed trade', () => {
  const long = { side: 'long', entry: 100, sl: 98, hi: 105, lo: 99 };
  assert.deepEqual(excursion(long), { price: 105, r: 2.5 });
  const short = { side: 'short', entry: 100, sl: 102, hi: 101, lo: 96 };
  assert.deepEqual(excursion(short), { price: 96, r: 2 });
  assert.equal(excursion({ side: 'long', entry: 100, sl: null, hi: 105, lo: 99 }).r, null, 'no stop, no R');
  assert.deepEqual(excursion({ side: 'long', entry: 100, sl: 98 }), { price: null, r: null }, 'old trades have no hi/lo');
  assert.equal(excursion({ side: 'long', entry: 100, sl: 98, hi: 100, lo: 97 }).r, 0, 'never went in favour');
  assert.equal(fmtR(2.5), '2.5R');
  assert.equal(fmtR(2), '2R');
  assert.equal(fmtR(null), '—');
});

test('capByBuyingPower: a tight stop cannot ask for more than the account can open', () => {
  const base = { price: 100, equity: 10000, leverage: 1, exposureOther: 0, holding: 0 };
  assert.deepEqual(capByBuyingPower({ ...base, qty: 50 }), { qty: 50, capped: false });
  assert.deepEqual(capByBuyingPower({ ...base, qty: 500 }), { qty: 100, capped: true });
  assert.deepEqual(capByBuyingPower({ ...base, qty: 500, leverage: 5 }), { qty: 500, capped: false });
  assert.deepEqual(capByBuyingPower({ ...base, qty: 500, exposureOther: 4000 }), { qty: 60, capped: true });
  assert.deepEqual(capByBuyingPower({ ...base, qty: 500, holding: 40 }), { qty: 60, capped: true }, 'adding to a position counts what it already uses');
  assert.deepEqual(capByBuyingPower({ ...base, qty: 5, exposureOther: 10000 }), { qty: null, capped: true }, 'nothing left');
  assert.equal(capByBuyingPower({ ...base, price: 3, qty: 99999 }).qty, 3333, 'whole units when large');
  assert.equal(capByBuyingPower({ ...base, price: 40000, qty: 5 }).qty, 0.25, 'milli-units when small, rounded down');
  // The capped quantity is accepted by the paper account itself.
  const a = new PaperAccount({ balance: 10000 });
  const fit = capByBuyingPower({ qty: 99999, price: 1.145, equity: a.equity, leverage: 1 });
  assert.ok(a.placeOrder({ symbol: 'X', side: 'buy', type: 'market', qty: fit.qty }, { price: 1.145, time: 1 }).ok);
});

test('paper.js: a trade remembers the best price it reached while open', () => {
  const a = new PaperAccount({ balance: 10000 });
  a.placeOrder({ symbol: 'X', side: 'buy', type: 'market', qty: 10, sl: 98, tp: 110 }, { price: 100, time: 1 });
  a.bar('X', { open: 100, high: 103, low: 99.5, close: 102 }, 60);
  a.bar('X', { open: 102, high: 106, low: 101, close: 105 }, 120);
  const fills = a.bar('X', { open: 105, high: 105.5, low: 97, close: 98 }, 180); // stopped out at 98
  assert.equal(fills.at(-1).reason, 'Stop loss');
  const [trade] = a.trades;
  assert.equal(trade.hi, 106, 'highest price while it was open');
  assert.equal(trade.lo, 98, 'lowest is the stop: the candle that stopped it out is not counted in full');
  assert.deepEqual(excursion(trade), { price: 106, r: 3 });
});

test('paper.js: a candle that opens and closes a trade does not inflate its max', () => {
  const a = new PaperAccount({ balance: 10000 });
  a.placeOrder({ symbol: 'X', side: 'buy', type: 'limit', qty: 1, price: 99, sl: 98, tp: 120 }, { price: 100, time: 1 });
  a.bar('X', { open: 100, high: 130, low: 98.5, close: 128 }, 60); // fills at 99, then the candle rallies (TP 120 hit)
  const [trade] = a.trades;
  assert.ok(trade, 'closed in the same candle');
  assert.ok(trade.hi <= 120, `hi ${trade.hi} must not include the 130 after the exit`);
});

test('paper.js: tick() tracks too, and a partial close keeps the position\'s extremes', () => {
  const a = new PaperAccount({ balance: 10000 });
  a.placeOrder({ symbol: 'X', side: 'sell', type: 'market', qty: 4, sl: 105 }, { price: 100, time: 1 });
  a.tick('X', 97, 2);
  a.tick('X', 99, 3);
  a.placeOrder({ symbol: 'X', side: 'buy', type: 'market', qty: 4 }, { price: 99, time: 4 });
  const [trade] = a.trades;
  assert.equal(trade.lo, 97);
  assert.equal(trade.hi, 100);
  assert.deepEqual(excursion(trade), { price: 97, r: 0.6 });
});

console.log(`all passed (${n})`);
