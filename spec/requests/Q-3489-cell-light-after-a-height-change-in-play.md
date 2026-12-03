---
id: Q-3489
title: When a cell whose height level changes in play takes the new height term in its light
status: answered
related: [S-0104, S-0511, S-0010]
answered-by: [S-0104]
---

## Need

S-0104 claim 9 builds a cell's ground and raised light levels from its height level *z* (level
factor × *z*), at a full recompute and at an incremental update. A cell's height level can change
in play (S-0511 claims 6 and 19). S-0104 names when cells are recomputed or updated: when light
sources around them change, when the lighting is first built, at a detail-level change (claim 10),
at a lighting re-evaluation (claim 5) and at a trigger tint change (claim 17). It does not say
whether a height change in play is one of these events, or whether the cell keeps the height term
of its old level until one of the named events reaches it.

Render batch R31 (#530) now takes each cell's height level from the game's cells at every relight,
so a cell that rose or sank is lit by its new level at the next relight. Between the height change
and that relight it keeps the light of its old level.

## Questions

1. Does a change of a cell's height level in play (S-0511) recompute or update that cell's light
   at once, on the tick of the change? If so, a full recompute (claim 9, with claim 10's dominator
   rule) or an incremental update?
2. If not, does the cell keep the height term of its old level until the next event of claims 5,
   9, 10 or 17 that reaches it? Does an incremental update then use the new level, or the level
   stored at the cell's last full recompute?
3. Do the neighbouring cells whose slope or ramp changes with it (S-0511) follow the same rule?

## Possible observation

Under a single light source on flat ground, raise one cell by a terrain change of S-0511 with no
effect in force and no light source change. Record an infantry row on that cell (S-0104 claim 15)
on the tick before the change, the tick of the change, the next tick, and the tick after the next
lighting re-evaluation.

## Current workaround

The cell keeps its old light until the next relight the view makes (a lighting re-evaluation, a
light-source change, a detail change or an owed relight). At that relight every cell whose level
differs from the level it was lit with is updated incrementally with its new level. The seam is
marked `design: render (#530)` in `crates/app/src/mapview/build.rs` (`Painter::update_lights`).
