---
id: Q-3493
title: Which circles appear around a superweapon target
status: open
related: [S-0101, S-0102, S-0214, S-0513]
answered-by: []
---

## Need

S-0513 gives the radius and subdivisions per cell of the targeting
circles. It leaves their position, appearance and treatment of a final
partial subdivision open. S-0214 table CS covers the cursor images.

## Questions

1. Are the circles centred on the pointer or on the target cell? Where
   are they on slopes and high bridges, and over a building?
2. Which radii are drawn when the range times the subdivision count
   is fractional? Does the outer circle always show the full range?
3. How do the colours and line patterns vary between weapons? Are
   circles visible with a refusal cursor or while aiming on the radar?

## Possible observation

On one map, vary just the range and the subdivision count. Include a
fractional range, a single circle and a range shorter than one interval.
Move the pointer within a cell, across a bridge and over a building.
Compare two weapons and accepted and refused force-shield targets.

## Current workaround

Glasnost draws its own projected outlines at the centre of the offered
battlefield cell. It keeps the full outer radius and draws interior
subdivisions at the specified spacing.
