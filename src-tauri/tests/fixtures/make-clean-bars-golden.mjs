// Series with bad prints, cleaned by the Node code (lib/clean-bars.mjs): the Rust port must clean them the same way.
// Run: node src-tauri/tests/fixtures/make-clean-bars-golden.mjs
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanSpikes } from '../../../lib/clean-bars.mjs';

let seed = 77;
const rnd = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
const series = (n, start, vol, spikes) => {
  let p = start;
  const bars = Array.from({ length: n }, (_, i) => {
    const o = p, c = +(p * (1 + (rnd() - 0.5) * vol)).toFixed(2);
    p = c;
    return { time: 1700000000 + i * 300, open: o, high: +(Math.max(o, c) * (1 + rnd() * vol / 2)).toFixed(2), low: +(Math.min(o, c) * (1 - rnd() * vol / 2)).toFixed(2), close: c, volume: 100 + i };
  });
  for (const [i, field, mult] of spikes) bars[i][field] = +(bars[i][field] * mult).toFixed(2);
  return bars;
};
const cases = [
  series(30, 610, 0.002, [[10, 'low', 0.2]]),
  series(80, 610, 0.004, [[5, 'high', 3], [40, 'low', 0.3], [41, 'open', 1.5], [60, 'close', 0.5], [78, 'low', 0.1]]),
  series(200, 21000, 0.001, [[0, 'low', 0.5], [100, 'high', 1.2], [199, 'high', 2]]),
  series(10, 100, 0.01, []),
  series(12, 100, 0.01, [[6, 'high', 2]]),
  series(60, 3.5, 0.02, [[20, 'low', 0.1], [21, 'low', 0.1], [22, 'high', 5]]),
].map((bars) => ({ bars, cleaned: cleanSpikes(bars) }));
const here = path.dirname(fileURLToPath(import.meta.url));
writeFileSync(path.join(here, 'clean-bars-golden.json'), JSON.stringify(cases));
console.log(cases.map((c) => c.bars.filter((b, i) => JSON.stringify(b) !== JSON.stringify(c.cleaned[i])).length).join(' '), 'bars changed per series');
