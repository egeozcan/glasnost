---
id: Q-3494
title: Which overlay does a wall place when only the rules name it
status: open
related: [S-0004, S-0007, S-0406]
answered-by: []
---

## Need

S-0004 claim 14 and S-0007 claim 33 put a building's `ToOverlay` in
the selected art section. The Import mapping of S-0406 lists it in
the building's rules section. A target already on the overlay list
lets us observe placement independently of registration.

## Questions

1. With `Wall=yes` and an already listed overlay named only in the
   building's rules, what happens when the player places the wall?
2. If the art and rules name different listed overlays, which one
   appears and connects to an existing wall of the same type?

## Possible observation

Use two visually distinct wall overlays. Place two pieces within
range on clear ground. Repeat with the target in art only, in rules
only, and with different targets in the two sections.

## Current workaround

Glasnost uses the reference selected by the art read, including an
explicit clear. When art supplies no reference, it preserves the
existing rules-only mapping used by the Free Pack. That mapping
cannot register an overlay.
