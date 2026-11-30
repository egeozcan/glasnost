---
id: S-0410
title: Radar and minimap (when radar is available, what the radar map shows and how it is coloured)
topic: ui
revision: 30
sources-class: [decomp, design]
status: approved
approved-by: Claude (delegated by project lead)
approved-on: 2026-11-30
measurements: []
requests: [Q-0110, Q-0112, Q-0277, Q-0331, Q-0417, Q-0480, Q-3441, Q-3442, Q-3457]
supersedes: []
---

# S-0410: Radar and minimap (when radar is available, what the radar map shows and how it is coloured)

## Summary

When a house has radar, and what the radar map in the sidebar shows while it does: which cells and
objects appear, in which colours, how cells map to the panel, and which object wins when several
share a point, plus the cursor offers over the radar image. The picture only reads what
other specs own (explored state, positions, colours); cursor offers do not change those rules.
Skirmish only; network games and campaigns are out of scope.

## Terms

Shared terms used here are defined in the glossary: *house*, *local player*, *cell*,
*legal cell*, *usable cell*, *local area*, *building*, *type*, *field*, *tick*, *drawn frame*,
*sidebar*, *house colour*, *disguise*, *veterancy ability*, *quirk switch*, *measurement setup*,
*recorder*, *scripted input*, *override section*, *being erased*, *alliance*, *turn* (second sense), *low power*, *importer warning*, *departure*,
*bystander computer player*, *type kind*, *infantry*, *vehicle*, *aircraft*, *sprite*, *image frame*, *selling* (the behaviour, glossary *behaviour* and *sale*). *Explored*, *gap field*, *spy
satellite*, *discovered by H* and *player house* are S-0409's (Terms). The point test for shroud
is S-0110's (claim 8), with its *candidate cells* (the one or two cells that decide whether a point is
shrouded) and its number of whole height levels of the point, written *z* here (S-0110 calls it *u*,
and in this spec *u* is a radar point column, claim 4, and *h* is an image height). A *gap field* is *hostile* to a
house as S-0409 defines (Terms); a gap field that is not hostile to *H* is a *friendly* gap field of *H*
(it is *H*'s own or its ally's, or any field once *H* has been defeated, S-0409 claim 11). In addition:

- **Radar object.** An object of one of the four type kinds infantry, vehicle, aircraft and building.
  Only radar objects are ever listed on the radar map (claim 7). Terrain objects, overlays, smudges,
  animations and projectiles never are, whatever their flags or owner. Wherever claims 6 to 10 say
  "object", they mean a radar object.
- **Frame radar colour.** The 8-bit triple (channel values 0 to 255) that a sprite stores with each of its
  image frames as that image frame's colour on the radar map. It is stored data, not computed from the
  image frame's picture and not looked up in a palette. An image frame that the sprite does not have, or a type
  with no loaded sprite, has the frame radar colour (0, 0, 0). Claim 17 says where the sprite file
  stores it.
- **Radar building.** A building whose type has the radar flag (Import mapping).
- **Radar outage.** A per-house countdown in ticks during which the house has no radar.
  S-0513 claim 15 owns which houses receive a weather storm's outage, its duration and the
  original's local-player-defeat exception. A radar-outage trigger action can also start one.
- **Free radar.** A map flag that gives every house radar (Import mapping).
- **Electromagnetic lock.** An object under the electromagnetic pulse effect of S-0203 (Terms) has
  a running lock countdown. The combat and superweapon specs own how it starts and ends. It is a
  different state from *being erased* (glossary), which claim 1 also tests.
- **Switched on.** The state of a building's power switch, as S-0405 defines it (Terms). It is not the in-operation
  test of S-0405 (claim 8): a building in build-up that is switched on counts.
- **Stored position.** For an object that is not a building, its position (S-0204); for a building,
  the centre of the top-left cell of its foundation (S-0409, Terms), not the centre of the whole
  foundation. Claim 8 and F4 place objects by it.
- **Listed, arrival.** An object is *listed* at a radar pixel (F4) when it passes the tests of its
  case in claim 7 (the common tests and the owned or not-owned tests; not the draw-time tests) at the
  start of its turn (S-0203, glossary *turn*, second sense). Its *arrival* at that pixel is the moment
  of the turn at the start of which it became listed there: it was not listed at the end of its
  previous turn, or was listed at another pixel then. Arrivals are totally ordered: by tick, and
  within one tick by the order in which the objects' turns run (S-0203). An object that stays listed
  at one pixel keeps its arrival; one that stops being listed or moves to another pixel loses it, and
  gets a new arrival when it is listed there. An object that is listed but fails a draw-time test of
  claim 7 keeps its arrival. A building is listed at every pixel of its set (claim 8), with its own
  arrival at each of them. Claim 8 orders the objects at one pixel by arrival.
- **Shown.** An object is *shown* at a radar pixel when it is listed there and passes the draw-time
  tests of claim 7 at that pixel.
- **First tile radar colour, second tile radar colour.** The two 8-bit triples (channel values
  0 to 255) stored for a tile cell, named by S-0010 (claim 20, Terms there). Only the first
  supplies the tile's colour here; the second has no effect. Neither is a *radar colour* in the
  sense below, which is the colour of a map pixel at display precision.
