# SPEC 01 — Long/short position drawing UX

> **Status:** Implemented
> **Depends on:** none (builds on the existing `long`/`short` drawings and the risk presets added in 1.2.0-beta.4)
> **Date:** 2026-12-30
> **Objective:** Make drawing a long or short position a one-click action whose entry, target and stop are shown, in this order, as non-overlapping labels measured in points, pips or ticks, and whose levels can never be invalid.

## Why this spec exists

Today a position is drawn with two clicks (entry, then target) and the stop appears on its own at the saved ATM ratio. The three labels (`Target`, `Long · R:R`, `Stop`) sit at fixed offsets from their levels, so on a small box they collide and read as noise (the `Stop … (+0.00%)` / `Target … (-0.00%)` screenshot, where the stop is above the target of a long). Nothing stops a handle drag from putting the stop on the wrong side, and the box shows no size or money at risk. Users must also read raw prices and percentages instead of the distance units traders think in.

## Scope

**In:**

- One-click creation: a single click places entry, stop and target; handles adjust them afterwards.
- Default stop distance of 0.25% of the entry price; target from the saved ATM ratio (`atmRatio`, default 1:1).
- Three label chips in one column just right of the box, always top to bottom in the order Entry → Target → Stop (whatever the price order of the levels), with a thin leader line from each chip to its level and automatic vertical spacing so they never overlap.
- Each chip shows the price and the distance from entry in the chosen unit; Target and Stop also show `$` reward / `$` risk when a size is known.
- Distance unit chosen automatically by instrument (pips for forex, points for everything else) with an override selector in the drawing bar: Auto / Points / Pips / Ticks / %.
- Invalid levels are prevented: dragging the stop or target past the entry is clamped to one tick from the entry on the correct side.
- A position loaded with invalid levels (saved before this spec) shows a warning chip and its "Paper order" button is disabled with an explanation.
- Works in replay sessions and in live paper trading (both go through `onPositionOrder` → `trading.place`).

**Out of scope (for future specs):**

