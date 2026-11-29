---
id: Q-3445
title: Where, with which image frame and when a building's light-glow image acts on the battlefield
status: answered
related: [S-0110, S-0104, S-0007, S-0108]
answered-by: [S-0110]
---

## Need

S-0110 claim 6 gives how a light-glow image changes the light-alpha values: each pixel *g* of the
rectangle of the glow image's image frame turns *a* into min(255, ⌊*a*·*g* / 127⌋), after every
cover of the drawn frame. S-0007 claim 23 says a building whose type has a translucent sprite shows
it as its light-glow image, and leaves "where the glow is placed and how it writes the values" to
S-0104 and S-0110. S-0104 (Terms, claim 15) and S-0110 (claim 6, SH4) do not say where the image
is placed or which of its image frames acts. Issue #476 asks our live battlefield to apply a
glow-casting building's light-glow image; the client's light-alpha pass (`mapview::cover`) can take
glows, but it cannot place one without these facts, and we do not guess them.

## Questions

1. **Place.** For a building on the map whose type has a translucent sprite, where on the screen
   does the rectangle of the acting image frame lie? For example: placed like the building's own
   body sprite (the canvas centred on the same draw point, the frame at its place on the canvas),
   or at another point (the foundation's centre, the reference point, with some offset)? Does the
   cell's height level lift it as it lifts the body?
2. **Image frame.** Which image frame of the translucent sprite acts in a drawn frame: always the
   first, the same frame index as the body (so it follows damage states and the building's own
   animation), or does it play on its own clock? What happens when the sprite has fewer frames than
   the body?
3. **When it acts.** Does the glow act in every drawn frame from the building's placement to its
   removal, or does it depend on the building's state: under construction (build-up) or being sold,
   unpowered, damaged, cloaked or otherwise not drawn, under the local player's shroud, or outside
   the battlefield view while its rectangle reaches into it?
4. **Several glows.** S-0110's Open questions leave the order among several glows open (creation
   order is a low-confidence hypothesis there). The results differ only where the 255 cap or the
   floors make them differ, but a live battlefield with several lamps needs one order: which is it?
5. **Other kinds (optional).** S-0007 claim 23 and S-0306 claim 33 say an animation and a
   projectile show their translucent sprite as a glow too. If the answers to questions 1 to 3 hold
   for them in the same way (with their own draw point and frame), saying so would let the client
   place those glows as well.

## Possible observation

S-0110 scenario SH4's setup: one stock glow-casting building whose light-glow image is replaced by
a named test file with a known rectangle of distinct values, over explored ground with *v* = 127.
Capture the ground's shade rows under it to find the rectangle's screen position relative to the
building's body (question 1). Give the test file several image frames with different values and
damage the building, or let it run a body animation, to see which frame acts (question 2). Repeat
while it is built up, sold, unpowered and outside the view (question 3). For question 4, two test
glow buildings whose rectangles overlap, with values near the 255 cap, built in both orders.

## Current workaround

The client's light-alpha pass takes a list of glows and applies them after every cover, in the
order given (S-0110 claim 6), also in the strips a pan uncovers, and a changed or removed glow
never leaves its old values kept (`mapview::cover::alpha_of` and `alpha_moved`). The live game
passes an empty list: no building's light-glow image acts yet (`design: render (#476, Q-3445)`),
so the battlefield looks as it did before #476.
