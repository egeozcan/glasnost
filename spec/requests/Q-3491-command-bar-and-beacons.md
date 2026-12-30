---
id: Q-3491
title: Command bar configuration, button gestures and map beacons
status: open
related: [S-0005, S-0102, S-0213, S-0214, S-0410, S-0411]
answered-by: []
---

## Need

S-0005 claim 16a covers when the interface layout is read. S-0213 claim
16h covers the route button turning off. S-0214 covers group keys and
cancelling beacon placement. The client also needs to interpret button
lists, handle mouse gestures on those buttons and show the placed markers.

## Questions

1. Which lists apply to each game type, and which actions can appear?
   What appears for absent, empty, unrecognised or repeated entries?
2. Which mouse buttons and modifiers assign, recall, add or centre a group?
   Does clicking a group with no members assign the selection?
3. Does a click latch the planning button until a second click? How does
   the button interact with pressing and releasing the route key?
4. Which cells can receive a beacon, who sees it on the map and radar,
   how many can be active, and what replaces, removes or expires one?

## Possible observation

Start skirmishes with edited command lists and repeat with two allied
players and a third opposing player. Compare an assigned and an empty
group with each button and modifier. Alternate the planning button and
key while a route is pending. Place a marker, wait, then place another
elsewhere. Compare the three players' views and radar displays.

## Current workaround

Glasnost uses its own control layout and gestures. It keeps the first
occurrence of each supported action, offers a fallback for an unusable
list, maps the group keys' modifiers to clicks, and lets the player
toggle planning. A local marker on the map and radar is independent of
simulation orders and network messages. No original multiplayer beacon
visibility rule is assumed.