- **Radar colour.** The colour of a radar map pixel, held at the channel precision of the display
  surface after S-0103's 16-bit step (claim 9 there): 5 bits red, 6 bits green and 5 bits blue when
  the display surface has 5, 6 and 5 bits per channel, and 5 bits each when it has 5 bits in every
  channel (the bits per channel are the display surface's, not a setting of this spec). A *channel value* of a radar colour is one such channel, 0 to 2^*k* − 1 for *k* bits.
  Every colour constant and every house or object colour in this spec is given as an *8-bit
  triple*: channel values 0 to 255. An 8-bit triple becomes a radar colour by dropping the low bits
  of each channel: *c*₈ becomes ⌊*c*₈ / 2^(8 − *k*)⌋. (So (170, 170, 130) is the radar colour with
  red ⌊170 / 8⌋ = 21 at 5 bits.)
- **Radar map.** The picture in the sidebar's radar panel, 140 × 108 pixels. Its pixels outside the
  radar image (claim 5) are not drawn by the radar: they keep what the panel shows there (the
  sidebar spec owns it).
- **Radar point.** One position of the radar map's own grid, before scaling (claim 4). A cell covers two
  radar points side by side.
- **Radar image, radar pixel.** The radar point grid scaled into the radar map (claim 5); a *radar
  pixel* (*p*, *q*) is a pixel of that image, counted from its top-left pixel.
- **Terrain picture, point colour.** The *point colour* of a radar point is the 8-bit triple that
  claim 9 gives it; a radar point that no usable cell covers has the point colour (0, 0, 0)
  (low confidence: nothing paints it); the *terrain picture* is the radar image made from the point colours by the
  area-weighted mean of Formulas F6, converted to radar colours as *radar colour* says.
- **Theater brightness.** A per-theater number *f* that scales the tile colours of claim 9. An
  engine constant (Constants).
- **Cell shown at a pixel.** The one cell that a radar pixel stands for in the shroud, gap and
  object tests (claim 6, Formulas F3).
- **Radar-invisible, insignificant, invisible, radar-visible.** Type flags (Import mapping), read
  from the types of the four radar-object kinds.
- **Radar recheck.** The re-evaluation of a house's radar against claim 1 (claim 2).
- **Flash frame time, combat flash time.** Two game-wide rules values in ticks (Import mapping).
- **Radar flash countdown.** A per-object countdown in ticks. Claim 16 says what starts it and how
  it runs down, claim 10 what it changes on the radar map.

- **Radar cursor target.** The listed object picked at the pointer's radar pixel, or the cell
  obtained from F3 when no object is listed there (claim 12). This is an input target, not
  necessarily the object whose colour the pixel shows.
- **Miniature cursor.** A dedicated image-frame range in the same imported cursor sprite as
  the battlefield cursor (S-0214 claims 21 and 22). It is not a scaled copy of a full-size frame.
  Frame numbers are counted from 0. *Action*, *representative* and *cursor hot spot* are
  S-0214's terms. *Route mode* is S-0213's term.

## Behaviour

1. **Radar availability.** House *H* has radar when no radar outage of *H* is running and either
   the map's free-radar flag is set or all of these hold:
   - *H* is not on low power: its power output is at least its drain, or its drain is 0 (S-0405).
     Low power is tested once for the whole house, not per radar building,
   - *H* has at least one qualifying building, and the first of them is not under an
     electromagnetic lock and is not being erased. If the first qualifying building is locked or
     being erased, *H* has no radar even when a later radar building is fine (Edge cases,
     `quirks.radar_first_building_decides`). A building qualifies when it is a radar building
     that is switched on, on the map, and not being sold (neither its current nor its queued
     behaviour is *selling*); "first" is the earliest in the order in which *H* came to own its
     buildings. A qualifying building
     need not be in operation (S-0405, claim 8): the switch is all that is tested, so a radar
     building still in build-up counts (S-0405, claim 12).

   The free-radar flag is fixed for the whole game: nothing in skirmish is known to change it (trigger
   actions were not checked, Open questions).

   The conditions above decide *H*'s radar only until *H* is defeated (S-0414, claim 5). In the tick
   of the defeat the map is revealed for *H* (S-0409, claim 15) and *H*'s radar comes on, without
   waiting for a recheck (claim 2). From then on it stays on for the rest of the game, whatever *H*'s
   power, outage, free-radar flag or buildings are. In the original the human house's defeat ends
   the game even while a computer house remains (S-0414, claim 6), so this radar state is
   observable only during the end delay (S-0414, claim 8). In our engine it lasts while the
   defeated person watches the remaining sides fight, until the game is over.
   **Departure (scope, no switch):** in the original
   only the local player's house follows these rules; in our engine every player house whose radar
   map is shown (the local player's, or another's shown to an observer) follows them, each until its
   own defeat. Radar reaches no game state, so nothing else changes (decision of the project
   lead, 2026-10-09, item 4, and 2026-10-11). Claims 6 to 10 speak of the house *H* whose radar map is shown.
   - Backing: `measurable` (scenarios R1, R2 and R8) for the cases arranged there.
     The being-erased condition is `unmeasured`: R2 arranges a lock, not an erasing weapon.
     The separate queued-selling exclusion is `unmeasured`: R1 observes a sale but does not
     isolate the interval with selling queued and not current. Free radar remaining fixed
     under every trigger action is `unmeasured`: no exhaustive trigger test is arranged.
   - Confidence: high for the radar flag, low power, outage, free radar, the first-building rule
     and radar after defeat; medium for the other conditions (the switch, being sold, the order of
     ownership)

2. **When availability changes.** A house's radar is re-evaluated against claim 1 in the house's
   next update in the houses' part of the tick (S-0203) after an event that triggers
   re-evaluation. The known such events are: its power balance changes, an accepted power-switch
   change switches one of its buildings off or on (S-0405 claim 10), it gains, loses or starts
   selling a building, an electromagnetic lock of one of its radar buildings ends, and a radar
   outage of the house starts or ends, and an upgrade is successfully placed on one of its
   buildings (S-0406, claim 12), whether or not the upgrade changes its power balance (the list may
   be incomplete, Open questions). The upgrade's own radar flag does not grant radar: no building
   of the upgrade type enters play, and claim 1 still tests the host building's type. The free-radar
   flag is not an event: it is fixed for the game (claim 1). After its defeat (claim 1) a house's
   radar is no longer re-evaluated. An ordinary recheck does not yet see surrender or defeat
   destruction in that same house update (S-0414 claim 16). A recheck requested by that
   destruction takes effect in the next house update, unless the house has been defeated:
   defeat forces radar on immediately as claim 1 says, without waiting for an ordinary recheck.
   The spy satellite rule that S-0409 owns (its claim 15) has
   its own timing there, and nothing about it is a radar matter here.
   Whether the start of an electromagnetic lock is itself an event is not known (Open questions,
   scenario R2 reads the panel after a known event and records what happens without one). Until
   that is settled, our engine treats lock start as an event too, so the recheck runs in the next
   house update (a choice of this spec, not a statement about the original, low confidence: if
   the original waits for a later event, claim 2 is revised).
   - Backing: `measurable` (scenarios R1 and R2, the recorder logs the tick on which the panel
     switches; S-0414 scenario V12 for destruction within the house update and R8 for immediate
     radar at defeat; the uncertain lock-start cause is recorded only, not a falsifier). The upgrade-specific
     request is `unmeasured` as in S-0406 claim 12: an upgrade can change the answer through power,
     already a listed cause, while with unchanged inputs and radar already matching claim 1 a
     recheck leaves no observable difference
   - Confidence: high for ordinary rechecks not seeing the same update's surrender or defeat
     destruction and for immediate radar at defeat; medium for the listed events and the timing,
     including upgrade placement; low
     for the completeness of the list and for lock start

3. **Radar on and off.** When a house's radar becomes available or unavailable, its radar panel
   plays the radar-on or radar-off sound (Import mapping) and its opening or closing animation.
   Without radar the panel shows no map. The sidebar spec owns the panel's animation.
   - Backing: `measurable` (scenario R1)
   - Confidence: medium

4. **Radar points.** The radar map shows the usable cells only (the height-aware test of S-0009,
   claim 5a). Legal cell (*x*, *y*) covers the two radar points (*u*, *v*) and (*u* + 1, *v*) with
   *u* = *x* − *y* + *a* and *v* = *x* + *y* − *b*, where *b* is the smallest *x* + *y* of a usable
   cell and *a* is fixed by the local area (Formulas F1). A cell whose left point would be column −1
   covers only column 0, and a cell whose left point would be column 2·*L*w − 1 (*L*w the local
   area's width) covers only that column. The numbers *u* and *v* as computed are the columns and
   rows of the point grid; there is no further shift. In a local area of the usual rectangular
   shape the mapping puts the leftmost covered column at 0 (the area's left edge has *u* equal to
   −1 or 0 in every row), and in every local area the choice of *b* puts the top row at *v* = 0. For a local
   area for which the leftmost covered column is not 0, and for any cell with *u* ≤ −2 or
   *u* ≥ 2·*L*w, nothing more is known: the original's mapping is not known. Our engine applies the formulas of this spec as written
   there (a choice of this spec, not a statement about the original: if scenario R3 part C shows
   that the original maps such an area differently, claim 4 is revised), and *W* of F1 may not
   describe the original's grid (low confidence, Open questions, scenario R3 part C). So the
   radar map shows the map in the same orientation as the battlefield view, one point row per screen
   half-row of cells. Each radar point carries a point colour (claim 9); the two points of one cell have the same one. A
   radar point that no usable cell covers is black (Terms, *terrain picture, point colour*); in the
   usual local area every point of the grid up to each row's end is covered.
   - Backing: `measurable` (scenario R3 part A; part C for the unusual local areas).
     Black uncovered grid points are `unmeasured`: those maps do not identify an uncovered
     interior point whose colour can be separated from shroud and the panel margin
   - Confidence: medium for the mapping in the usual case; low for the exact values of *a* and *b*
     and for local areas where the leftmost column is not 0

5. **Scaling into the panel.** The grid of radar points, *W* columns by *N* rows, is scaled
   uniformly into a radar image centred in the 140 × 108 radar map. The scale *s* is 140 / *W*, or
   108 / *N* when *N* × (140 / *W*) ≥ 108, held in single precision; the image is then 140 pixels
   wide and trunc(*s* × *N*) high, or trunc(*s* × *W*) wide and 108 high (Formulas F2). The terrain
   colour of a radar pixel is the area-weighted mean of the point colours it covers: the pixel is a
   rectangle of *W* / *w* points by *N* / *h* points (*w*, *h* the image's size), and each point
   counts with the area of its overlap with that rectangle (Formulas F6). The radar map's pixels
   outside the image show the panel's own background (Terms, *radar map*; low confidence).
   Shroud, gap fields and objects are not scaled this way: each radar pixel tests one cell (claim
   6), and each object lies at the radar pixels of claim 8.
   - Backing: `measurable` (scenario R3, parts A, B, D and E)
   - Confidence: high for the factor, the image size and the centring; medium for the mean (its
     weights are exact, its rounding at exact halves is not established, F6); low for the margin

6. **What a radar pixel shows.** For the house *H* whose radar map is shown, each radar pixel shows, in this
   order of precedence:
   - the colour of the first object that is shown at the pixel (Terms; claims 7 and 8),
   - otherwise, when the pixel's cell lies in a friendly gap field of *H* (Terms: *H*'s own or an ally's,
     or any gap field once *H* has been defeated), the pixel's own terrain colour (the terrain
     picture's pixel, not the point colour of the cell shown at it) with each channel
     value halved (truncated; *c* becomes ⌊*c* / 2⌋ on the radar colour's channel value at its own
     bit width, Terms *radar colour*),
   - otherwise, when the pixel's cell is shrouded for *H*, black,
   - otherwise the pixel's terrain colour (claims 5 and 9).

   "The pixel's cell" is the cell shown at the pixel (Formulas F3), found from the pixel by the
   inverse of the radar point mapping, in floating point, and rounded to the nearest cell.
   "Shrouded" and "lies in a friendly gap field" are tested with the projection of S-0110's point
   test (claim 8) on the point at the cell's centre (cell centre in *X* and *Y*) and at the cell
   surface height at its centre (S-0106, claims 2 and 3), including heights below 0. Both tests
   use the same candidate cells of S-0110 claim 8, with no clamp of a negative height to 0.
   Write *z* = trunc(*Z* / 104), a signed integer quotient truncated toward zero, with *Z* in
   leptons. For even *z*, the one candidate decides each test. For odd *z*, the gap test needs
   both candidate cells to lie in friendly gap fields, while the shroud test is shrouded when
   neither is explored. The fields covering the two cells need not be the same field.
   In particular, for odd *z* < 0 and the cell shown at the pixel (*x*, *y*), the candidates are
   (*x* − *k*, *y* − *k*) and (*x* − *k* + 1, *y* − *k* + 1), where *k* = (*z* + 3)/2,
   exact integer arithmetic. Both tests share `quirks.shroud_negative_odd_pair` of S-0110
   claim 8 (default on). Off: *k* = (*z* + 1)/2 for every odd *z*, with even counts unchanged.
   The direct-cell alternative of S-0110 claim 8 under `quirks.shroud_on_flat_grid` takes
   precedence over that pair choice in both tests. Because the gap
   test comes first, a friendly gap field shows darkened terrain even over cells that
   are shrouded for *H*. The cell shown at a pixel need not be the cell whose point colour
   contributes to the pixel: at scale 1 the right-hand point of cell (*x*, *y*) shows cell
   (*x* + 1, *y*) in the shroud, gap and object tests (F3 with F1). That is the
   original's behaviour, a quirk (Edge cases, `quirks.radar_pixel_cell_shift`, default on). F3 can
   give a cell that is not a usable cell (at the right-hand edge and the bottom rows of the image):
   the original does not appear to guard against it, and its result is not established. Our engine
   treats such a cell as not shrouded and in no gap field, so the pixel shows its terrain colour
   (a choice of this spec, low confidence, scenario R3 part F).
   - Backing: `measurable` (scenario R4, including part F for the surface-height projection
     and part G for negative-height shroud and friendly-gap tests, R3 part A for the
     pixel-to-cell shift, R3 part F for an unusable cell). S-0110 claim 8 owns the point-test
     formula for both signs. The non-default candidate choices are engine requirements,
     not observations of the original
   - Confidence: high for the order of precedence, black shroud, object colours and the shared
     signed-height candidates and both-cell gap requirement; medium for their negative-height
     screen consequence, the gap darkening and the pixel-to-cell rounding and shift, and low
     for the cell tests at an unusable cell

7. **Which objects are shown.** Only radar objects (Terms) can be listed: a tree, an overlay, a
   smudge, an animation or a projectile is never drawn as an object, so its cell's terrain colour
   (claim 9) shows. A radar object is *listed* at its radar pixel when it passes the tests of
   its case below, and *shown* there when it is listed and also passes the draw-time tests below
   (Terms). Common to both cases: it is on the map, it is not inside a
   transport or building, and its type is not invisible. Then:
   - **Owned by *H*:** it has the discovered-by-*H* mark (S-0409, Terms), distinct from ownership.
     Ownership alone does not pass this test. Whether entry into the world sets the mark is
     part of S-0409's discovery-setting rules, not an ownership bypass in the radar test.
     The discovery-setting rules, including map placement and factory release, belong to S-0409 (Q-0110). Nothing else is tested here, so an own
     object that is discovered stays listed on unshrouded, shrouded or out-of-area ground alike.
     (An object that *H* does not own but that counts as its own for sight, S-0409, claim 1, is not
     covered: the original appears to treat only *H*'s own objects this way; low confidence.)
   - **Not owned by *H*:** it is inside the usable area (the height-aware test of S-0009, claim 5a,
     at its position), its point is not shrouded for *H* (S-0110's point test), it has not gained
     the radar-invisible veterancy ability (S-0311), and it is not hidden from *H* by cloaking or by
     being underground (the special-abilities specs own those states). A fully cloaked object
     of another house, an ally's included, is listed only when *H* senses its cell through *H*'s
     own sensor coverage (S-0516 claims 21 and 27). Allied sensor coverage does not count.
     This is necessary, not sufficient: the remaining listing and draw-time tests still apply.
     The owned-object case above has no sensor requirement.
   Draw-time tests, for every listed object, applied at the object's radar pixel:
   - when it is not owned by *H*, the cell shown at its radar pixel is not shrouded for *H*
     (claim 6),
   - its type is not radar-invisible, unless *H* allies its owner (the relation is one-way, glossary
     *alliance*: *H*'s side; low confidence for the side),
   - its type is not insignificant, unless its type is radar-visible or it has an owner whose
     country is not passive for multiplayer (so insignificant objects of the neutral and special
     houses, and ownerless ones, are hidden).
   - Backing: `measurable` (scenarios R5 parts A to C, E and G, R6 part B, R9,
     R9 part D for owner-only sensor coverage); the ownerless
     insignificant object is `unmeasured` (R5 part D, no skirmish setup creates it). The own-object
     discovery predicate with a clear mark is `unmeasured` independently: ordinary skirmish cell
     placement already sets the mark (S-0409 claim 20), so R9 A cannot isolate that condition.
     The ownership-only distinction for another house's object that supplies sight to *H*,
     and the side of the radar-invisible alliance test, are `unmeasured`: no part isolates
     the former or arranges a one-way alliance to distinguish the latter
   - Confidence: medium for the restriction to radar objects (the evidence so far shows only the
     four radar-object kinds ever listed, and no other kind); high for the type flags, the
     passive-country rule (both exceptions to "insignificant", R5 part G), the shroud test at the
     pixel and the own-object case; medium for the owner-only sensor requirement for fully
     cloaked objects, including allies (S-0516 claim 27); low for the remaining underground and
     veterancy-ability tests and their sensor exceptions (Open questions)

8. **Object position, colour and priority.** An object that is not a building lies at the one
   radar pixel of its stored position (F4); a building lies at the filled, stepped diamond or
   parallelogram of F8, based on its foundation rectangle's width and height and the current scale.
   The set is neither a rectangular screen box nor the F4 pixels of its individual foundation
   cells. Foundations with the same bounding dimensions have the same radar set even if their
   occupied cells differ. The zero-size foundation also has a nonempty set, from F8's minimum
   sizes. Each pixel still passes claim 7's draw-time tests separately. An object of *H* outside the radar image, other than a building, is drawn at the
   nearest pixel on the image's edge; other houses' objects outside the usable area are not shown
   (claim 7). A shown object is drawn using its owner's house display RGB (S-0103 claim 15),
   converted as Terms *radar colour* says. For a disguised unit, the colour house is its owner
   when that owner allies *H* (including ownership by *H*), otherwise its disguise house.
   S-0516 claim 38 owns this owner-to-viewer colour-house choice.
   This radar choice is not the game-state test of appearing disguised
   or the battlefield image test (S-0516 claims 35 and 37). When the disguise-house branch
   gives none, the object remains drawn using the same neutral radar fallback colour as an
   ownerless radar object, not its owner's colour (S-0516 claim 38). S-0516 claim 38 and its
   Import mapping identify this fallback colour scheme. A radar object without an owner uses
   that same fallback. Buildings, infantry, vehicles and aircraft use the same house display RGB:
   there is no building-versus-nonbuilding colour rule (Q-0417). Their radar shapes and visibility
   can differ, and claim 10 can invert an own object's colour independently. The RGB input is
   the setup-time sample of the brightest ramp entry, palette index 16 at shade row 26, not the
   definition's stored hue, saturation and value interpreted as RGB. It has already undergone
   shading and display-precision packing under S-0103 claim 15; radar packing only drops its
   zero-filled low bits, with no further subtraction, palette lookup or lighting adjustment.
   Thus later battlefield lighting changes do not change an unflashed object's radar colour.
   When several listed objects lie at one radar pixel, the colour is that of the
   first of them in this order that is shown (passes the draw-time tests of claim 7): *H*'s own
   objects first, the one with the latest arrival (Terms) first among them, then the other objects,
   the one with the earliest arrival first. Because arrivals are ordered within a tick by the order of
   the objects' turns, of two own objects that arrive at one pixel in the same tick the one whose turn
   runs later wins, and of two other objects the one whose turn runs earlier (low confidence for these
   same-tick results). A building is listed at every pixel of its set, with the building's own arrival
   at each of them. A pixel of a building's set that lies outside the radar image is not drawn (a
   building is never moved to the image's edge). An object of another house whose pixel lies outside
   the image is not drawn either (low confidence; it can only occur at the edge of the usable area).
   An object is drawn at the pixel where it is listed (Terms, *Listed, arrival*): the pixel F4 gives
   for its stored position as evaluated at the start of its latest turn, not for its position at
   the drawn frame. An object that crosses into another pixel during the turn of tick *n* is
   therefore still drawn at the old pixel in the drawn frames of tick *n*, and appears at the new
   pixel from the drawn frames of tick *n* + 1 on, the tick in which the start-of-turn evaluation
   sees the new pixel, so the drawn pixel lags the object's position by up to one tick (low
   confidence for the lag; scenario R5 part F). The draw-time tests of claim 7, and the shroud, gap
   and terrain colours of claim 6, use the cells' states at the drawn frame itself. Because F4
   puts an object at the centre of cell (*x*, *y*) on point row *v* + 1, at scale 1 the cell
   shown at its pixel (F3) is (*x* + 1, *y* + 1), so the draw-time shroud test of an object of
   another house is made on that cell, not on the cell it stands on (scenario R5 part F's setup
   makes it observable; R3 part A measures the pixel).
   - Backing: `measurable` (scenarios R5 parts A to C and F, R10, R11; R14 for house RGB,
     object-kind equality and lighting independence; S-0516 CS16 part c for
     disguise-house selection, including opposite one-way alliances and mutual-alliance
     and mutual-hostility controls, CS17 for its supplementary checks, and CS18 part H for
     the no-disguise-house fallback).
     The following rules are `unmeasured`. The neutral colour of an ownerless radar object: no skirmish setup is known that
     creates a radar object without a house. The separate rejection of a
     non-owned object whose F4 pixel is outside the image while its position remains usable is
     also `unmeasured`: R11 tests leaving the usable area, not that boundary case
   - Confidence: high for the house RGB input, its equality across object kinds, lighting independence,
     the arrival order, the no-disguise-house fallback and the single pixel of an object that is not a building; medium for the edge
     clamp, a building's set of pixels and disguise-house selection (S-0516 claim 38); low for
     the pixels outside the image, for the same-tick results, for the one-tick lag of the drawn
     pixel and for the ownerless-object fallback, whose skirmish setup remains unavailable

9. **Terrain colour.** Every radar point of a cell gets one point colour, the same for both points of the cell (an 8-bit triple, Terms). The applicable row is the first matching row in this precedence table; the rows are outcome rules, not an order of internal work.

| Cell condition, in precedence order | Point colour |
|---|---|
| The cell holds a terrain object (such as a tree). | The fixed pale yellow of the Constants. |
| The cell is a high-bridge cell (S-0211, claim 15). | The frame radar colour (Terms) of image frame 0 of the sprite of the overlay type at list position 24 (counted from 0), with the colour as stored (no channel exchange). This holds for each of the four cells that a high bridge marks, whichever high-bridge overlay marked the cell, whatever overlay the cell itself holds, and for a cell that several high bridges mark. If that overlay type has no loaded sprite, or its sprite has no image frame 0, the colour is (0, 0, 0); our engine gives the same when the overlay type list has fewer than 25 types (design). A cell that no intact high bridge marks proceeds to the rows below like any other cell: a low-bridge cell that no high bridge marks, for example, or a cell of a destroyed high bridge that no other intact high bridge marks (S-0211, claim 15 (d)). |
| The cell has an overlay at list position 239. | The overlay counts as absent, whatever its type (a resource included); proceed to the tile-colour row. |
| The cell has a resource overlay at any other list position. | The resource's sprite radar colour at the cell's own image frame, with the colour as stored; if the resource type has no sprite, the fixed grey-yellow of the Constants. |
| The cell has any other overlay. | The overlay's own sprite colour, using the image frame and channel order that table T1 of Edge cases gives for its list position (low confidence, Open questions, `quirks.overlay_list_position_rules`). An overlay type without a loaded sprite gives (0, 0, 0). |
| None of the conditions above applies. | The first tile radar colour of the tile cell that the cell shows (S-0010, claim 20; the second tile radar colour has no effect on the radar), taken from the image variant the cell shows. For each channel *c*, the value is ⌊trunc(min(*c* · *f*, 255)) / 2⌋ (Formulas F7; *f* is the theater brightness of the Constants). When the tile image has no tile radar colour for the cell's sub-tile, the point colour is the fixed dark grey of the Constants, not scaled and not halved. |

The halving belongs to the tile colour only: the other colours are used as given. The point colours are then scaled into the terrain picture (claim 5).
   - Backing: `measurable` (scenario R6, parts A to G; the bridge row in part F). Missing overlay
     sprites and unavailable sprite image frames giving black are `unmeasured`: R6 B removes a
     resource sprite and tests its different fallback, but no part removes a non-resource sprite or
     selects an unavailable image frame. The fewer-than-25-types case is a design choice
   - Confidence: high for the bridge row on the cells that intact high bridges mark at map load:
     that every such cell takes it, the sprite at list position 24, image frame 0 and the stored
     channel order. Medium for the cells after a high bridge is destroyed or rebuilt, which S-0211
     claim 15 (d) rates medium. The (0, 0, 0) fallbacks of the bridge row are outside the high item
     and rated low with the other fallback cases. Medium for the tile colour, its brightness and
     halving, and for the order of the cases. Low for the overlay cases, the image-frame rule, the
     channel exchange and the fallback cases (these overlay and fallback colours are not yet
     confirmed by observation)

10. **Flash under attack.** An object of the house *H* whose radar map is shown, while its radar flash countdown runs
    (claim 16) is drawn with its
    colour inverted (each channel value *c* of *k* bits replaced by 2^*k* − 1 − *c*, Terms *radar colour*) in every
    drawn frame whose tick has
    trunc((*t* − 1) / *F*) odd, where *t* is the countdown's remaining ticks and *F* the flash
    frame time; in other ticks it has its normal colour. *F* is an integer; F5 says what happens for *F* of 0 or less ("odd" means not divisible by 2, for a negative number too). The phase follows the tick, so drawn frames
    between ticks (a freeze) keep the colour of the tick shown. Objects of other houses do not
    flash.
    - Backing: `measurable` (scenario R7; part D for a negative *F*). The original's failure
      at *F* = 0 is `unmeasured`: no scenario deliberately runs the division-by-zero case.
      Our no-inversion alternative and importer warning are design requirements, not oracle claims
    - Confidence: medium for the inversion and the phase (claim 16 rates what starts the
      countdown and how it runs down)

11. **Radar events and the view outline.** Radar events (S-0011, claim 32), beacons (markers that
    players place on the map) and the outline that marks the battlefield view's part of the map are
    drawn over the radar map; camera-centering input on the radar
    map moves the battlefield view (S-0102, *view jump*). Command cursor offers are claims
    12 and 13, not a rule that every radar click must move the view. Other details belong to
    the interface specs. S-0701 claim 28 owns radar-event repeat suppression: the per-kind radii,
    which kinds suppress nearby repeats, and the lifetime after the zoom-in phase. Its
    scenario G3 covers unit production, base attacks and harvester attacks. Its proposed G7
    covers every suppression-table row through radar-event trigger requests, including
    *unit repaired*, and the named trigger/production, trigger/base-attack,
    trigger/harvester-attack, trigger/depot-repair and trigger/garrison-abandonment pairs
    in both directions. These are `measurable` proposals, not completed measurements or
    exhaustive creator coverage. Claims 14 and 15 and F9
    own the zoom-in duration and cadence, including without radar. The post-zoom lifetime
    is not the total suppression duration. S-0508 claim 8 owns the request for a
    *garrison abandoned* event at the building's top-left cell; its scenarios G4 and G6
    cover the creator and its announcement gate, not an isolated suppression-radius test.
    - Backing: `unmeasured` here (pointer only; S-0701 claim 28 carries the suppression
      backings and proposed scenarios G3 and G7, without exhaustive creator coverage)
    - Confidence: high that they exist

12. **Radar cursor selection (Q-0277, radar).** These rules apply while the panel is fully
    open and showing the radar map, with no camera-drag gesture in progress. Inside the radar
    image the input target is a listed object at that pixel, if any. Picking uses the reverse
    of claim 8's listing priority: other houses' objects before own objects, latest arrival
    first among the others and earliest arrival first among own objects. It does not apply
    claim 7's draw-time tests. Thus a hidden listed object can be picked, and the picked
    object need not be the one whose colour is visible. With an object target, its current
    position supplies the target cell: each horizontal coordinate in leptons is divided by
    256 and truncated toward zero. With no object target, F3 supplies the target cell.
    The shroud presentation test uses that cell's centre surface height, as claim 6 does.

    With a nonempty selection and no superweapon targeting mode, the representative and
    its object or cell action are S-0214's rules. With an empty selection and no such mode,
    the radar shows the miniature arrow, including over an own selectable object: it does
    not offer battlefield selection. Repair, sell, power, beacon and placement modes do
    not substitute their battlefield cursor offers here. With a selection they still use
    the representative's ordinary action, and without one the miniature arrow.

    The radar accepts only these ordinary actions for cursor presentation: move, no-move,
    attack, harvest, enter, capture, sabotage and area guard. Every other ordinary action
    gives the miniature arrow and is not a radar command offer. In particular deploy,
    select, no-enter, repair, sell, bomb, demolish and airstrike do not get their battlefield
    images here. Attack-move modifies an accepted move or attack to the attack-move image
    after this restriction; it does not enable another refused action. While route mode
    is held, a selection containing an object that cannot participate in a planned route
    (S-0213 claim 16) also gives the miniature arrow rather than an ordinary command image.

    Superweapon targeting uses table C1. With `quirks.superweapon_kind_as_list_position`
    on (default original, shared with S-0513 claim 8), the selected type's zero-based list
    position chooses the row, not its imported kind. C1 gives the positions. With the switch
    off, its actual kind chooses the row instead. The kind names in the following description
    name those rows; they describe the selected type's actual kind only when the positions
    and kinds agree, or with the switch off. Nuclear strike, weather storm, either paradrop
    kind, psychic domination, spy plane and psychic reveal have explicit offers independent
    of selection. Invulnerability and genetic mutation give the miniature arrow even with
    a selection. Teleport source/destination and force-shield targeting instead fall back
    to the ordinary selected representative's radar action, or the miniature arrow with
    an empty selection. These are not inferred from battlefield hovering.
    A pointer in the panel margin outside the radar image shows the full-size arrow
    (frame 0), not the miniature arrow. These cursor rules are presentation and input
    offers only; they do not change weapon legality or unit actions.
    - Backing: `measurable` (scenario R12). Unreachable action/target combinations and
      route-ineligible selections remain `unmeasured` until R12 reaches them, rather than
      assuming that every action can be arranged with stock types
    - Confidence: high for the ordinary action restriction, frame choices and superweapon
      list-position choice; medium for
      reverse picking priority, mode bypasses, route eligibility and the shroud test

13. **Miniature frames and playback.** Table C1 lists the actual frames shown. All other
    accepted ordinary actions use the revealed or shrouded presentation choice of S-0214
    table C, then the miniature substitution in C1. A kind with no miniature frames uses
    its full-size frames, never a geometrically reduced image. The animation interval and
    hot spot are S-0214 claim 22's: 4 units of the 16-millisecond real-time presentation
    clock for animated ranges, one advance per update with no catch-up, independent of
    simulation speed. Miniature animation wraps within its own range, not the full-size
    range. Changing between full-size and miniature presentation of the same kind restarts
    at that range's first frame and restarts the interval; repeated requests for the same
    kind and presentation do not restart it. A single-frame miniature remains visually
    static. The miniature arrow has hot spot (0, 0); every other row has the centre hot
    spot of the full cursor canvas, (⌊width/2⌋, ⌊height/2⌋) pixels, not the centre of its
    opaque picture. No separate half-size canvas or palette is used.
    - Backing: `measurable` (scenario R12)
    - Confidence: high

14. **Radar-event zoom progression (Q-0331).** A newly accepted event has a rotating square
    centred on its radar position. Its initial radius is the largest of the distances from
    that position to the four edges of the radar image. Its radius contracts by the imported
    contraction speed per drawn frame, clamped to the imported minimum radius. Rotation
    starts at the imported angular speed. Once the contracted radius is within 0.01 pixels
    of the minimum, rotation slows until the completion test of F9 succeeds. Thus reaching
    the minimum radius alone does not end zoom-in: the angle and angular speed also decide.
    F9 gives its exact duration as a count of drawn frames, not a fixed number of ticks.
    The first drawn frame after acceptance advances the initial square once and presents
    that result. Each subsequent frame presents its own advance's result. Zoom completion starts the
    post-zoom lifetime of S-0701 F7 at the tick number of that drawn frame, not at creation.
    - Backing: `measurable` (scenario R13 A and B). Exact floating-point equality
      boundaries remain `unmeasured` unless R13 B reaches them: ordinary input variations
      need not produce exact equality in the completion comparisons
    - Confidence: high for contraction, completion and lifetime start; medium for exact
      floating-point boundary cases and initial radius placement

15. **Radar-event cadence without radar (Q-0331).** Zoom advances once per drawn frame,
    even when the local player has no radar or the panel is opening or closing. It does not
    wait for the radar map to be visible, and has no separate wall-clock interval or catch-up.
    In ordinary skirmish play there is one advance per cycle, hence one per tick-running
    cycle (S-0201 claim 6). During a timed freeze, drawn frames still advance zoom while the
    tick number stands still; the post-zoom lifetime, once started, waits on ticks instead.
    During a stand-still with no drawn frames, neither zoom nor that lifetime advances.
    An event created without radar can finish zoom and expire without ever being displayed.
    Restoring radar does not restart it. S-0701's nearby-event suppression therefore cannot
    be reproduced by assigning zero zoom duration or by pausing events whenever radar is off.
    - Backing: `measurable` (scenario R13 C to E)
    - Confidence: high

16. **What starts the radar flash countdown, and how it runs down (Q-3441).** Let *C* be the combat
    flash time (Import mapping, an integer). Here, as in claims 6 to 10, an object is a radar object
    (Terms): only those have a countdown that the radar map can show.
    - *Starts.* The countdown starts on an object in two cases. First, a hit (S-0302 claim 1) starts
      it when the hit's reported result (S-0302 claim 12) is *unchanged*, *now yellow*, *now red* or
      *now dead*, except a berserk hit (S-0302 claim 10), which starts nothing whether it reports
      *unchanged* or, in that claim's excepted cases, *unaffected*. The reported result decides, not
      the change of health or the delivered amount: a cyborg's crippling hit reports *now red* and
      starts it (S-0302 claim 15), and so does a healing hit on an undemolishable building, which
      takes 1 health and so reports a result of claim 12 (S-0302 claim 7). A hit that reports
      *unaffected* starts nothing: on any object other than an undemolishable building, a hit that
      the versus value or another rule brings to 0 and a healing hit (even one that raised health)
      and every hit that S-0302 claim 8 stops. A hit that reports *post-mortem* starts nothing
      either, so the hit that begins a delayed kill (S-0302 claim 16) leaves the countdown as it
      was. This is the one known skirmish observable of that result (Changes for other specs).
      Beyond the result, the source, the warhead and the houses play no part: a hit from the
      object's own house or an ally, gas, a death weapon's blast, a superweapon's detonation, a
      train's hit (S-0210 claim 10) and a hit that ignores defences start it by the same rule. A
      crushed object takes no hit and leaves play at once (S-0210 claim 4), so no countdown of it
      ever shows. A change of health that is not a hit (repair, self-healing) starts nothing.
      Second, a *select group* press that is not a repeat (S-0214 claim 33) starts it on every
      member of the group that the local player's house owns and that is on the map, whether or not
      the member can be selected. A repeat, *add group*, *make group* and *centre group* start
      nothing.
    - *Restart.* A start while the countdown runs sets it to the full time again, as a first start
      would. Nothing else changes or stops a running countdown.
    - *Running down.* A countdown started while the tick number (S-0201 claim 1) is *s* has, in a
      frame drawn while the tick number is *m*, the remaining time *t* = *C* − (*m* − *s*) ticks. It
      runs while *t* ≥ 1 and has ended once *t* ≤ 0. A hit lands while its tick runs with the tick
      number *n*, and every frame drawn after it shows the tick number *n* + 1 or later, so the first
      such frame has *t* = *C* − 1. A *select group* press is handled between ticks, so a frame drawn
      before the next tick has *t* = *C*. The countdown loses one per tick, not per drawn frame,
      and stands still while the tick number does (a freeze, claim 10).
    - *Carry-over.* The countdown belongs to the object and runs down in ticks whatever the object
      does. It keeps running through a change of owner, while the object is carried or inside a
      building, and while it is cloaked or disguised. Each drawn frame applies claim 10 to the
      object's owner at that time: an object hurt while another house owned it flashes for the rest
      of its countdown once the house *H* whose radar map is shown owns it, and stops flashing when
      *H* loses it. A disguise changes only the colour that claim 8 gives, and the inversion acts on
      that colour. While the object is not on the radar map (claim 7), nothing shows, but the ticks
      still count.
    - *Combat flash time of 0 or less.* With *C* ≤ 0 no start ever makes the countdown run, so
      nothing flashes. The other results of the hit are unchanged. This is the original; it needs
      no departure.
    - Backing: `measurable` (scenario R15, and R7 part A for a plain hit and the remaining time).
      `unmeasured`, each with its reason: that no other event starts or stops the countdown (no
      scenario can try every event of the game); the start by gas, a death weapon's blast, a
      superweapon's detonation, a train's hit and a hit that ignores defences (each needs its own
      owning spec's setup, and the rule they follow is the same reported result that R15 tests with
      force-fire and radiation); a hit from an allied house (R15 has no allied house, and the rule
      it follows is the one that R15 tests with hits from the object's own house); the *select
      group* start on a member that another house owns or that cannot be selected (no setup here
      makes a member change owner or become unselectable while it keeps the group number); the start
      by a hit reported *now dead* (the object is then dying, and no scenario here keeps a recorder
      reading of an object through its killing hit); the crushing case (it follows from S-0210 claim
      4, whose own backing applies)
    - Confidence: high for a hit reported *unchanged*, *now yellow* or *now red* starting the
      countdown, with force-fire from the object's own house and radiation as tested sources, for
      *unaffected* hits of the kinds R15 tests (a versus value of 0 %, healing) not starting it, the
      restart, the remaining-time formula and *C* ≤ 0. Medium for the other rows of S-0302 claim 8
      (the same *unaffected* rule, not tested row by row), the start by a hit reported *now dead*
      (it shows only while the object stays in play), the berserk and *post-mortem* exceptions, the
      crippling and undemolishable-building cases, the other sources, the *select group* start and
      who it reaches, the presses that start nothing, the carry-over cases, the crushing case, and
      that no other event starts or stops it.

17. **Where the sprite file stores the frame radar colour (Q-3442).** A sprite file begins with an
    8-byte file header and then holds one 24-byte entry per image frame, the entry of image frame
    *k* (counted from 0) starting at byte 8 + 24*k* of the file. Bytes 12, 13 and 14 of an entry,
    counted from 0, hold the image frame's frame radar colour (Terms): red, green and blue in that
    order, each an unsigned 8-bit channel value. Byte 15 is not read for the radar and has no effect
    on it. The triple is used as stored, 8 bits per channel and with no palette lookup, for every
    sprite that claim 9 takes a frame radar colour from: an overlay's, a resource's and the bridge
    row's (for which claim 9 gives the sprite, the image frame and the cells). Where claim 9 and
    table T1 exchange the green and blue channels for an overlay, the exchange acts on this stored
    triple. The radar reads only the entry, never the image frame's pixel data, so an image frame
    with no pixel data gives the colour that its entry stores. An image frame that the file does not
    have gives (0, 0, 0) (Terms), with claim 9's backing for that case.
    - Backing: `measurable` (scenario R16)
    - Confidence: high for the bytes, the channel order, the absent palette lookup and the empty
      image frame, for overlay and resource sprites. Medium for byte 15 having no effect. High also
      for the bytes, the channel order and the absent palette lookup of the sprite of claim 9's
      bridge row (R16's bridge cells); which sprite, image frame and cells apply is claim 9's, at
      its confidence

**Table C1. Radar cursor frames** (claims 12 and 13). Ranges are inclusive. The ordinary
rows apply only to actions admitted by claim 12. Shroud affects the presentation choice,
not permission to issue an order. All static entries remain on the named frame.
For superweapon targeting with the shared switch on, the row names correspond to these
zero-based positions: nuclear strike 0, invulnerability 1, weather storm 2, teleport source 3,
teleport destination 4, paradrop 5 or 6, psychic domination 7, spy plane 8, genetic mutation 9,
force shield 10 and psychic reveal 11. Every other position falls back to the ordinary
representative's radar offer with a selection, or the miniature arrow without one, like the
teleport and force-shield rows. These positions are engine constants, not stock rule values.

| Offer or action | Revealed target | Shrouded target |
|---|---|---|
| no radar command offer | 1, static miniature arrow | 1, static miniature arrow |
| move | 42–51 | 42–51 |
| no-move | 52, static | 42–51 if the first selected object's type permits shroud moves, otherwise 52 |
| attack | 63–67, for either in-range or out-of-range battlefield attack kind | 42–51 |
| harvest | 63–67 | 1, static |
| enter, capture | 100–109 | 1, static |
| sabotage | 309–318, full-size fallback | 1, static |
| area guard | 73–77 | 73–77 |
| attack-move to a place or on a target, after an accepted move or attack | 63–67 | 63–67 |
| nuclear strike targeting | 513, static | 513, static |
| weather storm targeting | 514, static | 514, static |
| paradrop targeting, either paradrop kind | 516, static | 516, static |
| psychic domination targeting | 516, static | 516, static |
| spy-plane targeting | 512, static | 512, static |
| psychic reveal targeting | 515, static | 515, static |
| invulnerability or genetic mutation targeting | 1, static | 1, static |
| teleport source/destination or force-shield targeting, empty selection | 1, static | 1, static |
| teleport source/destination or force-shield targeting, nonempty selection | ordinary radar offer from the representative | ordinary radar offer from the representative |

## Formulas

**F1. Radar point of a cell** (claim 4). Integers. Over all usable cells (*x*, *y*): *b* =
min(*x* + *y*).

> *u* = *x* − *y* + *a*, *v* = *x* + *y* − *b*; points (*u*, *v*) and (*u* + 1, *v*), except that a
> cell with *u* = −1 covers only (0, *v*) and a cell with *u* = 2·*L*w − 1 covers only (*u*, *v*).

*a* is fixed by the local area's x origin *L*x (S-0009, claim 4) and the map width *W*ₘ: *a* =
*W*ₘ − 2·*L*x − 1 (low confidence for this closed form). In a local area of the usual rectangular
shape it gives the leftmost usable cells *u* = −1, so that the leftmost covered column is 0
(claim 4). It is not known to do so for every local area; where it does not, the closed form still
holds. For
a usable cell let *c* be its leftmost covered column (*u*, or 0 when *u* = −1) and *e* its number of
covered columns (2, or 1 when clipped). Then *W* = the largest *c* + *e* over the usable cells (the
last covered column + 1, counted from column 0) and *N* = max(*v*) + 1 over the usable cells. This
*W* is the width of the original's point grid when each row of the area starts at column 0 (claim
4). For other local areas the original's width may differ from it, and nothing more is known
(claim 4, low confidence, Open questions, scenario R3 part C).

**F2. Scale** (claim 5). *s* is a single-precision value, the quotient rounded toward zero to
single precision.

> *s*₀ = 140 / *W*.
>
> *s* = *s*₀ and (width, height) = (140, trunc(*s* × *N*)) when *N* × *s*₀ < 108, and
> *s* = 108 / *N* and (width, height) = (trunc(*s* × *W*), 108) when *N* × *s*₀ ≥ 108.
>
> The products *N* × *s*₀ and *s* × *W* are formed in double precision, as S-0205 (claim 4) has
> it. *s* has
> 24 significant bits and *N*, *W* are small integers, so both products are exact and the test and
> the truncation see the exact product, under either rounding mode.
>
> The image's top-left pixel lies at (trunc((140 − width) / 2), trunc((108 − height) / 2)) in the
> radar map.

**F3. Cell shown at radar pixel (*p*, *q*)** (claim 6). Floating point: *s* as in F2, the other
operations in double precision under the round-toward-zero mode of S-0205.

> *u*′ = *p* / *s* − *a*, *v*′ = *q* / *s* + *b*; cell = ( trunc((*u*′ + *v*′) × 0.5 + 0.5),
> trunc((*v*′ − *u*′) × 0.5 + 0.5) ).

**F4. Radar pixel of an object** at stored position (*X*, *Y*) in leptons (claim 8). *s* single
precision, the product exact in double precision.

> *p* = trunc( (256·*a* + *X* − *Y*) × *s* / 256 ), *q* = trunc( (*X* + *Y* − 256·*b*) × *s* / 256 ).
> For an object of *H* that is not a building, the pixel used is (min(max(*p*, 0), width − 1),
> min(max(*q*, 0), height − 1)), with width and height those of the image (F2). For every other
> object, (*p*, *q*) is used unclamped (for a building, the pixel its set lies around, claim 8).

**F5. Flash phase** (claim 10). Integers, *t* ≥ 1: inverted when trunc((*t* − 1) / *F*) is odd, the
division truncated toward zero. *F* is read from rules as an integer; for *F* ≥ 1 this is the
original. For a negative *F* the same formula applies. *F* = 0 makes the original divide
by zero (a program error): our engine treats it as a *departure* (glossary): an importer warning,
and no inversion at all.

**F6. Terrain picture** (claims 5 and 9). Single precision for *s*, the spans and the positions, and
double precision under the round-toward-zero mode of S-0205 for the sums; integers for channel
values. Let *w*, *h* be the image's width and height (F2) and *s* as in F2.

> *g*ₓ = *W* / *w*, *g*ᵧ = *N* / *h* (quotients rounded toward zero to single precision),
> *u*₀ = *p* / *s*, *v*₀ = *q* / *s*, *u*₁ = *u*₀ + *g*ₓ, *v*₁ = *v*₀ + *g*ᵧ (each result rounded
> toward zero to single precision, as S-0205 claim 5 gives for every conversion to single precision).
>
> The overlap of point column *j* with the pixel is *o*ₓ(*j*) = length of [*j*, *j* + 1) ∩ [*u*₀, *u*₁),
> and *o*ᵧ(*i*) likewise for rows with *v*₀, *v*₁; each length is formed in double precision from
> the single-precision bounds, rounded toward zero (S-0205 claim 5). For a channel, the mean is
> Σ *o*ₓ(*j*) · *o*ᵧ(*i*) · *c*(*j*, *i*) / (*g*ₓ · *g*ᵧ) over the points (*j*, *i*) of the grid, and the
> pixel's 8-bit channel value is min(255, trunc(mean + 0.5)) (rounded half up; trunc toward zero,
> the mean is not negative).

A pixel that lies inside one point has the weight of its whole span. Points outside the grid
(*j* ≥ *W* or *i* ≥ *N*) are left out. A point inside the grid that no usable cell covers has the
point colour (0, 0, 0) and enters the mean as such. The original sums in floating point, so a mean that falls
within about 10⁻⁶ of an exact half may round the other way in another implementation; this
spec does not fix those cases (Open questions). The 8-bit channel values then become radar colours
by Terms, *radar colour*.

**F7. Tile colour of a point** (claim 9). *c* is one channel of the tile cell's first tile radar colour
(Terms), an integer from 0 to 255; *f* is the theater brightness, a single-precision number (Constants).

> *c*′ = ⌊ trunc( min(*c* · *f*, 255) ) / 2 ⌋.
>
> The product *c* · *f* is formed in double precision under the round-toward-zero mode of S-0205,
> trunc drops its fraction, and the division by 2 is integer, with the fraction dropped.

**F8. Building pixel set** (claim 8; Q-0112). Let *A* and *B* be its foundation rectangle's
integer width and height in cells (S-0108 Import mapping), and (*p*, *q*) the unclamped F4 pixel
of its stored position. The scale *s* is single precision as in F2. Products and additions below
are in double precision under S-0205's round-toward-zero mode, followed by truncation toward zero
into integers. Define the extent for a dimension *d*:

> *E(d)* = trunc(max(*d* · *s* + 0.5, 1)) when *d* = 1,
> and trunc(max(*d* · *s* + 0.5, 2)) otherwise.
>
> *a*ᵦ = *E(A)*, *b*ᵦ = *E(B)*.

For each integer row *r* from 0 through *a*ᵦ + *b*ᵦ − 2, inclusive, the set contains every
integer pixel (*p* + *i*, *q* + *r*) between these inclusive column limits:

> left(*r*) = −*r* for *r* < *b*ᵦ, and *r* − 2*b*ᵦ + 2 otherwise.
>
> right(*r*) = *r* for *r* < *a*ᵦ, and 2*a*ᵦ − *r* − 2 otherwise.

Thus its bounding size is *a*ᵦ + *b*ᵦ − 1 pixels across and down.
The top pixel is (*p*, *q*), not the centre of this set. At scale 1, a 2 × 2 foundation has row
widths 1, 3, 1 pixels, while both 3 × 3 foundation forms have row widths 1, 3, 5, 3, 1 pixels.
Pixels outside the radar image are omitted, never clamped (claim 8).

**F9. Radar-event zoom duration** (claims 14 and 15). This recurrence describes the
square's radius and angle, not an implementation structure. Let its centre relative to the
radar image be (*p*, *q*) pixels and image size (*w*, *h*) from F2. Let *S* be the imported
contraction speed, *M* the integer minimum radius and *Ω* the imported angular speed.
For an event at usable cell (*x*, *y*), its centre uses the cell's left radar point of F1,
not the stored-position centre used for an object in F4. Let (*O*ₓ, *O*ᵧ) be the image's
top-left pixel in screen coordinates. Then *p* = trunc((*x* − *y* + *a*) × *s* + *O*ₓ) − *O*ₓ
and *q* = trunc((*x* + *y* − *b*) × *s* + *O*ᵧ) − *O*ᵧ, products and additions in double
precision and truncation toward zero. A resulting column −1 is replaced by 0. In ordinary
interior cells this is simply the scaled left radar point. This mapping is specified for
the usual local-area geometry of claim 4; unusual areas retain that claim's uncertainty.
Radius *R*, angle *θ* and angular increment *ω* are single precision. Initially:

> *R*₀ = max(*p*, *q*, *w* − *p*, *h* − *q*) pixels,
> *θ*₀ = 0.7853981852531433 radians, *ω*₀ = *Ω* radians per drawn frame.

Let *RZ₃₂(a)* denote *a* rounded toward zero to single precision. Intermediate arithmetic is
in double precision under S-0205's round-toward-zero mode. For the advance associated with
frame *n* + 1, define the contracted radius and the angular remainder:

> *ρ* = max(*R*ₙ − *S*, *RZ₃₂(M)*), *R*ₙ₊₁ = *RZ₃₂(ρ)*.
>
> *a* = *θ*ₙ + 0.7853981633974483,
> *k* = trunc(*a* × 0.6366197723675814),
> *d* = *RZ₃₂(a* − *k* × 1.5707963267948966) radians.

The integer conversion in *k* truncates toward zero. Zoom completes on this frame precisely
when |*ρ* − *M*| < 0.01 pixels and *d* < *ω*ₙ. Equality in either comparison does not complete it.
The angle on completion becomes *RZ₃₂(θ*ₙ + *d*) rather than taking a whole angular increment.
While zoom has not completed, its next angle is *RZ₃₂(θ*ₙ + *ω*ₙ), and its angular increment is:

| Condition | *ω*ₙ₊₁ |
|---|---|
| \|*ρ* − *M*\| ≥ 0.01 pixels | *ω*ₙ |
| \|*ρ* − *M*\| < 0.01 pixels and *d* ≥ *ω*ₙ | *RZ₃₂(max(Ω* × 0.3333333432674408, *RZ₃₂(ω*ₙ − *Ω* × 0.019999999552965164))) |

For either angle result, a value strictly greater than 6.283185307179586 radians is replaced
by *RZ₃₂* of that value minus 6.283185307179586, once, not by an unrestricted modulo.
The zoom duration *D* is the smallest positive integer frame count at which the completion
condition holds. There is no rounding of *D* into ticks: the lifetime starts at the tick
number held by that particular frame. In a freeze, several advances can have that same tick
number. With finite inputs that never satisfy the completion condition, *D* is infinite:
for example a zero angular speed keeps the initial angle and never completes zoom.

## Constants

| Name (ours) | Value | Unit | Notes |
|---|---|---|---|
| Radar map width | 140 | pixels | claim 5; fixed by the original, not taken from the sidebar art |
| Radar map height | 108 | pixels | claim 5; fixed by the original, not taken from the sidebar art |
| Radar points per cell | 2 | points, side by side | claim 4 |
| Gap darkening | ½ | factor per colour channel, truncated | claim 6 |
| Shroud colour | (0, 0, 0) | 8-bit triple: red, green, blue, each 0 to 255 | claim 6 |
| Resource colour without sprite | (170, 170, 130) | 8-bit triple (0 to 255 per channel) | claim 9, low confidence |
| Terrain-object cell colour | (200, 200, 160) | 8-bit triple (0 to 255 per channel) | claim 9, low confidence |
| Fallback terrain colour | (60, 60, 60) | 8-bit triple (0 to 255 per channel) | claim 9: a cell whose tile image has no tile radar colour for its sub-tile; low confidence |
| Theater brightness *f*, snow theater | 0.8 | single-precision factor (stored value 0.800000011920929) | claim 9 |
| Theater brightness *f*, every other theater | 1 | single-precision factor | claim 9 |
| Overlay positions with image frame 1 | 74 to 99 and 205 to 230 | position in the overlay type list, counted from 0 | claim 9, table T1; low confidence |
| Overlay position treated as no overlay | 239 | position in the overlay type list, counted from 0 | claim 9, table T1; low confidence |
| Overlay positions with green and blue exchanged | 127 to 138 and 147 to 158 | position in the overlay type list, counted from 0 | claim 9, table T1; low confidence |
| Half-step added to the terrain mean | ½ | 8-bit channel value (added before truncation) | F6 |
| Flash frame time, absent | 7 | ticks | Import mapping |
| Combat flash time, absent | 21 | ticks | Import mapping |
| Zoom minimum-radius tolerance | 0.01 | pixels, strict | claim 14, F9 |
| Zoom angular-speed floor factor | 0.3333333432674408 | dimensionless | F9; single-precision constant |
| Zoom angular deceleration factor | 0.019999999552965164 | dimensionless per drawn frame | F9; single-precision constant |

## State and ordering

Each recheck (claim 2) sets the house's radar to what claim 1 says at that moment. The table lists
the transitions that the events of claim 2 cause.

| State of house *H* | Event | Next state and effect |
|---|---|---|
| radar | at the recheck after an event, claim 1 is false: an outage is running, or the free-radar flag is not set and one of these holds: power is low, no building qualifies, the first qualifying building is locked or being erased | no radar; radar-off sound; panel closes |
| radar | at the recheck, claim 1 is true | radar stays |
| no radar | at the recheck after an event, claim 1 is true (outage over, power restored, a radar building switched on, a lock over, a qualifying building becoming the first) | radar; radar-on sound; panel opens |
| no radar | at the recheck, claim 1 is false | no radar stays |
| any | *H* is defeated (S-0414, claim 5) | radar on in the tick of the defeat (panel opens and the radar-on sound plays if it was closed, claim 3); no recheck afterwards |

An accepted switch-off or switch-on is a confirmed recheck cause. An electromagnetic lock
starting causes a recheck in our engine only as claim 2's provisional choice until R2 settles
that behaviour; a lock ending is a known cause. Rechecks run in the houses' part of the tick
(claim 2), without seeing surrender or defeat destruction in that same house update; defeat's
forced radar-on effect nevertheless applies immediately (S-0414 claim 16). The terrain, shroud and gap colours follow the cells' states at the time of each drawn frame. Objects
are drawn at their listed pixels (claim 8): a pixel change that happens in a turn shows from the
next tick's drawn frames on. The order of objects at one pixel is claim 8's.

Radar-event zoom progresses with drawn frames, including hidden frames without radar.
Its post-zoom tail progresses with ticks (claims 14 and 15). A frame that ends zoom starts
the tail at its current tick number and can already show the completed square, without
any intervening tick during a freeze.

## Edge cases and quirks

- **`quirks.radar_first_building_decides`** (default on; this spec owns the switch, S-0405 claim 12
  and S-0409 point to it). Only the first qualifying radar building
  is looked at: when it is under an electromagnetic lock or being erased, the house has no radar even
  if another radar building is working. Off: the house has radar when any qualifying radar building
  is neither locked nor being erased.
- **`quirks.overlay_list_position_rules`** (default on; low confidence). Claim 9's overlay colours
  depend on the overlay type's fixed position in the overlay type list, counted from 0 in the order
  the types are registered (S-0004), as table T1 gives. Off: every overlay uses its cell's own
  image frame, its colour as stored, and an overlay at position 239 colours its cell like any
  other overlay. A mod that reorders or extends the overlay list would want it off.

  **T1. Overlay colour by list position** (switch on). Rows 1 to 3 apply to overlay types
  that are not resources; row 4 applies to every overlay type, a resource included. A resource
  overlay type at any other position takes the cell's own image frame, colour as stored.

  | Position of the overlay type | Image frame used | Colour |
  |---|---|---|
  | 74 to 99, 205 to 230 | 1 | as stored |
  | 127 to 138, 147 to 158 | the cell's own | green and blue channels exchanged |
  | any other | the cell's own | as stored |
  | 239 (every overlay type) | none: the cell counts as having no overlay | the tile colour shows |
- **`quirks.radar_pixel_cell_shift`** (default on; whether the project keeps a switch is the
  lead's call, Questions for the project lead). The cell that a radar pixel stands for in the
  shroud, gap and object tests is the one F3 gives, which at scale 1 is not the cell whose point
  colour the pixel shows: the pixel at the right-hand point of cell (*x*, *y*) stands for cell
  (*x* + 1, *y*), and an object at the centre of cell (*x*, *y*) is tested on (*x* + 1, *y* + 1)
  (claims 6 and 8). Off: the cell shown at pixel (*p*, *q*) is the cell that covers the radar point
  (⌊*p* / *s*⌋, ⌊*q* / *s*⌋) of F1, with *p* / *s* and *q* / *s* formed as in F3 (the single-precision *s*, the
  quotient in double precision under round toward zero, then truncated; *p* and *q* are not
  negative, so truncation and ⌊ ⌋ agree; F6's rounding of the bounds to single precision is not applied here, and
  the two forms can differ only for a quotient within single-precision rounding of an integer).
  By F1 that is the cell (*x*, *y*) with *x* + *y* = ⌊*q* / *s*⌋ + *b* and *x* − *y* equal to
  whichever of ⌊*p* / *s*⌋ − *a* and ⌊*p* / *s*⌋ − *a* − 1 has the same parity as
  ⌊*q* / *s*⌋ + *b*. This alternative is ours, not the original's, so it has no scenario. It
  changes only which cells' shroud, gap and object tests apply to a pixel. It does not make an
  object be tested on the cell it stands on: F4 puts an object at the centre of cell (*x*, *y*) on
  point row *v* + 1, so with the switch off that object is tested on cell (*x*, *y* + 1) instead
  of (*x* + 1, *y* + 1).
- **Shared negative-height pair choice** (claim 6). S-0110 claim 8 owns
  `quirks.shroud_negative_odd_pair` (default on). Radar shroud and friendly-gap tests share
  its original and alternative candidate pairs, including the precedence of the direct-cell
  test under `quirks.shroud_on_flat_grid` off. This is not a separate radar switch.
  Backing and confidence are claim 6's; R4 G tests the radar consequences.
- **Shared superweapon list-position choice** (claim 12). The default and alternative of
  `quirks.superweapon_kind_as_list_position` are shared with S-0513 claim 8, not a separate
  radar option. On: C1's fixed list positions choose offers even after a list reorder.
  Off: the selected type's actual kind chooses them. R12 D tests the difference.
- **Insignificant neutral objects.** Insignificant objects of passive countries are hidden unless
  radar-visible (claim 7); this is the original's design and needs no switch.
- **Campaign-only behaviour** (out of scope): in a campaign mission the original also requires some
  buildings to have been discovered before they give radar, and discovers objects by the shroud
  test.

## Import mapping

| User data | Feeds | Form | Absent |
|---|---|---|---|
| Rules, `[Colors]`, each definition entry | house display RGB consumed by claim 8, via S-0103 claims 4–6, 10 and 15 | up to three decimal integers, stored modulo 256 as hue, saturation and value; name lookup and lobby selection as S-0103 | missing components are 0; an empty entry creates no definition, not a separate radar fallback |
| Selected house colour definition | common colour of buildings, infantry, vehicles and aircraft (claim 8) | S-0103 claim 15's setup-time display RGB, packed by Terms *radar colour*; no separate radar selector | no independent radar-colour default; use the house's selected definition |
| Map terrain height and tile slope shape, S-0009 claim 7 and S-0010 claim 6 | cell-centre surface height for both radar tests (claim 6) | signed integer height level and imported slope shape; surface height in integer leptons under S-0106 claims 2 and 3 | inherited from those specs; no separate radar-height key or default |
| Friendly gap-field coverage, S-0409 claim 11 | whether each candidate is covered for claim 6 | coverage of each cell by at least one friendly field; same signed-height candidates as S-0110 claim 8 | no coverage without a friendly field; no separate radar-gap key |
| Rules, building type section, `Radar` | radar flag (claim 1) | boolean | no |
| Map, `[Basic]`, `FreeRadar` | free radar (claim 1) | boolean | no |
| Rules, infantry, vehicle, aircraft or building type section, `RadarInvisible` | radar-invisible (claim 7) | boolean | no |
| Rules, infantry, vehicle, aircraft or building type section, `Insignificant` | insignificant (claim 7) | boolean | no |
| Rules, infantry, vehicle, aircraft or building type section, `Invisible` | invisible (claim 7) | boolean | no |
| Rules, infantry, vehicle, aircraft or building type section, `RadarVisible` | radar-visible (claim 7) | boolean | no |
| Rules, `[General]`, `FlashFrameTime` | flash frame time *F* (claim 10) | integer, ticks | 7 (engine default) |
| Rules, `[General]`, `RadarCombatFlashTime` | combat flash time *C* (claims 10 and 16) | integer, ticks | 21 (engine default) |
| Rules, `[General]`, `Radar` + `EventSpeed` | zoom contraction speed *S* (F9) | floating number or percent, stored single precision; pixels per drawn frame | 1 pixel per drawn frame |
| Rules, `[General]`, `Radar` + `EventMinRadius` | minimum zoom radius *M* (F9) | integer, pixels | 5 pixels |
| Rules, `[General]`, `Radar` + `EventRotationSpeed` | initial angular speed *Ω* (F9) | floating number or percent, stored single precision; radians per drawn frame | 0.10000000149011612 radians per drawn frame |
| Rules, `[AudioVisual]`, `RadarOn`, `RadarOff` | radar-on and radar-off sounds (claim 3) | sound name | none |
| Rules, country section, `MultiplayPassive` | passive country (claim 7) | boolean | no |
| Art, building image-name section and type-id section, `Foundation` | foundation rectangle dimensions for F8 (claim 8); occupied-cell shape is not used | named value, case-insensitive, text cut to 31 characters; vocabulary and section precedence as S-0108 Import mapping | `1x1`; unrecognised words also give `1x1` |

In the three zoom-key rows, join the quoted prefix and suffix without spaces or the plus
sign to obtain the data-file key. Their absent values are fresh-session engine defaults.
A missing key in a later rules layer keeps the value already in force (S-0006). Parsing of
the floating number or percent follows S-0003, with narrowing under S-0205.
The zoom-field defaults have backing `measurable` (R13 B), confidence high.

Radar cursors use the cursor sprite and palette imported by S-0214's Import mapping.
Their frame assignments, miniature substitutions and timing are engine constants, not
rules or art settings; no additional cursor data file or key is imported here.

There is no imported radar-discovery flag. Claim 7 reads the per-house discovery mark produced
by S-0409, separately from the object's owner, position and sight fields.

Colour-definition parsing and selection inherit S-0103 claims 4, 5 and 10's backing.
There is no additional building or nonbuilding colour import. R14 tests their shared consumption.

The height and coverage rows inherit their owning specs' import mappings, backing and
confidence; R4 F and G test radar consumption. The shared pair switch is an engine option,
not a data-file key, and adds no imported default.

Except for those delegated rows, the colour-definition rows delegated to S-0103 and the three zoom fields tested by R13 B, the absent-key defaults in this table
are `unmeasured` here: the scenarios use supplied data
rather than removing each key independently. Confidence: medium. The foundation vocabulary,
parsing and its defaults inherit S-0108's backing rather than claiming a separate radar test.

## Measurement scenarios

**Common setup.** The glossary's *measurement setup*; a skirmish with one human player and one
enemy bystander computer player (scenarios that need an allied or a second one say so) on a
purpose-made map, fog of war off, game speed index 2, 800 × 600 pixels; screenshots of the radar
panel and a *recorder* for tick numbers and explicitly named state readings. No automated
external game controller, engine add-on or data mod is active; only the glossary's scripted
input, recorders and explicitly named test data are allowed. The observed area is the test objects, routes and cells
of each part; the glossary's bystander void rule applies. One valid run per case. A part that
cannot reach its distinguishing states is recorded as inconclusive, not as confirmation.

- **R1 (claims 1 to 3).** The human player owns a power plant and a stock radar building whose
  power drain is not 0 (map data). Steps, by scripted input: (a) note the panel at the start,
  (b) switch the radar building off with the power switch; (c) switch it on; (d) build buildings
  until power is low; (e) sell a power-draining building to restore power; (f) sell the radar
  building; (g) place and build another radar building (the house gains a building). No spare
  building sale or other intervening cause is needed at (b) and (c): accepted switch changes
  themselves request the recheck. A second map
  starts a radar outage of the human house with a radar-outage trigger action at a known tick and
  ends it at another known tick (a trigger action, because the computer player's firing of a
  weather storm is not under the scenario's control; a repeat with a weather storm fired at the
  human player is qualitative only). A third map has the map's free-radar flag set and no radar
  building. Observable: whether the radar map is shown after each step, the tick on which it
  changes (recorder), the sound played and the panel's animation at each change. Expected: shown
  at (a), after (c), at (e), at (g) and with free radar; not shown after (b), at (d), at (f) and
  during the outage; at (g) shown from the first house update after the placement, before the
  build-up ends (a building in build-up counts, claim 1). Each change to shown comes with the
  radar-on sound and the opening animation, and each change to not shown with the radar-off sound
  and the closing animation. Falsified if any of these differs (at (g) in particular: radar only
  once the build-up ends, which revises claim 1's build-up rule, or not at all), or if a change
  has no sound or the other sound. Timing (claim 2): the panel changes on the tick of *H*'s first
  house update (S-0203) after each known cause (the accepted switch changes at (b) and (c), a
  power change at (d) and (e), the sale at (f), the placement at (g), the outage's start and end). Falsified if, for
  one of these causes, the panel changes on another tick.
- **R2 (claim 1, first building).** Named test data: the human player owns two radar buildings
  (map data, the first placed first), a spare building with no power output, no power drain and no
  radar flag (map data), and a human test vehicle whose weapon applies the electromagnetic lock.
  The vehicle is given an attack order with force-fire held (scripted input, S-0214 claim 6) on
  the first radar building, and the next tick the human starts selling the spare building (a known
  event of claim 2, so the house is rechecked while the lock runs; the lock must still run at that
  recheck, otherwise the run is void and repeated). No computer player is involved, and the
  bystander computer player only keeps the match running. Observable: whether the radar map is
  shown, and the tick it changes. Expected: no radar from the recheck of the sale until the lock
  ends, and radar again from the recheck after the lock's end (a known event). A repeat with the
  order on the second radar building (and the same sale) keeps radar throughout. A variant builds
  the second radar building during play, so that it is certainly the later one owned. Falsified
  if: radar stays at the recheck of the sale while the first is locked (that is the switch turned
  off), or is lost when only the second is locked, or returns before the lock's end. Timing: if
  radar was still on before the sale recheck, it switches off in *H*'s first house update after
  the sale starts. If lock start already switched it
  off, the sale must leave it off and no new off transition is expected. Restoration must occur
  at the first house update after lock end in either case; a later restoration falsifies the
  timing. Record any lock-start transition to settle claim 2's open question; an earlier off
  transition at lock start does not falsify the sale recheck.
- **R3 (claims 4, 5 and 6).** Three maps with usable areas of different aspect ratios (wide, tall,
  square). Part A (mapping, size and pixels): observable: the size and position of the radar
  image in the panel, and the outline of the map's cells. Expected: the image fills 140 pixels
  across or 108 down, as F2 gives, centred, the map is shown in battlefield orientation. In each
  map a human vehicle stands on a known cell, and its pixel in the image matches F4, and a lone
  explored cell in shroud lights the pixels whose F3 cell it is; the vehicle at a cell's centre
  lies on point row *v* + 1. Falsified if: another size, another orientation, or pixels off by one
  or more from F3 and F4.
  Part B: the radar map's pixels outside the image, on both sides of the image, show the panel's
  own background (the same as with radar off); falsified if they are black, terrain or anything
  else.
  Part C (claim 4, low confidence): a map whose local area is a rectangle at a corner of a large
  map and another that is placed so that its leftmost covered column is not 0 (the unusual
  case of claim 4); observable: the outline of the shown cells and the image size. Expected: the
  outline is the cell mapping of F1 and F3, with *W* of F1 where each row starts at column 0.
  Falsified if the shown cells are shifted so that the leftmost covered column is 0, or if the
  image size is not that of F2 with F1's *W*. Where the second map's result disagrees with F1's
  *W*, record it and revise claim 4.
  Part D (claim 5, the mean of F6): a map whose point grid gives a scale below 1 that is not a
  power of two (for example *W* = 210, so *s* = 2/3 and each pixel spans 1.5 points), with terrain
  cells of two test tiles whose tile radar colours differ strongly (named test data, S-0010) laid
  in alternating columns and rows, chosen so that no expected mean lies within 0.01 of an exact
  half. Observable: the pixel colours, as 8-bit-precision channel values read through the radar
  colour conversion. Expected: each pixel equals F6's mean for the point colours of claim 9, then
  the conversion of Terms, *radar colour*; in particular the pixels over a colour boundary are
  in-between values weighted by overlap. Falsified if a boundary pixel shows one of the two
  colours alone, or an unweighted mean of the covered points, or a channel differs from F6 by one
  or more steps after the conversion. Pixels whose mean lies within 10⁻⁶ of an exact half are not
  measured (Open questions).
  Part E (the margin of claim 5, low confidence): in the wide map, the image height is the smaller
  of the two limits, and both sides of the *N* × *s*₀ = 108 test are checked with two maps whose
  point grids differ by one row. Falsified if the other limit decides.
  Part F (claim 6, an edge pixel whose cell is not a usable cell; low confidence): at scale 1,
  with the cells of the rightmost usable column and of the bottom rows explored, the colour of the
  radar pixels at the right-hand points of the rightmost cells and at the lowest rows. Expected:
  the terrain colour of claim 9 (not black), as claim 6 states. Falsified if they are black.
- **R4 (claim 6).** The human player owns a powered gap generator in explored ground and has an
  unexplored area beside it. Expected: the gap generator's field is drawn at half brightness on the
  radar map (it covers nothing for its owner, S-0409), unexplored cells are black, explored cells
  show terrain; where the field reaches over unexplored cells, the radar shows darkened terrain
  there, not black. Observable: pixel colours of the radar map. Falsified if: the field is not darkened, the shroud is
  not black, or the field is black over unexplored cells. Part B: an allied computer player's gap
  generator over explored ground darkens the same way for the human player, and an enemy's does
  not. Falsified if the allied field is not darkened, or the enemy's is. Part C: after the human house is defeated (as R8), a gap field of any house darkens.
  Falsified if not. Part D: pixel channel values, one explored terrain pixel inside a gap field and its twin
  outside it over the same flat ground, at a scale of 2 or more, with 5, 6 and 5 bits for red,
  green and blue (Terms, *radar colour*); falsified if the darkened channel values are not ⌊*c* / 2⌋
  of the plain ones. Part E (claim 6, pixel or cell colour): a gap field over a boundary between two
  terrain tiles of strongly different tile radar colours, at a scale below 1 that is not a power of two
  (as R3 part D), so that a pixel's footprint straddles the boundary. Expected: the darkened pixel
  is half of the pixel's mean colour (F6), channel by channel. Falsified if it is half of the point
  colour of the cell shown at the pixel (claim 6 would then change).
  Part F (surface-height projection): at scale 1 with no radar objects at the observed pixels,
  choose pixels whose F3 cells are flat at levels 2 and 3, edge slopes at level 2, and valley
  slopes at level 2. Confirm each loaded slope shape and its centre height using S-0106.
  Record the explored states and friendly-gap counts of S-0110's candidate cells with a
  read-only recorder. Move a human scout and place or switch own gap generators to reach, for odd *z*,
  each of the four explored-state combinations and each of the four friendly-gap combinations,
  use separate runs if necessary. Expected: with no friendly field, either explored candidate
  prevents black; with a friendly field in only one candidate, there is no darkening; with
  fields in both, darkened terrain wins regardless of exploration. For even *z*, the one
  candidate alone decides. The level-2 valley centre is at level 3, so it uses two candidates,
  unlike a flat level-2 cell; a level-2 edge centre is half a level higher but still has *z* = 2.
  Falsified by any pixel disagreeing with claim 6 for its recorded states, especially a valley
  pixel using the level-2 single candidate. Unreached combinations remain unmeasured.
  Part G (negative heights; Q-0480): named test maps with flat test ground at levels −1,
  −2 and −3, no bridge, radar available and no radar objects at the observed pixels.
  Keep non-black terrain whose halved radar colour is also non-black. Select a pixel whose
  F3 cell is *c*, recording that cell and its centre height rather than inferring it from
  terrain artwork. Let *c* + *j* mean the cell (*c*<sub>x</sub> + *j*, *c*<sub>y</sub> + *j*).
  Move scouts and place, move or switch powered own gap generators to reach the states below.
  Use separate runs if needed, with a read-only recorder for exploration and friendly coverage
  of *c* − 1, *c* and *c* + 1. Capture after the radar pixel refreshes. One valid run per row,
  with both shared point-test switches on in our engine. The original supplies their default
  behaviour. No recorder may write a state. An unreached row is inconclusive.

  | Centre height and quotient *z* | Explored cells among the three | Friendly-covered cells among the three | Expected radar pixel |
  |---|---|---|---|
  | −103 leptons, 0 | *c* only | none | ordinary terrain |
  | −103 leptons, 0 | *c* + 1 only | *c* only | darkened terrain |
  | −207 leptons, −1 | *c* + 1 only | none | black |
  | −207 leptons, −1 | *c* + 1 only | *c* − 1 only | black |
  | −207 leptons, −1 | *c* + 1 only | *c* only | black |
  | −207 leptons, −1 | *c* + 1 only | *c* − 1 and *c* | darkened terrain |
  | −207 leptons, −1 | *c* − 1 only | none | ordinary terrain |
  | −207 leptons, −1 | *c* only | none | ordinary terrain |
  | −311 leptons, −2 | *c* only | none | black |
  | −311 leptons, −2 | *c* + 1 only | none | ordinary terrain |
  | −311 leptons, −2 | *c* only | *c* only | black |
  | −311 leptons, −2 | *c* only | *c* + 1 only | darkened terrain |

  Any differing pixel in a valid row falsifies claim 6. The −207-lepton rows distinguish
  the odd-negative pair and the requirement for both cells to have coverage, including
  darkening over shroud. Repeat its both-covered row with separate friendly fields supplying
  the two cells, expecting the same darkened terrain. The −103 and −311 controls distinguish
  truncation toward zero from floor and rule out a radar-only clamp to height 0.
  Replay the −207-lepton both-covered row on our engine with the flat-grid switch on and
  `quirks.shroud_negative_odd_pair` off: expected ordinary terrain, because *c* + 1 is explored
  but not friendly-covered. With the pair switch on and the flat-grid switch off, expected
  darkened terrain from *c* alone. These replays test our alternatives, not the oracle.
  S-0110 claim 8 also provides a no-field radar sub-test in SH10. No row confirms every
  possible negative height or a boundary candidate outside the legal map.
- **R5 (claims 7 and 8).** Test map with two computer players besides the human: *E*₁ (the
  bystander, an enemy) and *E*₂ (a second computer player, an enemy at the start and allied to the
  human later where a part says so); part G adds a third, *E*₃. The houses have house colours that
  differ clearly (map data). Every ordering part below puts the objects in explored ground, on one radar pixel (the
  stored positions of the vehicles stand in neighbouring cells that F4 maps to one pixel, which
  needs a map large enough that the scale is below 1), and the vehicles arrive one after the
  other.
  Part A (the order of arrival). (i) Two enemy vehicles of different houses, one of *E*₁ and one
  of *E*₂, arrive one after the other, and a repeat in the opposite order. Expected: the pixel
  shows the colour of the one that arrived first. (ii) Two human vehicles, *P*₁ and *P*₂, arrive
  one after the other; both are in the human house colour, so the own order is made visible by the
  flash of claim 10: the override section gives the combat flash time a long value (named test
  data) and, before the later arrival, another human vehicle hurts the vehicle named for the run
  with force-fire (scripted input, as in R2), so that its radar flash countdown runs while the
  later one arrives and afterwards. Runs: (1) *P*₁ first, *P*₂ second, *P*₁ hurt; (2) the same
  order, *P*₂ hurt; (3) *P*₂ first, *P*₁ second, *P*₂ hurt. Expected: (1) the pixel does not
  alternate (it shows *P*₂, the later arrival); (2) it alternates between the human colour and
  its inverse (it shows *P*₂, which flashes); (3) it does not alternate (it shows *P*₁, the later
  arrival, which is not hurt). Falsified if: the order of any (i) run differs, or the pixel
  alternates in (1) or (3), or does not alternate in (2).
  (iii) An own vehicle and an enemy vehicle of a clearly different house colour share a pixel,
  repeat in both arrival orders. Expected: the own colour in both. The enemy colour in either
  run falsifies own-object priority.
  Further objects, each on its own pixel in explored ground at scale 1 or more: an enemy vehicle
  of a type made radar-invisible by the override section; an insignificant neutral object (a
  building of a neutral house, of a type made insignificant by the override section); an enemy
  vehicle in shroud. Observable: the colour of each pixel. Expected: none of the three is shown,
  and the same radar-invisible vehicle is shown after the human player has an alliance with its
  owner (the vehicle is *E*₂'s, and the alliance is made by scripted input, S-0414, claims 12 and
  13). Falsified if any differs.
  Part B (arrival is not changed by the draw-time tests): a radar-invisible vehicle of *E*₂ stands
  at a pixel, a normal vehicle of *E*₁ arrives at that pixel later, and then the human player
  allies *E*₂ (by scripted input, S-0414, claims 12 and 13). Expected: before the alliance the
  pixel shows *E*₁'s colour (the invisible one is not shown) and after it *E*₂'s colour (it kept
  the earlier arrival while hidden). Falsified if it shows *E*₁'s colour after the alliance.
  Part C (same tick): two enemy vehicles, one of *E*₁ and one of *E*₂, arrive at one pixel in the
  same tick, placed so that the order of their turns (S-0203) is known, and a repeat with the
  order swapped; likewise two human vehicles, with the flash marker of part A (ii) on the one that
  is hurt, in both orders of the turns. Expected: of the enemy vehicles the one whose turn runs
  earlier is shown, and of the human vehicles the one whose turn runs later (the pixel alternates
  when the later one is the hurt one). Falsified if either is the other way round (that settles
  the low-confidence same-tick results of claim 8).
  Part D: an insignificant radar object without an owner is not shown: `unmeasured`, because no
  skirmish setup is known that creates an ownerless radar object (as in claim 8).
  Part G (the exceptions to "insignificant", claim 7). Types are made insignificant, and where
  stated radar-visible, by the override section (named test data). Each object is on its own pixel
  in explored ground at scale 1 or more. Objects: (i) a building of the neutral house (map data)
  of a type that is insignificant and radar-visible, (ii) a building of the neutral house of a
  type that is insignificant and not radar-visible, (iii) a vehicle of the bystander computer
  player *E*₁ of a type that is insignificant and not radar-visible, (iv) the human player's own
  vehicle of such a type, (v) a vehicle of such a type of a third computer player *E*₃ that is a
  *passive house*, named as a test object as S-0414 (scenario V3) does: the override section marks
  *E*₃'s country passive for multiplayer, and *E*₃ owns nothing else. Observable: the colour of
  each object's pixel. Expected: (i) shown in the neutral house's colour, (ii) not shown, (iii)
  shown in *E*₁'s house colour, (iv) shown in the human house colour, (v) not shown. Falsified
  when (i), (iii) or (iv) is not shown (an exception does not exist as stated) or when (ii) or (v)
  is shown (the passive-country test or the radar-visible flag differs).
  Part E (only radar objects are listed, claim 7): on explored ground at scale 1 or more, a lone
  tree, a smudge, an animation playing over a cell, a projectile in flight and an overlay each, one
  at a time and each without any radar object in its cell. Observable: the pixel colours of those
  cells. Expected: each shows its cell's terrain colour of claim 9 (for the overlay, its overlay
  colour), never the neutral object colour nor a house colour. Falsified if any of them shows an
  object colour.
  Part F (claim 8, the listed pixel and the cell tested; low confidence): on a map large enough
  that the scale is 1 or more, a human vehicle drives in a straight line across a pixel boundary
  at a known speed, with every drawn frame captured and tagged with its tick (recorder), and the
  tick in which its stored position (recorder) first maps to the new pixel by F4 is noted.
  Expected: the new pixel shows the vehicle's colour in the drawn frames of the next tick on, not
  in the drawn frames of the tick of the crossing, and the old pixel stops showing it at the same
  drawn frame. Falsified if the new pixel shows it in the drawn frames of the crossing tick (the
  object is then drawn at its current position, and claim 8's listing rule changes), or two ticks
  later. A second setup, at scale 1: an enemy vehicle standing at the centre of a cell *C* in
  explored ground, with the diagonal neighbour (*x* + 1, *y* + 1) shrouded and *C* not, then the
  reverse. Expected: hidden in both. In the first setup its position passes the listing shroud
  test but the diagonal cell fails the draw-time test; in the reverse setup its position fails
  the listing test already, so revealing the diagonal cell cannot make it shown. A control with
  both cells explored shows it. Falsified if either mixed setup shows it or the control hides it.
  Record both cell states and wait for a start-of-turn evaluation before each capture.
- **R6 (claim 9).** Screenshots of the radar map, read as pixel colours at a scale of 2 or more (a
  small usable area), at pixels whose footprint lies inside one cell, so that no mean mixes
  colours; the expected point colours are computed from claim 9. Part A (tile colour, brightness
  and halving): flat ground of a test tile whose tile cells have named tile radar colours, in the snow
  theater and in each other theater. Expected: each channel is ⌊trunc(*c* · *f*) / 2⌋ with *f* the
  theater brightness of the Constants (0.8 for snow, 1 otherwise), then the conversion of Terms,
  *radar colour*; so with the same tile colours, the snow theater is never lighter than the others
  in any channel. Falsified if the colours differ by one or more steps from this,
  if the second tile radar colour is the one shown, or if the factor differs per theater from the
  Constants. Part B (other cases, one cell each, in a theater whose brightness is 1): ore and gems,
  a high-bridge cell, a low-bridge cell, a wall, a lone tree, a resource whose type has no sprite
  (override section), and a tile cell whose sub-tile has no tile radar colour (a test tile with a
  missing cell). Expected: each shows the case of claim 9: the tree the pale yellow, the imageless
  resource the grey-yellow, the colourless tile cell the dark grey, none of them halved; the others
  as the overlay rows or the bridge row give. Falsified if one differs, or if a halved value shows
  for a non-tile case. Part C (order of cases): a tree standing on a resource cell, and a tree on a
  high-bridge cell. Expected: the pale yellow in both. Falsified if the resource or bridge colour
  shows. Part D (variant): named test
  files for a tile whose plain image and variant “a” have different first tile radar colours and
  whose plain-image tile-cell flag has the alternate-image mark clear. Place the tile on cells
  whose coordinates make the ordinary variant pattern of S-0010 claim 13 select both image 0
  and image 1; the alternate-image state is clear at map load. Expected: the colour of the image
  the cell shows (low confidence), and falsified if a cell selecting image 1 shows the plain
  image's colour. Part E (positions in the overlay
  type list, low confidence): overlay types at the list positions that table T1 of Edge cases names (also listed in Constants). An override section can only add types at the end of the
  list (glossary, *rules layer*), so the types are put at those positions by a loose copy of the
  rules file whose overlay type list places test types there (named test data, glossary
  *measurement setup*). Expected: as table T1 of Edge cases states, including the exchanged channels; a resource
  overlay type placed at a position of the first three ranges of T1 takes the cell's own image
  frame, its colour as stored, and an overlay at position 239 (a resource overlay included) shows
  the tile colour; falsified if not. The averaging is measured in R3 part D.
  Part F (the bridge case, claim 9): named test art gives the overlay types at list positions 24,
  25, 237 and 238, every overlay type that the low bridge's cells hold (its piece types, S-0202
  formula *Bridge piece type*, and its end types) and a test overlay type (at a position outside
  table T1) each a sprite whose image frames store triples (claim 17). Every channel value of these
  triples is a multiple of 8, and every two triples of these sprites differ in at least one channel
  value, so that they also differ at display precision (Terms, *radar colour*). The position-24
  sprite's image frame 0 has green and blue values that differ, and its triple with green and blue
  exchanged matches no other triple. Every cell of this part other than a high-bridge overlay's own
  cell has an overlay data value (glossary) of 2 or more that is an image frame of each of these
  sprites, so that its own image frame differs from image frames 0 and 1; a high-bridge overlay's
  own cell has the data value of an intact section state for its type (S-0511, Terms, *section
  state*), as the map's data stream gives it (S-0009 claim 13); where that value is 0, only the
  other marked cells separate image frame 0 from the cell's own image frame. In a theater whose
  brightness is 1, on flat ground, map-placed: one high bridge of each of the four types (the types
  at 25 and 238 mark west-running cells, S-0211 claim 15); a cell that a bridge of the position-237
  type and a bridge of the position-238 type both mark, in one map with the 237 overlay first in the
  map's overlay order and in a second map with the 238 overlay first; a marked cell that is not a
  bridge overlay's own cell and holds the test overlay; and a low bridge with all its cells, none
  marked by a high bridge. Observable: the radar pixel colour of each of these cells, read as in
  R16. Expected: every marked cell of all four bridges, the doubly marked cell in both maps and the
  marked cell with the test overlay show image frame 0 of the position-24 sprite, channels as
  stored. Each low-bridge cell shows the colour that the overlay rows give for its own overlay
  (table T1), never the position-24 colour. Then destroy the position-24 bridge by human force-fire:
  each of its formerly marked cells that no other intact high bridge marks shows the colour that the
  rows below the bridge row give for what the cell then holds (the tile colour when it holds no
  overlay); medium confidence, S-0211 claim 15 (d). Falsified if a marked cell shows its own
  overlay's colour, the colour of the sprite of the bridge that marked it (positions 25, 237 or
  238), the position-24 sprite's colour at the cell's own image frame or at another image frame,
  exchanged green and blue, if the doubly marked cell differs between the two maps, if a low-bridge
  cell shows the position-24 colour, or if a destroyed bridge's unmarked cell keeps it.
  Part G (terrain changes): in separate fully explored cells, destroy a lone tree by human
  force-fire, harvest a resource cell until its overlay disappears, and destroy a bridge by
  human force-fire. Capture every drawn frame and record the cell's current terrain and overlay
  state. No radar object may occupy the observed pixel. Expected: from the first drawn frame
  after each state change, the pixel equals claims 5 and 9 for the new state, not its earlier
  colour. A stale or otherwise differing colour falsifies the current-state terrain assumption.
- **R7 (claim 10).** Part A: a human vehicle is attacked by another human vehicle with force-fire
  (scripted input, as in R2, so no computer player's firing is involved); capture every drawn
  frame of the radar map. Stop firing after one nonlethal hit. Observable: the colour of the
  attacked vehicle's radar pixel, remaining flash countdown and tick number in each drawn frame
  (read-only recorder). Expected: while the countdown is positive, exactly F5's odd quotients
  invert each display-precision channel; all other ticks show the normal house colour. The
  remaining countdown follows claim 16: *C* − 1 in the first frame drawn after the hit.
  A differing channel, phase, countdown start or duration falsifies claim 10; merely alternating
  with the right period but the wrong phase does not pass. Part B: a
  human vehicle attacks an enemy vehicle that the map pre-places within weapon range; Expected:
  the enemy vehicle's pixel does not flash. Any inversion of that enemy pixel falsifies
  the other-house exclusion; part A separately tests own-object inversion and phase. Part C (a second part freezes the game while the vehicle flashes and
  captures drawn frames): expected, the colour of the frozen tick in every drawn frame; falsified
  if the colour alternates during the freeze. Part D (F5, negative frame time): the override
  section gives the flash frame time the value −7 in one run and 7 in another, with the same
  attack as part A; expected: the same phase in both runs (for a negative *F* the formula of F5
  applies, so the pixel alternates in runs of |*F*| ticks); falsified if they differ or the
  negative run never inverts. *F* = 0 has no scenario: the original fails there (F5).
- **R8 (claims 1 and 2, defeat).** The human player owns no radar building, the map has no free
  radar, and the human house is defeated (S-0414 scenario V2) while an enemy bystander computer
  house remains. No spy satellite, gap field or pending re-cover mark is present, so R8 isolates
  the ordinary defeat reveal; S-0409 owns the exceptions. Named test data: a test rules file lengthens the end-delay field of S-0414
  (claim 8) enough to capture the panel opening and several later drawn frames. The original ends
  the game at the human's defeat even with the computer house still alive (S-0414, claim 6), so
  all observations are taken within that delay, before the result screen. Observable: the radar
  map in the drawn frames from the defeat tick until the game is over, with the recorder, and
  the sound and the panel's animation at the defeat. Expected: radar comes on in the defeat tick
  with the radar-on sound and opening animation, the whole map is revealed, and the map stays
  shown once the panel opens throughout the remaining end delay. A repeat with a radar building
  and a radar outage that the radar-outage trigger action starts a few ticks before the defeat
  (so that it still runs at the defeat; a weather storm is not used, as in R1) shows the same.
  Falsified if: no radar at the defeat, or radar lost again within the end delay. Our engine's
  longer observation period, while the remaining hostile sides fight on (S-0414, claim 6), is a
  documented departure, not something this run can measure.
- **R9 (claim 7, own and not-owned cases; low-confidence tests).** Observable (all parts): whether
  the object's radar pixel shows its house colour, and on which tick it first does. Part A:
  named test data gives a human-owned vehicle zero sight, no invisibility or insignificance,
  and places it by a trigger in an isolated, flat, unexplored usable test cell, with free radar on.
  No allied or own object can reveal that cell before the observation. Record the discovery
  mark as well as the panel. Expected: placement sets the mark (S-0409 claim 20), and the vehicle
  is listed from its next start-of-turn evaluation while its cell remains unexplored; no scout
  or later reveal is needed. A repeat with map placement, and another with factory release,
  likewise need no scout to set the mark. In a further run, reveal and then re-cover the
  trigger-placed vehicle's cell: its own radar listing remains. Falsified if the mark stays
  clear after placement finishes in usable ground, the vehicle waits for a reveal before
  being listed, or re-covering alone removes its listing. This tests a set mark regardless
  of shroud, not an ownership bypass: the separate clear-mark predicate of claim 7 cannot be
  isolated here because cell placement already sets the mark. Discovery on placement or
  factory release, and selection among objects sharing a cell, belong to S-0409 claim 20,
  not additional radar tests. Part B: an own vehicle inside a
  transport, and a vehicle of a type with the invisible flag, are not shown. Part C: an enemy vehicle
  that is cloaked, one that is underground (the special-abilities specs' states), and
  one that has the radar-invisible veterancy ability, each in explored ground. Expected for C
  (hypothesis, low confidence): none is shown. Falsified if: A or B differ; for C, any is shown
  (that records the original's behaviour and revises claim 7's confidence, not the other parts).
  For the fully cloaked control in C, *H* has no sensor coverage on its cell.
  Part D: place a stationary fully cloaked vehicle of an enemy house in fully explored water,
  with its radar pixel's tested cell also explored and no competing radar object. Give the
  human house *H* free radar. Compare no sensors, only an ally's sensor coverage, and *H*'s own
  sensor coverage, using stock sensor vessels at a distance that does not cause adjacency
  uncloaking. Repeat with the cloaked vehicle's owner mutually allied with *H*, and with a
  discovered vehicle of *H*. Record cloak state, coverage by house and radar pixels after
  listing stabilises. Expected: both foreign vehicles are absent without *H*'s own coverage,
  including the allied-owner case and allied-sensor-only case. With *H*'s coverage they appear
  when all other tests pass. The owned discovered vehicle needs no sensors. Any contrary
  result with these conditions intact falsifies the corresponding requirement. A real uncloak
  during the test makes that run inconclusive. This supplements S-0516 CS9 part f and CS17.
- **R10 (claim 8, buildings; Q-0112).** Named test art gives separated own and enemy buildings
  foundation rectangles of 1 × 1, 2 × 2, 2 × 3, both 3 × 3 forms, and zero size. Place them on
  flat, fully explored ground with free radar and no competing radar objects. Use maps whose
  F2 scales are below 1, exactly 1 and above 1; choose additional maps on either side of a
  half-integer dimension-times-scale boundary. An own building is also placed near the image
  edge so that its F8 set is partly outside it. Observable: every radar pixel of each building's
  house colour, from screenshots after the objects are discovered and their listing is stable.
  Expected: exactly F8 translated by F4, clipped to the radar image. At scale 1 the 2 × 2 set
  has rows 1, 3, 1 pixels; both 3 × 3 forms have rows 1, 3, 5, 3, 1, despite differing occupied
  cells. At scales below 1 a dimension of 1 never shrinks below one, and other dimensions never
  below two. The zero-size foundation therefore has the same 1, 3, 1 rows as extents two and
  two. Each boundary follows F8's half-up size rule. Falsified by any missing or additional
  pixel, by a rectangular box or cell-centre-only pattern, or by differing sets for the two
  3 × 3 forms. For the edge building, no pixel outside the image is relocated to the edge,
  a relocated pixel falsifies the no-clamp rule. One valid run per map and foundation case.
- **R11 (claim 8, edge clamp).** An own aircraft flies out past the usable area's edge; an enemy
  aircraft likewise. Observable: the radar pixel of the aircraft. Expected: the own aircraft is shown
  on the nearest pixel of the image's edge; the enemy one is not shown outside the usable area.
  Falsified if: the own one vanishes or sits unclamped, or the enemy one is shown.


- **R12 (claims 12 and 13; Q-0277).** Common setup, free radar on, a fully opened panel,
  flat explored test cells and isolated own and enemy objects. Use scripted input and
  frame captures that include the pointer, with wall-clock timestamps; compare images
  with the user's imported cursor frames. Record the selection, offered action, target
  cell and object through a read-only recorder. One valid run per case; test file changes
  needed for an otherwise unreachable action are explicitly named in the record.
  Part A: empty selection over own objects and empty ground; a selected tank over open
  and blocked cells, an enemy in range and out of range, and shrouded ground; a harvester
  over resources, an engineer over a capturable enemy building, an infantry unit over a
  transport that admits entry, and sabotage and area-guard offers where reachable.
  Expected: exactly C1, with select, deploy, refused entry and other rejected actions
  giving frame 1, not their battlefield cursor. Test both settings of the first selected
  type's shroud-move permission using named test data. Repeat accepted move and attack
  with attack-move held, expecting 63–67. A different frame or a refused action gaining
  its battlefield image falsifies the corresponding rule.
  Part B: empty and nonempty selections in repair, sell, power, beacon and placement
  modes over the same cells. Expected: frame 1 without selection and the ordinary
  representative's radar offer with it, not the mode's battlefield image. Also hold
  route mode with a route-compatible selection and, if achievable, an incompatible one.
  Expected ordinary offer for the former, frame 1 for the latter. Unreached incompatible
  selections are inconclusive. Any differing offer falsifies the mode or route rule.
  Part C: own and enemy objects share a pixel on a large map whose scale is below 1.
  Arrange both arrival orders, and pairs of other houses' objects in both orders.
  Expected picked identity: other over own, and latest-arriving other object. Use two
  own objects and record earliest-arriving own identity too. A radar-invisible enemy
  (named type override), still listed in explored ground, is a control for picking
  without the draw-time tests. Record the target identity as well as the visible colour:
  a different identity or inability to pick the hidden listed control falsifies claim 12.
  At empty pixels check F3's cell, and at an object pixel check the cell from its current
  position, including a moving unit before its listing has caught up. A differing cell
  falsifies the coordinate rule. Repeat on slopes with the candidate explored states of
  R4 F to discriminate the centre-height shroud test.
  Part D: obtain each superweapon targeting mode of C1 in separate skirmishes using
  named test data that grants it and shortens its charge delay. Hover over revealed and
  shrouded empty cells, with and without a selection. Expected: the static frames listed
  in C1 for explicit offers and refusals. Teleport and force-shield targeting instead
  show the representative's ordinary radar offer with a selection, frame 1 without one.
  A different image or an animated single-frame miniature falsifies the row. These are cursor observations, not assertions
  that a click may fire a superweapon in shroud. Repeat with a named loose test rules file
  exchanging only the nuclear-strike and weather-storm types' list positions, keeping their
  kinds unchanged. With the shared switch on, targeting the actual nuclear-strike type at
  position 2 must show frame 514, and the actual weather-storm type at position 0 frame 513,
  with either selection state and either shroud state. Following actual kind instead falsifies
  the list-position rule. Replay on our engine with the switch off: expect 513 for nuclear
  strike and 514 for weather storm. This replay tests the alternative, not the oracle.
  Part E: capture ten advances of move, attack, enter, area guard and attack-move at
  speed indices 2 and 5. Expected ranges and wrapping are C1's, with S-0214 claim 22's
  real-time interval, not a tick-based interval. Move the pointer between battlefield
  and radar while preserving the same move kind: expected frame 31 on entering the
  battlefield and frame 42 on entering radar, with a fresh interval each time. Remaining
  within the radar must not restart the animation. Record the hot spot relative to the
  input pixel; expected full-canvas centre, or (0, 0) for the arrow. Hover in every panel
  margin: expected full-size frame 0. Wrong wrap length, phase reset, hot spot, speed
  dependence or margin frame falsifies claim 13 or claim 12's margin rule.

- **R13 (claims 14 and 15; Q-0331).** Common setup. Use elapsed-time triggers to request
  isolated radar events at known cells, with no other event of the same kind nearby; keep
  the bystander away. Capture every drawn frame and its tick number. Read the imported
  zoom fields and the event's radius, angle, zoom-completion state and lifetime start tick
  with a read-only recorder. Named test data is a map override of the three zoom fields.
  One valid run per case, with the following variants.
  Part A: free radar on, events near the image centre and near each edge on wide and tall
  maps. Expected initial radius is F9's maximum edge distance. Radius and angle in each
  displayed frame follow that frame's advance of F9; completion occurs at exactly *D*
  advances, including the angular deceleration after the radius reaches its minimum.
  A differing radius, angular increment or completion frame falsifies the relevant formula.
  Part B: use positive contraction and angular speeds with values on both sides of a
  completion comparison, and a second override with zero angular speed. Expected strict
  comparisons and *D* from F9; the zero-speed case keeps rotating-phase status without
  expiry for an observation interval exceeding the ordinary run's zoom plus tail. Any
  completion in that case, or completion on an equality rather than a strict comparison,
  falsifies F9. Unreached exact equalities are inconclusive. In separate fresh sessions,
  remove the three keys from all supplied rules layers using a named test rules file and
  named archive replacements; expected fields are the Import mapping defaults. This
  default-removal part tests those defaults separately from the supplied stock values.
  Any recorded field differing from its stated default falsifies that default.
  Part C: repeat A without any radar building or free radar. Expected the same *D* for the
  same image geometry and imported fields, with the tail starting at the completion
  frame's tick. Restore radar once midway through zoom and once after the tail expired:
  expected continued progress in the former, no resurrected event in the latter. Paused
  progress, restart on opening, or a surviving expired event falsifies claim 15. In another
  run start with radar on, switch its sole radar building off during zoom, and restore it
  before completion. Record every opening and closing frame as well as the hidden ones:
  each must advance F9 once. Any skipped or extra advance falsifies the transition-state
  cadence, independently of whether the square is visible.
  Part D: arrange S-0201's timed-freeze action during zoom, long enough that zoom can
  complete inside it. Expected each frozen drawn frame advances F9, the lifetime starts
  at the frozen tick number, and its remaining ticks do not decrease until ticks resume.
  No progress or tick-based zoom completion falsifies the frame cadence. Repeat at game
  speed indices 2 and 5: the frame count *D* is unchanged although real time differs.
  Part E: open the options menu midway through zoom and wait before closing it. Expected
  no advance during the stand-still, then resumption, not catch-up. Use S-0701 G3's
  repeated unit production or attacks as an audible control in separate runs with and
  without radar: suppressed announcements resume only after the observed zoom-completion
  tick plus that kind's tail and the next expiry-processing drawn frame. An accepted
  repeat during zoom, expiry measured from creation, or radar-dependent delay falsifies
  claims 14 or 15. S-0701 claim 28's proposed G7 covers the other suppression-table
  rows and its named cross-creator pairs, not every possible creator.

- **R14 (claim 8; Q-0417).** Common skirmish setup, test lighting as S-0103 defines it,
  functioning radar and a 5-6-5 display path captured losslessly without scaling or filtering.
  Build separated ordinary stock buildings, infantry, vehicles and a landed stock aircraft of
  the human house in explored ground. Keep them stationary, undisguised and unharmed, with no
  overlapping radar pixels. Named test data: two loose base-rules copies, used in separate games,
  changing only the definition selected by the human's lobby colour to invented HSV
  (0, 255, 255) and (170, 128, 200). Keep its name and position unchanged; remove these copies
  afterwards. A test-map trigger starts a storm and another changes a map-tint channel.
  Give the storm to the human house, so that its own storm does not impose a radar outage
  on it (S-0513 claim 15). Keep the radar available throughout the colour observations.
  Procedure: after listing stabilises, sample interior shown building pixels and the isolated
  pixels of each other kind, before and after each lighting change. Capture battlefield remap
  pixels too, confirming that the intended definition loaded and that later lighting changed.
  Observable: radar red, green and blue top bits, not screenshot low-bit expansion.
  Expected: every unflashed subject of the house has (31, 14, 7) packed channel values in the
  first game and (14, 29, 24) in the second, from S-0103 claim 15. They remain unchanged under
  later lighting. There is no second shade subtraction. One valid run per definition suffices.
  Falsified by any shown object's different channel tuple, a building/nonbuilding difference,
  or a lighting-driven change. A hidden, flashing or overlapping subject is inconclusive:
  do not infer its colour from the terrain or another object's pixel. S-0103 scenario PN
  independently tests the definition-to-RGB conversion.

- **R15 (claim 16; Q-3441).** Common setup. Named test data: an override section gives the
  combat flash time a long value (300 ticks, a test value) and defines the test types and
  weapons below. The test warheads affect allies, so a hit from the subject's own house is not
  stopped by S-0302 claim 8's ally rule. A read-only recorder logs, in every drawn frame, the
  tick number, each subject's remaining flash countdown (or that it is not running), its owner,
  health and reported hit results, and the radar map is captured in every drawn frame. Subjects
  are human objects in explored open ground. Unless a part says otherwise, hits come from a
  second human object by scripted force-fire, and a subject has had no hit before the part
  begins. Parts: (a) one nonlethal hit; (b) a hit by a test warhead whose versus value for the
  subject's armour is 0 %; (c) a test healing weapon fired at a subject that the map places at
  half health (map data, so no earlier hit); (d) a second nonlethal hit about 100 ticks after a
  first, the first taking the subject's health below half its strength but not below the red
  ratio's share of it, and the second below that share (test damage, with the override section
  giving the red ratio the test value 0.25); (e) the subject drives into a radiation site that a
  scripted force-fire of a test radiation weapon left on an empty cell; (f) on a subject whose
  type is not immune to psionics, a hit by a test berserk warhead from an enemy computer object
  that the map places on guard, which fires on its own when the subject enters its range; (g)
  the subject in a control group, then a *select group* press, a second press within 800 ms (a
  repeat), and about 50 ticks later an *add group*, a *make group* and a *centre group* press,
  each about 20 ticks apart; in another run the press while a second member is carried in a
  transport; (h) an enemy vehicle hurt by human fire is taken over by a human mind-control unit
  50 ticks later; (i) a hurt infantry subject enters a transport 20 ticks after the hit and
  leaves it 40 ticks later, and in another run enters a garrisonable building and leaves it the
  same way; (j) part (a) with the combat flash time 0 in one run and −5 in another; (k) a
  subject whose test type can cloak is hurt, then cloaks, and uncloaks 50 ticks later; (l) in a
  run with the combat flash time 30 (a test value), the human builds a building of a test type
  eligible for a delayed kill with a 1-cell foundation (S-0302 scenario D13's test data),
  force-fire hits bring its health low, and at least 40 ticks after the last of them one hit by
  a test warhead that causes delayed kills takes its remaining health; (m) a test healing weapon
  fired at a full-health building whose test type is undemolishable and which the human has
  built; (n) a lethal hit on a human infantry subject whose test type is a cyborg and that is
  not prone; (o) a still test vehicle of a disguise-when-still type, set up as in S-0302
  scenario D23 part (h), takes a hit of 5 health and takes a disguise again once its lockout
  ends.
  Expected, with *C* the test value: (a), (d), (e) a countdown with *t* = *C* − (*m* − *n*) in every
  frame drawn at tick number *m* after a hit in the tick numbered *n*, restarted at the second hit
  in (d), whose hits report *now yellow* and *now red*, and at each radiation hit in (e) that
  reports *unchanged* or worse; (b), (c), (f) no countdown, with the hit reported as *unaffected*,
  *unaffected* and *unchanged*; (l) the countdown of the earlier hits has ended, and the
  delayed-kill hit, reported as *post-mortem*, starts none in the frames from it until the delayed
  kill's expiry hit; (g) *t* = *C* − (*m* − *s*) on the member on the map from the press with tick
  number *s*, not restarted by the repeat or by the *add group*, *make group* or *centre group*
  press, and none on the carried member; (h) the countdown keeps running through the takeover if the
  takeover's own hit is recorded as *unaffected*, and restarts at it if that hit is recorded with
  any result that starts it, and from the first frame after it the vehicle's pixel inverts in
  exactly the frames that claim 10's phase selects while *t* ≥ 1; (i), (k), (o) the countdown loses
  one per tick while carried, inside the building, cloaked or disguised, and afterwards shows the
  remaining *t* that the formula gives; (j) no countdown runs and nothing flashes; (m), (n) a
  countdown from the hit, which reports *unchanged* in (m) and *now red* in (n). Any other start,
  remaining time or carry-over falsifies claim 16. A run in which a subject takes an unplanned hit
  is void and repeated.
- **R16 (claim 17; Q-3442).** Common setup. Named test art: one test sprite file for a test overlay
  type (not at a list position of table T1) and one for a test resource type, each with several
  image frames whose entries store invented, distinct values in bytes 12, 13 and 14 (for example
  (200, 40, 8), (8, 200, 40), (40, 8, 200)), and one image frame with no pixel data. The sprite of
  the overlay type at list position 24 (named test art) stores a distinct triple in image frame 0
  and other triples in its other image frames. This position-24 sprite (the bridge sprite) stores
  its triples in bytes 12, 13 and 14 of its entries like the other test sprites. Each of its triples
  has three distinct channel values, each a multiple of 8, and no triple of it equals another of its
  triples, nor another of its triples with green and blue exchanged, so that an exchanged channel
  cannot read as another image frame. Byte 15 is 0 in one run and 255 in another, in every test
  sprite of this scenario, the bridge sprite included. Place each overlay and resource kind in
  explored cells whose image frames select each test frame, and a high bridge of that type on flat
  ground whose marked cells other than its own cell have an overlay data value (glossary) of 2 or
  more, as in R6 part F, that names another of its image frames, the bridge sprite's channel values
  being multiples of 8 and its triples differing in at least one channel value, in a theater whose
  brightness is 1. Observable: the colour of each cell's radar pixels, at display precision, read as
  in R6: at a scale of 2 or more, at pixels whose footprint lies inside one cell, so that no mean of
  claim 5 mixes colours. Expected: for the overlay and resource cells, the stored triple read as
  red, green, blue and converted to display precision (Terms, *radar colour*), the same in both
  runs, and the stored colour for the image frame with no pixel data. For the bridge cells, image
  frame 0's triple read the same way (claim 9). Falsified by an exchanged or palette-derived
  channel, a change with byte 15, (0, 0, 0) for the image frame with no pixel data. A bridge cell
  that shows another of the bridge sprite's triples concerns claim 9's image-frame choice, not the
  byte layout, and a bridge cell showing a tile colour concerns claim 9's bridge row (R6 part F).

## Open questions

Q-3441 and Q-3442 are answered by claims 16 and 17, and Q-3457 by claim 9's bridge row. No requested
part remains open; scenarios R15, R16 and R6 part F are proposed, not run. Claim 17 describes the
sprite file's format, so a later formats spec for that file may take it over.

Q-0480 is answered jointly: S-0110 claim 8 already owns the shroud candidates for both
height signs; claim 6 here explicitly applies them to radar shroud and friendly-gap tests,
requires coverage of both odd-height candidates and replaces the obsolete non-negative-only
backing. R4 G proposes the negative-height observations. No requested part remains open
within skirmish scope; none of these observations has yet been run.

Q-0417 is answered jointly: S-0103 claim 15 owns the RGB derivation; claim 8 here owns
its radar consumption and equality between buildings and other radar-object kinds. Neither
part was explicit in the earlier approved colour and radar claims. No part remains open
within skirmish scope.

- Radar-event repeat suppression is owned by S-0701 claim 28. Its proposed G7 covers
  every table row through trigger requests and the named cross-creator pairs, including
  trigger/depot repair in both directions, not every possible creator. These remain
  proposals, not completed measurements. Q-0331's zoom timing and advancement with or
  without radar are specified by claims 14 and 15 and F9 here; scenario R13 remains proposed,
  not an oracle measurement.
- Which pixels the mean of F6 rounds either way when it lies within about 10⁻⁶ of an exact half
  (the original sums in floating point and the order of its summation was not fixed here): not
  measurable by design; an implementation may differ there.
- Claim 9, overlay positions (low confidence, scenario R6 part E): table T1 of Edge cases gives the
  original's position rules as the evidence shows them: they cover overlay types that are not
  resources (a resource overlay always uses the cell's own image frame and its colour as stored),
  and the exclusion of position 239 covers every overlay type. They are fixed positions in the list
  order, so which stock types they are is the importer's concern.
- Claim 7's remaining underground and radar-invisible veterancy-ability exceptions under
  sensor coverage are not fully specified here. Scenario R9 part C records them. The necessary
  own-sensor condition for another house's fully cloaked object is resolved by S-0516 claim 27
  and R9 part D, not an alliance bypass.
- Whether the terrain picture follows changes from tree destruction, resource harvesting and
  bridge destruction without a stale drawn frame: R6 part G tests claim 5's current-state
  assumption. The extent of internal redrawing is not specified; only the resulting pixels matter.
- Whether the tile radar colour of a tile cell comes from the image variant the cell shows (claim 9, as
  the evidence so far suggests) rather than the plain image: scenario R6 part D decides; S-0010
  supplies this rule already in claim 20; R6 part D remains its discriminating measurement.
- The events that request a radar recheck (claim 2) were not established in full; in particular
  whether the start of an electromagnetic lock requests one (our engine assumes it does,
  claim 2). Scenario R2 decides. Accepted power-switch changes are confirmed causes.
- The radar gap test for "any gap field once *H* has been defeated" (claim 6) and the channel bit
  widths that the radar colours use (Terms, *radar colour*): scenario R4 parts C and D decide.
- Whether the unusual local areas of claim 4 (leftmost column not 0) are mapped as written: scenario
  R3 part C decides. Whether any trigger action changes the free-radar flag during play (claim 1)
  was not checked.
- Whether a terrain object really colours its cell (claim 9) or the test picks something else:
  scenario R6 part B with a lone tree on clear ground decides.

## Changes for other specs

- **S-0302 claim 16.** It says that the *post-mortem* result of a delayed-kill hit has no known
  observable in a skirmish. Claim 16 here gives that case one, because the building stays in play
  and on the radar map: the hit starts no radar flash countdown, where a hit reporting *unchanged*
  or worse would (scenario R15 part l). Proposed wording for that place: "For the hit that begins
  a delayed kill, its one known skirmish observable is the radar flash countdown, which it does not
  start (S-0410 claim 16)." Its backing can then cite S-0410 scenario R15 part l. S-0302 claim 12's
  *post-mortem* case, a target that its own reactions take out of play, is not affected.

## Questions for the project lead

1. **Switch for the pixel-to-cell shift (claim 6, Edge cases).** The spec proposes
   `quirks.radar_pixel_cell_shift` (default on, the original's shift). Keep the switch, or state
   that the shift is fixed with no switch, as for the neutral insignificant objects? Note that
   with the switch off an object at a cell's centre is still tested on a neighbouring cell
   ((*x*, *y* + 1), not its own), so the switch does not make object tests exact; widening the
   alternative to cover that is also the lead's call.

The radar departure of claim 1 is decided (lead decision of 2026-10-09, item 4, and 2026-10-11).
