# Deathmatch

A Glasnost original. Play it from local Skirmish on the existing battlefield against one or several computers, or watch all computers. Use the same factions, sidebar, controls, combat and results. Standard skirmish and network rooms stay unchanged.

## Before the siren

- Select Deathmatch in Skirmish. Every occupied slot plays for itself. Show the effective settings and a warning to choose connected land starts, since ground armies cannot cross seas. A fixed 8,000 credits per player, four game minutes at 15 ticks per game second, one starting construction vehicle. Tune the purse and timer together from production trials if necessary. No bonus starting army, income, crates, teams, redeploy, sale, superweapons or dummy mode.
- Build power, barracks and land factories. Waive refinery requirements. Buy armed mobile ground infantry and vehicles, no economy, naval, base units or aircraft. Use the actual build queues, costs, power and placement constraints. Opening both categories buys parallel throughput but costs fighters. Leave a path out. Units must actually take the field before the bell. Stage with plain cell moves within 10 cells of the original start, restricted to your half of the distance to the nearest other start. Protect units from autonomous fire and crushing, forbid hostile actions, routes and forward staging.
- Show a persistent clock, cash and fielded force, a deploy/build prompt, and a clear last call. Pausing pauses the clock. In the closing minute show how much queued production can finish at current speed and highlight projected misses. Warn at ten seconds. These are estimates, since power, funds and blocked exits can change them.

## Last call

At 01:00 take one public snapshot of each player's fielded infantry and vehicles. No further updates before the bell. Each commander gets one private, irreversible choice through the HUD. Overdrive the infantry OR the vehicle line for the remaining minute. Double production steps including in-flight items, no cheaper units or free completions. A factory-heavy opening can pivot late. A single line gets more boots on the ground early. Commit now for volume or hold back cash for the reveal. AI uses exactly this information and choice.

## At zero

Clear the queues and remove every building including neutral structures together, with visible demolition and without survivors, refunds to spend or collateral damage. No rebuilding. Discard unused builders. Only fielded fighters matter. Lift the truce and reveal the map. Players retain normal tactical command. Last player with live fighters wins. Zero forces is a draw, including simultaneous annihilation. Respect surrender. Avoid stale end screens and false victories during cleanup.

## The hunt

No hiding forever. Warn on the HUD before overtime at five minutes of combat. Every ten game seconds all fighters simultaneously lose 5%, then 10%, then 15% and so on of maximum health, rounded up. This guarantees an end even on disconnected islands. No points victory. A healthy light infantry unit lasts as many pulses as a healthy heavy vehicle.

## Computer and verification

A dedicated deterministic computer plan issues the same legal orders, deploys, builds power and production, mixes infantry and vehicles, reserves for last call and reacts to the same snapshot. Vary opening priorities by seed and seat. At the bell, send even a lone unit, and retarget survivors. No credit or sight cheats. Compare infantry-heavy, vehicle-heavy and mixed openings, across seeds and mirrored starts. Require fielded forces, viable spending choices at the reveal, affordable counters and actual combat before overtime on connected test maps. Check remaining cash, army mixes and outcomes. Exercise a scripted human, truce bypasses, cutoff, draws, surrender, no rebuild, overtime and determinism through save/load and replay. Verify shared desktop/web UI, unchanged ordinary games, formatting, clippy and repository checks. Review and fix P0/P1 issues before opening the PR.
