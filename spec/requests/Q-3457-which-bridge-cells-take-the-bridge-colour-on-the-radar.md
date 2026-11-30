---
id: Q-3457
title: Which bridge cells take the bridge's frame radar colour on the radar, and from which sprite
status: answered
related: [S-0410, S-0211, S-0307]
answered-by: [S-0410]
---

## Need

S-0410 claim 9's second row colours "a cell that has a bridge that counts as a bridge here" with
image frame 0 of the bridge's sprite, and leaves open which cells count: either every cell with a
bridge-part overlay, or only a cell that carries a high bridge deck (Open questions, scenario R6
part F). Claim 17 (r24) now gives the stored colour's layout, so the radar can colour a bridge
cell, but not yet decide which cells are bridge cells.

A high-bridge overlay marks four cells as deck cells (S-0211 claim 15): one step against its
marking direction, its own cell, and one and two steps along it. Only its own cell holds the
overlay. The radar (render batch R28) colours that own cell with frame 0 of the overlay's sprite,
since it counts under either reading. For the three other marked cells it needs to know whether
they count, and if so whose sprite colours them (they hold no bridge overlay of their own, or hold
a different one). Cells of a low bridge hold bridge-part overlays but carry no high bridge deck,
so the two readings disagree there too.

## Questions

1. Does a cell that a high bridge marks as a deck cell, other than the overlay's own cell, take
   the bridge colour? If it does, from which sprite: the one of the high-bridge overlay that marked
   it, or the cell's own overlay, if it has one?
2. Does a cell of a low bridge (a bridge-part overlay with no high bridge deck) take the bridge
   colour, or does it proceed to claim 9's overlay rows like any other overlay?
3. When two high bridges mark the same cell, which one's sprite colours it (if question 1 says such
   cells count)?
4. Does the bridge row exchange green and blue for a bridge overlay at a position of table T1
   (the Open questions say this is not established)?

## Possible observation

S-0410 scenario R16 or R6 part F, with the named test bridge sprite storing distinct triples per
image frame: a high bridge on flat ground and a low bridge, each with its full set of cells; record
the radar pixel colour of each of the high bridge's four marked cells and of each low-bridge cell.

## Current workaround

A deck cell whose own overlay is a high-bridge overlay takes image frame 0 of that overlay's
sprite ((0, 0, 0) without a loaded sprite or without that frame). Every other cell, including the
other three cells a high bridge marks and every low-bridge cell, proceeds to claim 9's overlay
rows and then the tile colour. The seam is marked `design: render (Q-3457)` in
`crates/app/src/mapview/radar.rs`.
