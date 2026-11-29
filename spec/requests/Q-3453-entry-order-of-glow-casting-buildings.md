---
id: Q-3453
title: Entry order of glow-casting buildings that enter play together or before a load
status: answered
related: [S-0110]
answered-by: [S-0110]
---

## Need

S-0110 claim 11 (r21) says several light-glow images act in the order
their objects entered play, earliest first. The client has to know that
order for every glow-casting building it shows. The simulation state the
client reads gives no entry order for buildings: a building's object can
exist well before it is placed, so the order objects were made in is not
the order they entered play. The client can see the order across ticks
by watching each tick, but not:

- among buildings that enter play in the same logic step;
- among buildings already in play at the game start (the map's own
  buildings and the starting buildings);
- among buildings in play in a loaded game, or when a client rejoins a
  game that is already running.

Where the gap is: the light-glow list the app builds for the light-alpha
pass (`crates/app/src/mapview/glow.rs`).

## Questions

1. When two or more glow-casting buildings enter play in the same logic
   step, in which order do their glows act?
2. For the buildings in play when a skirmish starts (map buildings and
   starting buildings), in which order do their glows act?
3. Does a saved and loaded game keep the order the glows acted in before
   the save? If not, what order do they act in after the load?
4. Does a building that changes owner (captured), or is restored, keep
   its place in the order, or does it count as entering play again?

## Possible observation

Two glow-casting buildings with overlapping glows whose values differ,
placed by the map, then two placed in the same step (for example by two
houses), then a save and load: in each case, compare the light over the
overlap with the two possible orders.

## Current workaround

The client records the order in which it sees buildings enter play, tick
by tick. Within one tick, at the game start and after a load or rejoin
it uses the order of the objects' identifiers. This is marked
`design: render (Q-3453)` in the code. A capture or restoration that
leaves the object, type and cell unchanged keeps the building's place.
