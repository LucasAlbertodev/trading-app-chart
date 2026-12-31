# SPEC 02 — Position box readability and grabbing

> **Status:** Implemented
> **Depends on:** SPEC 01 (long/short one-click creation, chip column, level clamping). This spec replaces SPEC 01's default stop size and the chip column's vertical placement.
> **Date:** 2026-12-30
> **Objective:** Make a one-click long/short box always fit the visible chart, keep its Entry, Target and Stop chips next to the entry line, and let each handle be grabbed and dragged without making the position invalid.

## Why this spec exists

Testing the 1.2.0-beta.5 build on a live 1m US100 chart showed three problems that SPEC 01 did not cover:

1. **The default box can be far too big or too small.** A stop of 0.25% of the entry is 69 pts on US100, and with a 1:3 ratio the target is 206 pts away, off the top of the pane. On a daily chart the same 0.25% is about 5 px tall.
2. **The chips drift away from their levels.** The chip column is laid over the vertical span of the three levels, so with a far-off target the Entry chip is pinned at the top of the pane and the Target chip sits on the entry line, which reads as if it were mislabeled.
3. **Handles overlap and the wrong one is grabbed.** On a 5 px box the entry and stop handles are 5 px apart and the first one in range (the entry) wins, so trying to move the stop moves the entry. The entry can also be dragged past the stop or target, which SPEC 01 only prevented for the stop and target handles.

## Scope

**In:**

- A default stop distance for one-click creation that is the 0.25% of SPEC 01, kept between a minimum and a maximum measured in screen pixels, so the whole box (target distance plus stop distance) is never taller than half the pane and the stop is never closer than about 14 px to the entry.
- The Entry, Target and Stop chips stay in that order top to bottom, stacked as one column centered on the entry line (kept inside the pane), instead of spanning the three levels.
- Leader lines from each chip to its level are bolder (1.5 px, dashed, near-opaque), and a level that is off-screen gets its line drawn up to the pane edge.
- Grabbing a handle picks the handle closest to the pointer. When two handles are within 6 px of the pointer, the stop or target is preferred over the entry.
- Dragging the entry handle stops one tick before it would cross the stop or the target.
- Works in replay and live paper, as SPEC 01 does.

**Out of scope (for future specs):**

- ATR-based default stop sizes, or a user setting for the default stop (rejected for now, see decisions).
- A different chip layout, such as chips at their own levels or one summary chip.
- Changing positions already saved: they keep their levels and are only affected by the new chip placement and grabbing.
- A "Place order" button on the box, or auto-placing orders.
- Any change to `paper.js`.

## Data model

No new persisted data. New pure helpers in `public/js/draw-tools.js`:

```js
// Distance (in price) between the entry and the stop of a new one-click position.
// pxPerPrice: screen pixels per 1.0 of price on the chart; paneHeightPx: height of the price pane.
// Falls back to pct% of the entry when either is not known.
defaultStopDistance({ entry, ratio, pct = 0.25, pxPerPrice, paneHeightPx, minPx = 14, maxFrac = 0.5 })
//   stopPx = clamp(pct% of entry * pxPerPrice, minPx, maxFrac * paneHeightPx / (1 + ratio))
//   returns stopPx / pxPerPrice

// The handle a press at (x, y) grabs: [['p1', hx, hy], ...] → 'p1' | 'p2' | 'p3' | null
pickHandle(handles, x, y, radius = 8, preferWithin = 6)

// Keeps the entry one tick inside the stop and the target.
clampEntry(type, { entry, target, stop }, tick) // → entry

// Vertical positions of the Entry, Target, Stop chips: one column centered on anchorY,
// `gap` apart, inside [top, bottom]. Replaces the use of levelYs in layoutChipColumn.
layoutChipColumn({ boxRight, chartWidth, widths, anchorY, gap, top, bottom, pad })
```

Conventions: the default stop uses the same 0.25% as SPEC 01 whenever it already falls between the pixel bounds. One tick is `1 / 10 ** precision`, as in SPEC 01.

## Implementation plan

