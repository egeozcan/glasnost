---
id: Q-3441
title: Which hits start an object's radar flash countdown, and how it counts down
status: answered
related: [S-0410, S-0302]
answered-by: [S-0410]
---

## Need

S-0410 claim 10 and Terms (*radar flash countdown*) say that the countdown is set to the combat
flash time "when the object is hurt (combat specs)", and scenario R7 says it "starts at the
imported combat flash time when hurt and runs down in ticks". No combat spec names the radar
flash countdown or says which hits count as hurting an object. The simulation keeps no such
countdown, so the radar map never flashed (GitHub issue 475).

The radar of our client (`crates/app/src/mapview/radar.rs`, render batch R25) now keeps a
countdown per object and draws claim 10 and F5 from it. What starts the countdown, and when it
counts down, is our interim reading, marked `design: render (Q-3441)`.

## Questions

1. Which hits start the countdown? For each, does it: a hit that lowers the object's health; a
   hit whose damage the armour or the warhead's modifier brings to 0; a hit that heals (negative
   damage); a hit from the object's own house or an ally; damage that is not a weapon's hit
   (radiation, a gas cloud, crushing, a death weapon's blast, a superweapon)?
2. A second hurting hit while the countdown runs: does it set the countdown to the combat flash
   time again, or is a running countdown left alone?
3. When does the countdown run down? After a hit in tick *n*, what is the remaining count *t* in
   the drawn frames after tick *n*: the combat flash time, or one less? Does it stop at 0?
4. Does a running countdown carry over when the object changes owner, enters a transport or a
   building and comes out again, or is cloaked or disguised?
5. What happens with a combat flash time of 0 or less (the Import mapping gives an integer)?

## Possible observation

S-0410 scenario R7 parts A and B, recording the remaining countdown and the tick number of each
drawn frame. For question 1, add hits of no damage (an armour modifier of 0 %), a healing weapon
and radiation on the vehicle named for the run. For question 2, a second hit in the middle of the
countdown. For question 4, an owner change (mind control) during the countdown.

## Current workaround

The client starts the countdown at the imported combat flash time (21 when absent) for every hit
the simulation reports for an object (`Effect::Hit`) that took health from it (health after the hit
lower than before), whatever the object's house. A later such hit starts it again. The countdown
loses one in every later tick and ends at 0; F5 then draws the object's pixel from it, for the
shown house's own objects only. Healing, hits of no damage and damage the simulation does not
report as a hit start nothing. This is presentation state of the client and changes no game
state.