- A "Place order" button on the box (the toolbar "Paper order" button stays, only made easier to see through the new states above).
- Auto-placing the order when the box is drawn.
- Turning the box into the live position after placing, and dragging it to modify working orders.
- ATR-based or structure-based default stops.
- Position sizing from the risk % presets inside the drawing (the box uses the ticket's current quantity).
- Real broker orders, and any change to how `paper.js` fills orders.

## Data model

One new persisted preference; drawings keep the same shape (`p1` entry, `p2` target, `p3` stop).

```js
// localStorage key, same pattern as 'wickline.atmRatio'
'wickline.posUnit' // 'auto' | 'pts' | 'pips' | 'ticks' | 'pct'   (default 'auto')

// Pure helpers in public/js/draw-tools.js (unit-tested, no DOM)
unitFor(symbol, precision)            // -> { id: 'pips'|'pts', size }  e.g. EURUSD -> pips 0.0001, USDJPY -> pips 0.01, US100 -> pts 1
toUnits(distance, unit, { symbol, precision, entry }) // price distance -> number in the unit
formatDistance(value, unitId)         // '7.0 pts', '12.4 pips', '7 ticks', '0.25%'
clampLevels(type, { entry, target, stop }, tick)      // -> levels with stop/target on the correct side, >= 1 tick away
defaultLevels(type, entry, ratio, pct = 0.25)         // -> { target, stop } for one-click creation
spreadChips(ys, minGap, top, bottom)  // -> y positions in the same order, at least minGap apart, inside the chart
```

Conventions:

- 1 tick = `1 / 10 ** precision` of the chart's `meta.precision`.
- 1 pip = 0.0001, or 0.01 when the quote currency is JPY.
- 1 point = 1.0 of price.
- `$` = price distance × quantity, using `trading.qtyFor(view)` (same convention as `paper.js`).

## Implementation plan

1. Add the pure helpers above to `public/js/draw-tools.js` and cover them in `test/draw-tools.test.mjs` (units for EURUSD, USDJPY, US100, XAUUSD; clamping on both sides; spacing with close and equal levels). The app is unchanged and runnable.
2. Make creation one-click in `public/js/drawings.js`: the first click commits the drawing using `defaultLevels`; remove the second pending step for `long` and `short`. Manual test: click once on a chart, see a box with a stop below and a target above (long).
3. Apply `clampLevels` when dragging `p2` or `p3` in `public/js/drawings.js`. Manual test: drag the stop above the entry of a long and see it stop one tick from the entry.
4. Replace the three labels in the `long`/`short` branch of the render code in `public/js/drawings.js` with a fixed Entry → Target → Stop column right of the box, laid out by a pure `layoutChipColumn` (using `spreadChips`) with leader lines to each level, each chip showing price and distance via `toUnits`/`formatDistance` (the entry chip shows the side and R:R). Manual test: draw a tiny box and see three readable, ordered, non-overlapping chips.
5. Add the unit selector to the drawing bar in `public/js/chart-view.js` (`wickline.posUnit`, applies to all positions, re-renders on change) and the strings in `public/js/lang/en.js` and `public/js/lang/es.js` (other languages fall back to English through the `OPTIONAL` pattern in `test/i18n.test.mjs`).
6. Show `$` reward and `$` risk on the Target and Stop chips through a new `positionInfo` hook that `public/js/app.js` provides (returns `{ qty }` from `trading.qtyFor`). Chips omit `$` when no quantity is known.
7. Flag invalid saved positions: a warning chip on the box and `onPositionOrder` refusing with a toast; the drawing-bar button shows disabled. Add the strings in both languages.
8. Extend `test/e2e-drawing.mjs` with the position checks listed in the acceptance criteria and run `npm test`, `npm run test:e2e:drawing`, `npm run test:e2e:session`.

## Acceptance criteria

- [ ] One click with the Long tool creates a drawing with entry at the click price, stop 0.25% below, and target at the saved ATM ratio above; Short is mirrored.
- [ ] Pressing Esc before the click cancels the tool and creates nothing.
- [ ] The chips read top to bottom in the order Entry, Target, Stop for both a long and a short, each joined by a leader line to its price level.
- [ ] With levels 0.5 points apart on a 27,500 chart, no two chips overlap and every chip is fully inside the chart.
- [ ] The Nasdaq example (entry 27,531.2, target 27,530.5) shows a distance in `pts` by default; EUR/USD shows `pips`; USD/JPY shows pips of 0.01.
- [ ] Changing the selector to Ticks, `%` or Pips updates every position on the chart immediately and the choice survives a reload.
- [ ] Dragging the stop of a long above its entry leaves it exactly one tick below the entry; the same for the target below the entry.
- [ ] A saved position with its stop on the wrong side shows the warning chip, and "Paper order" does nothing except show the explanation toast.
- [ ] With a quantity of 3 and a stop 33.29 away, the Stop chip shows a `$` risk of 99.87.
- [ ] The Paper order button places the same order as before (`orderForPosition`) in replay and in live paper trading.
- [ ] `npm test` passes except the 4 existing `verdict:` failures in `test/community.test.mjs`; `npm run test:e2e:drawing` and `npm run test:e2e:session` pass.

## Decisions

- **Yes:** one click to create, with a fixed 0.25% default stop. Predictable on every instrument and timeframe; the user adjusts by dragging.
- **No:** ATR-based default stop. Adapts better but needs indicator data on a drawing click; revisit if 0.25% proves wrong on 1m charts.
- **Yes:** labels as one fixed column of chips right of the box, always Entry → Target → Stop from top to bottom, with leader lines to the levels. This is the reading order the user asked for; the cost is that leader lines can cross on a long (target above entry).
- **No:** chips placed at their own levels (reads Target, Entry, Stop for a long). Closer to the prices, but not the requested order.
- **No:** labels inside the box or one summary chip. Unreadable when small, or detached from the price they describe.
- **Yes:** unit auto-detected, with a global override in the drawing bar. The override is global, not per drawing, so a chart never mixes units.
- **Yes:** clamp invalid levels while dragging instead of allowing them and warning. A long with the stop above the entry has no meaning.
- **Yes:** keep the toolbar "Paper order" button. The "Place order" button on the box was discussed and deferred to its own spec.
- **Yes:** both replay and live paper, since both already share `onPositionOrder`.

## Risks

| Risk | Mitigation |
| ---- | ---------- |
| Forex detection by symbol name misclassifies exotic symbols | `unitFor` falls back to points; the override selector fixes any case, and the test covers EURUSD, USDJPY, US100, XAUUSD |
| Removing the second click changes muscle memory and the e2e tests that draw with two clicks | Update `test/e2e-drawing.mjs` in step 8; the second point is still draggable through the target handle |
| Leader lines cross on a long, and chips sit away from their levels | Thin lines in each chip's colour; chips hug the box's vertical span |
| `$` is wrong for instruments with a contract multiplier | The convention matches `paper.js` (distance × quantity); a multiplier is out of scope and not shown as an error |

## What is **not** in this spec

- A "Place order" button on the box, or auto-placing on draw (another spec).
- The box becoming the live position and being draggable as an order (another spec).
- ATR or structure-based default stops.
- Sizing from the risk % presets inside the drawing.
- Real broker orders or any change to `paper.js`.