1. Add `defaultStopDistance`, `pickHandle`, `clampEntry` and the anchored `layoutChipColumn` to `public/js/draw-tools.js`, with unit tests in `test/draw-tools.test.mjs` (stop kept between the pixel bounds for a small and a large box, 0.25% kept when it fits, fallback with no pixel data, closest handle, stop preferred over entry when overlapping, entry clamped on both sides for long and short, column centered and clamped at the pane edges).
2. In `public/js/drawings.js`, use `defaultStopDistance` in the one-click creation, with `pxPerPrice` and the pane height taken from the series coordinates. Manual test: a 1m and a daily chart.
3. In `drawings.js`, make `beginDrag` use `pickHandle`.
4. In `drawings.js`, clamp the `p1` drag of a long/short with `clampEntry`.
5. In the render code of `drawings.js`, anchor the chip column at the entry line, draw the bolder leader lines, and extend a line to the pane edge when its level is off-screen.
6. Extend `test/e2e-drawing.mjs` (box fits the pane at a high ratio, stop grabbed on a thin box, entry clamped) and run `npm test`, `npm run test:e2e:drawing` and `npm run test:e2e:session`.

## Acceptance criteria

- [ ] With the ATM ratio at 1:3 on a chart where 0.25% of the entry is more than a sixth of the pane height, one click creates a position whose target and stop are both inside the pane (box height at most half the pane height).
- [ ] On a chart where 0.25% of the entry is under 14 px, a new position's stop is 14 px from the entry (within 1 px).
- [ ] On a chart where 0.25% falls between the bounds, a new position's stop is exactly 0.25% of the entry, as in SPEC 01.
- [ ] The three chips read Entry, Target, Stop top to bottom and do not overlap; the Entry chip's vertical center is within 30 px of the entry line when the pane has room, and every chip is inside the pane.
- [ ] When the target is off-screen, its leader line reaches the pane edge and the Target chip is still next to the entry, not at the top of the pane.
- [ ] With the entry and stop handles 5 px apart, pressing on the stop handle and dragging moves the stop, not the entry.
- [ ] With a handle pressed that is closest to the pointer, that handle is the one dragged (target, stop and entry each).
- [ ] Dragging a long's entry below its stop leaves it one tick above the stop; dragging it above its target leaves it one tick below the target. A short is mirrored.
- [ ] A position saved before this change keeps its levels and still shows its chips and warning chip correctly.
- [ ] `npm test` passes except the existing `verdict:` failures in `test/community.test.mjs`, and the drawing and session e2e suites pass.

## Decisions taken and discarded

- **Chips: column anchored at the entry (taken).** It keeps the Entry, Target, Stop order that was asked for and keeps the chips next to the line the user is looking at. Discarded: chips at their own levels (loses the requested order), and one summary chip (numbers less scannable).
- **Default size: capped to the pane, with a pixel floor (taken).** The cap fixes the 1m case. The 14 px floor is an addition that follows from the third problem: a box that thin cannot have separable handles whatever the grab rule is. Discarded: an ATR-based stop (needs history and a new setting), and a user setting for the default stop (the first click would still look wrong).
- **Grabbing: closest handle, stop or target preferred over the entry (taken).** Moving the whole box is already done by dragging its body, so favoring the stop and target costs nothing.
- **Entry clamp (taken).** Dragging the entry can no longer create the invalid position that the warning chip of SPEC 01 only reports after the fact.
- **SPEC 01 is not edited.** It stays as the record of what was built; this spec states which of its rules it replaces.

## Identified risks

| Risk | Mitigation |
| ---- | ---------- |
| The pane height or price scale is not known when the click happens (chart still loading), so there is no pixel data | `defaultStopDistance` falls back to the plain 0.25% |
| Anchoring the column at the entry covers candles around the entry line | The same trade-off as before; the chips are small and the column is short |
| Preferring the stop or target over the entry makes the entry handle harder to grab on a thin box | The entry can still be moved by dragging the box body, and the 14 px floor keeps new boxes from being that thin |
| A position drawn on one screen size looks different on another | The box is stored in prices, so only the first click depends on pixels; later resizes do not change it |
