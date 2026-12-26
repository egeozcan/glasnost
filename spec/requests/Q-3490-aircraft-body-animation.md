---
id: Q-3490
title: Which body animation frames does an aircraft show on the ground and in flight?
status: open
related: [S-0102, S-0105]
answered-by: []
---

## Need

The unit animation survey found an aircraft body with distinct transforms
in its motion file. S-0102 claim 22 describes the walk counter for vehicles.
S-0105 claim 16 selects a vehicle body frame from that counter. Claims 42
and 45 describe the aircraft's attitude and visible parts, but leave the
choice of body frame unclear for aircraft.

## Questions

1. Which body frames does a flying-locomotor aircraft show while parked,
   taking off, cruising at constant heading, turning and landing?
2. If the frames change, what is the timing? Does changing the unit's
   walk or idle rate affect it? What happens on stopping and restarting?
3. Does a spawned aircraft with the same model use the same frames?

## Possible observation

Give each frame of a synthetic body a distinct, easy-to-see limb pose.
Record tick-labelled views of an ordinary aircraft and a spawned one.
Compare two choices of walk and idle rates and a vehicle using the same
model. Include straight flight to separate pose changes from banking.

## Current workaround

The client advances the walk counter only for vehicles. An aircraft
keeps body frame zero while its heading, pitch and bank can change.
