// Pure helpers for replay-mode trading (no DOM, unit-tested in test/replay-tools.test.mjs):
// risk-based position sizing, risk/reward of a ticket, "skip to" targets and the best price a
// trade reached (max take profit / max R) for the closed-positions table.

export const RISK_PRESETS = [0.5, 1, 1.5, 3, 5];
/** Candles per second offered by the replay bar. */
export const SPEEDS = [0.5, 1, 2, 3, 5, 10, 20, 50];
/** Where "Skip to" can jump (UTC boundaries). */
export const JUMPS = ['hour', 'day', 'week'];

const finite = (v) => typeof v === 'number' && Number.isFinite(v);

/** Units to trade so that hitting the stop loses riskPct % of the balance. null if it can't be sized. */
export function sizeForRisk({ balance, riskPct, entry, stop }) {
  // An empty field is not a price: Number('') is 0, which would size against a stop at zero.
  const [b, r, e, st] = [balance, riskPct, entry, stop].map((v) => (v === '' || v == null ? NaN : Number(v)));
  const dist = Math.abs(e - st);
  if (![b, r, e, st].every(finite) || !(b > 0) || !(r > 0) || !(e > 0) || !(st > 0) || !(dist > 0)) return null;
  const q = (b * (r / 100)) / dist;
  // The tiny factor absorbs float noise (1.1 − 1.0995 is 0.0005000000000000338) so whole units aren't lost.
  return q >= 10 ? Math.floor(q * (1 + 1e-9)) : Number(q.toPrecision(3));
}

/**
 * What the ticket risks and aims for: loss (negative) and profit (positive) in account currency,
 * and the reward:risk ratio. Fields are null while the stop or target is missing or on the wrong side.
 */
export function riskReward({ side, entry, sl, tp, qty }) {
  const dir = side === 'buy' ? 1 : -1;
  const q = Number(qty);
  const e = Number(entry);
  const at = (price) => (finite(Number(price)) && Number(price) > 0 && finite(e) && q > 0 ? (Number(price) - e) * q * dir : null);
  let loss = at(sl);
  let profit = at(tp);
  if (loss != null && loss > 0) loss = null; // a stop on the profit side isn't a stop
  if (profit != null && profit < 0) profit = null;
  return { loss, profit, rr: loss && profit ? profit / -loss : null };
}

/** The next hour, day or week boundary (UTC, weeks start Monday 00:00) strictly after `clock`. */
export function jumpTarget(clock, unit) {
  const step = unit === 'week' ? 604800 : unit === 'day' ? 86400 : 3600;
  if (unit !== 'week') return (Math.floor(clock / step) + 1) * step;
  // 1970-01-01 was a Thursday: shift so that weeks begin on Monday.
  const monday = 4 * 86400;
  return (Math.floor((clock - monday) / step) + 1) * step + monday;
}

/**
 * The best price a closed trade reached while open, and what that was in R (multiples of the
 * initial risk). Needs `hi`/`lo` (tracked by paper.js) and the initial stop for R.
 */
export function excursion(trade) {
  const long = trade.side === 'long';
  const best = long ? trade.hi : trade.lo;
  if (!finite(best)) return { price: null, r: null };
  const risk = finite(trade.sl) ? Math.abs(trade.entry - trade.sl) : 0;
  const move = (best - trade.entry) * (long ? 1 : -1);
  return { price: best, r: risk > 0 ? Math.max(0, move) / risk : null };
}

/** "1.5R", "2R", "—". */
export const fmtR = (r) => (r == null || !finite(r) ? '—' : `${Number(r.toFixed(2))}R`);

/** Position-sizing basis: the starting balance or the current equity. */
export function balanceFor(basis, { initial, equity }) {
  return basis === 'current' ? equity : initial;
}

/**
 * Keeps a sized trade within what the account can open (equity × leverage, minus what other
 * positions and the same-side position already use). A stop close to the entry would otherwise
 * ask for more than the account holds and the order would be rejected.
 */
export function capByBuyingPower({ qty, price, equity, leverage, exposureOther = 0, holding = 0 }) {
  if (!(qty > 0) || !(price > 0)) return { qty, capped: false };
  const room = Math.max(0, equity) * leverage - exposureOther - Math.abs(holding) * price;
  const max = room > 0 ? room / price : 0;
  if (qty <= max) return { qty, capped: false };
  const q = max >= 10 ? Math.floor(max) : Math.floor(max * 1000) / 1000;
  return { qty: q > 0 ? q : null, capped: true };
}
