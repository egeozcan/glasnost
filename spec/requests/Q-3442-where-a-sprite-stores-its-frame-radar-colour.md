---
id: Q-3442
title: Where a sprite stores each image frame's radar colour, and in which channel order
status: answered
related: [S-0410]
answered-by: [S-0410]
---

## Need

S-0410 claim 9 colours a cell's radar points from the *frame radar colour* (Terms) of a sprite in
three of its rows: a bridge cell (image frame 0 of the bridge's sprite), a resource cell (the
cell's own image frame) and a cell with any other overlay (the image frame and channel order of
table T1). Terms says this colour is stored with each image frame of the sprite and adds: "No spec
of the project owns this stored field yet; it belongs to the sprite file's format."

Our sprite reader (`crates/fmt/src/shp.rs`) keeps a 32-bit field of each image frame's header
raw and unread. Without its layout the radar cannot take a sprite's colour, so those cells still
show their tile colour (GitHub issue 477, render batch R25).

## Questions

1. Which bytes of an image frame's entry in the sprite file hold its radar colour?
2. In which order are the red, green and blue channels stored, and what does any remaining byte
   of the field mean (is it ignored by the radar)?
3. Is the stored triple used as it is (8 bits per channel), with no palette lookup, for every
   kind of sprite (overlays, resources, bridges)?
4. An image frame with no pixel data (an empty frame): does it still carry a colour that the
   radar uses?

## Possible observation

S-0410 scenario R6 parts A and F, with a named test sprite whose image frames store invented,
distinct values in the field, one byte value per channel. Record the colour of a cell's radar
pixel for an overlay, a resource and a bridge cell drawn from that sprite.

## Current workaround

The radar takes claim 9's rows that need no stored colour: a terrain object's pale yellow, an
overlay at list position 239 counting as absent, a resource type without a loaded sprite giving
the grey-yellow, any other overlay type without a loaded sprite giving (0, 0, 0), and the tile
colour. A cell whose row would take a sprite's frame radar colour keeps its tile colour, as before
this batch. That seam is marked `design: render (Q-3442)`.
