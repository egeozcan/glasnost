---
id: Q-3492
title: Which cells offer a move to a building that packs up
status: open
related: [S-0209, S-0213, S-0214, S-0415]
answered-by: []
---

## Need

S-0213 scenario O15 specifies a construction yard moving to open ground.
S-0214 row GC9 also asks for the building's entry outcome. S-0209 leaves
that outcome open for a building acting as the mover. This affects the
cursor and whether the click reaches the guard-spot search at all.

## Questions

1. With redeployment enabled, which terrain, occupants and bridge decks
   give a selected construction yard move, no-move or no action?
2. Does changing only the vehicle it packs into change those offers?
   Compare vehicles with different movement zones and crushing abilities.
3. Do the same rules hold for another packing building whose vehicle
   does not gather resources?

## Possible observation

Repeat O15 with a clear cell, rough ground, water, a wall, an intact
bridge and a cell occupied by a friendly unit. Use a cell click, avoiding
an object pick. Record the cursor, issued orders, destination and whether
the building packs. Repeat with force-select and with redeployment off.

## Current workaround

Glasnost uses the vehicle's terrain restrictions in the building's
occupancy check for the cursor. The resource-gatherer exception of GC9
and the destination search of S-0213 claim 20 remain separate.
