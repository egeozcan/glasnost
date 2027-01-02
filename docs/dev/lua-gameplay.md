# Gameplay Lua for mods

Build custom game modes—King of the Hill, Capture the Flag, Control Points, Wave Survival, Regicide, Direct Strike / Tug-of-War—or lightweight unit mechanics purely as mod ZIPs. A gameplay program can inspect and modify entities, economy, shroud, terrain, and victory rules across **all sides**, including under shroud. It runs automatically in regular local skirmishes, Watch games and [rooms sharing the ZIP](../multiplayer.md#play-with-a-mod). Every player can review the script notice before accepting. A [Lua opponent](lua-ai.md) gets its own player's view and issues orders. A [map script](lua-mapgen.md) runs during map generation. Each has a separate environment.

## Try it with two files

Create `mod.json` with this manifest.

```json
{
  "schema": 1,
  "name": "Field Repairs",
  "scripts": [{ "file": "repairs.lua", "events": ["damaged"] }]
}
```

Put `repairs.lua` beside it. This script repairs the first vehicle on either side to survive a hit below half health. Several hits can land together. The flag takes effect immediately inside this batch.

```lua
if memory.used then return end
for _, hit in ipairs(game.events) do
    local u = hit.unit
    if u and u.kind == "vehicle" and hit.health * 2 < u.max_health then
        unit.repair(u, 30)
        game.notify("First emergency repair used!")
        memory.used = true
        break
    end
end
```

Zip those two files at the root. Choose **Mods → Add ZIP → Apply → Skirmish** on desktop or web. No AI selection is required. To reset the ability, start a new match. To try an edit, choose **Replace ZIP** (**Replace** on narrow screens) on the mod's row, pick the new ZIP and choose **Apply**.

The [Second Wind download](../../site/mods/Second-Wind.zip?raw=1) includes a complete duel with a per-vehicle version of this ability. See its [manifest](../../crates/app/examples/second_wind/content/mod.json), [Lua source](../../crates/app/examples/second_wind/content/wind.lua) and [play instructions](../game/mod-packages.md#play-second-wind).

## Choose when to run

Add up to four entries to `scripts` in [mod.json](../game/mod-packages.md). The four-script limit also applies to the [combined active list](../game/mod-packages.md#combine-mods). Each entry names a distinct UTF-8 `.lua` file from the ZIP. Code runs at file scope once per batch. Only declared files compile, and selecting a package never executes its gameplay code.

| Field | Meaning |
| --- | --- |
| `file` | Required ZIP path. A file can serve only one role. |
| `api_version` | Optional integer (`1` or `2`). Defaults to `2` automatically whenever any v2 event is subscribed or any of `buildings`/`houses`/`override_victory`/`hud` is set to `true`, and `1` (strict legacy v1 environment) otherwise. Set `"api_version": 2` explicitly to use v2 queries, commands, PRNG or nested `memory` from a script with only v1 events/timers. |
| `events` | Optional array of up to 18 unique names from the table below, excluding `timer`. |
| `every` | Optional integer from 1 to 1,000,000. Add a timer at that interval in simulation ticks. |
| `units` | Optional boolean, default `false`. Include the bounded mobile-unit roster (`game.units`) on each invocation. |
| `buildings` | Optional boolean, default `false`. Include the bounded building roster (`game.buildings`) on each invocation. |
| `houses` | Optional boolean, default `false`. Include all house summaries (`game.houses`) on each invocation. |
| `override_victory` | Optional boolean, default `false`. Suppresses default elimination checks so scripts control match outcomes via `game.declare_winner`, `game.declare_draw` and `game.defeat_house`. Explicit player surrender still defeats the surrendering house without auto-ending the match. |
| `hud` | Optional boolean, default `false`. Enables declarative [mod HUD widgets and world indicators](../game/mod-hud.md) (`game.hud.set`, `game.hud.remove`, `game.hud.clear`) in API v2. Rejected with explicit `"api_version": 1`. |
| `mission` | Optional boolean, default `false`. Marks this script as the sole [campaign mission controller](#campaign-mission-controllers-mission-true) for a ZIP declaring `"campaign"`. Requires `"api_version": 2`, `"hud": true`, and `"start"` in `events`. Rejected outside campaign ZIPs. |

Supply at least one event or an interval.

```json
{
  "file": "koth.lua",
  "events": ["start", "destroyed", "building_captured"],
  "every": 15,
  "houses": true,
  "override_victory": true
}
```

### Event subscriptions

| `e.kind` | When it occurs | Extra fields |
| --- | --- | --- |
| `"start"` | Once at tick zero, before the first AI decision and simulation tick | None. Request rosters or run spatial/house queries to inspect starting forces. |
| `"entered"` | A live mobile unit enters the map in play, including re-entry after transport | Unit fields below + `unit` |
| `"captured"` | An on-map mobile unit changes owner | `previous_owner` when known, `unit` |
| `"damaged"` | A standard combat hit reduces a live mobile unit's HP and it survives that hit | `before`, optional `attacker_id`, `attacker` (live unit only), `attacker_building` (if building), `unit` |
| `"destroyed"` | A lethal combat hit on a live mobile unit | Same hit fields, `health = 0`, no `unit` |
| `"building_constructed"` | A live building enters play on the map | `by_order` (boolean), `building` |
| `"building_sold"` | A live building begins selling (or is sold immediately) | `packs` (boolean), optional `building` |
| `"building_captured"` | A live on-map building changes owner | `previous_owner` when known, `building` |
| `"building_damaged"` | A combat hit reduces a live building's HP and it survives | `before`, optional `attacker_id`, `attacker` / `attacker_building`, `building` |
| `"building_destroyed"` | A lethal combat hit on a live building | Same hit fields, `health = 0`, no `building` |
| `"production_queued"` | A production item starts on an idle line (`queued = false`) or is pushed to the queue (`queued = true`). Resuming a held item does not emit this event. | `owner`, `name`, `unit_kind`, `queued` |
| `"production_completed"` | A production item reaches 100% completion | `owner`, `name`, `unit_kind` |
| `"production_cancelled"` | A production item or queued copy is cancelled (by player order or factory loss) | `owner`, `name`, `unit_kind`, `refund` (`0` for queued copies) |
| `"weapon_fired"` | A unit or building fires a non-void weapon shot | `id`, `owner`, `x`, `y`, `weapon`, `target_x`, `target_y`, optional `target_id`, `unit`/`building`, `target`/`target_building` |
| `"superweapon_launched"` | A superweapon launches its effect (two-stage ChronoWarp fires once on launch) | `owner`, `superweapon`, `superweapon_kind`, `x`, `y` |
| `"house_defeated"` | Simulation defeats a house | `house` |
| `"victory"` | Simulation triggers match end (before any end-delay countdown; under `defeat_during_end_delay`, a pending winner can still change before final commitment) | `winners` (array of house IDs), `losers`, `draw` (boolean) |
| `"mod_action"` | A house commits a [doctrine, ability](../game/mod-actions.md) or [HUD choice card](../game/mod-hud.md) (v2) | `action_id`, `house`, `target_kind`, optional source/target IDs, handles, target cell, and choice fields (`choice_key`, `choice_publisher`, `choice_is_mine`) [below](#respond-to-mod-actions) |
| `"timer"` | At each positive multiple of `every`, after any simulation events | None |

Setup placement, terrain, healing, property setters and scripted commands applied between ticks never generate gameplay events (no re-entrancy within a tick). A sinking or crashing unit is already lost, even if it retains HP. A death weapon can complete nested hits before the original killing hit completes.

After each tick, including the final one, the engine delivers one batch to each interested script in ZIP order, then manifest order. Each program has separate memory and PRNG state. With no matching event or timer the script does no work. `start` is its own batch. The timer follows the simulation, so pausing also pauses it.

The main menu warns when two enabled scripts have identical source text, event subscriptions, timer and manifest options. Open **Mods** to find each mod and script number. Both still run and count towards the four-script limit.

### Respond to mod actions

Add `{ "file": "signal.lua", "events": ["mod_action"] }` to `scripts`. This subscription selects API v2 automatically. An explicit `"api_version": 1` rejects it. For a custom cell ability with ID `signal`, the following script reveals the chosen area for the issuing house and counts uses across all houses.

```lua
for _, e in ipairs(game.events) do
    if e.kind == "mod_action" and e.action_id == "signal" and e.target_kind == "cell" then
        house.reveal_area(e.house, e.x, e.y, 3)
        memory.signals = (memory.signals or 0) + 1
    end
end
```

Every successful action, including one with a native effect, broadcasts once to **all active subscribers**. The simulation records it after payment and before applying the effect. Rejected orders produce no event. Scripts receive the batch after the tick, in the usual ZIP and manifest order.

* `e.action_id` is the stable string from the rules. `e.house` is the issuing house's zero-based index. Actor abilities include `e.source_id`. Global actions omit it.
* `e.target_kind` is `"none"`, `"cell"`, `"unit"` (including buildings) or `"self"`. All except `"none"` include `e.x` and `e.y`, the target cell at commitment (top-left for a building). Unit and self targets include `e.target_id`. For self this equals `e.source_id`.
* When the order claimed a [HUD choice card](../game/mod-hud.md#choices-and-choice_only-actions), `e.target_kind` is `"none"` (with no source/target IDs or coordinates) and three extra fields are set: `e.choice_key` (the card's stable key), `e.choice_publisher` (one-based position of the publishing script in the combined active script list), and recipient-specific boolean `e.choice_is_mine` (`true` only in the publishing script). Check `if e.choice_is_mine then` before granting custom rewards so sibling or duplicate listeners never double-award.
* Mobile objects use `e.source` and `e.target`. Buildings use `e.source_building` and `e.target_building`. Each handle reflects the current batch and becomes unavailable (`nil`) if the object dies or leaves play before dispatch. The snapshot IDs and coordinates survive. Check the handle before using a command.

An `"effect": "custom"` action requires at least one configured subscriber across the active mods. Payment and cooldown commit when a listener is active at application time, even if every script ignores this particular ID. A script fault rolls back that script's batch and disables it for the match. The action stays committed and the other listeners continue. Once all listeners have faulted, subsequent custom actions spend nothing, including after a reload. Native effects still work.

## Read mod options

Both gameplay API versions expose `game.options` on every batch, including `start`, when the match has [mod options](../game/mod-authoring.md#mod-options). Each gameplay script sees the same fixed values from all enabled option owners. Lua opponents have a separate API without this table.

Look up a key directly. A toggle is a Lua boolean, a number is a signed integer and a choice is its string ID. For an optional companion, guard the lookup with `if game.options and game.options.guard_enabled then`. The table is absent when there are no active options.

Save this as `guard.lua` for **Lake Guard**. Its manifest requests the mobile roster at the start of the match.

```lua
local options = game.options
if not options.guard_enabled then return end
local seen = {}
for _, u in ipairs(game.units) do
    if not seen[u.owner] then
        unit.set_armour(u, options.guard_armour)
        seen[u.owner] = true
    end
end
game.notify("Starting guards equipped.")
```

Read values again in later batches. Replacing `game.options`, writing or deleting a key through any alias, or saving the table anywhere in `memory` faults the script and discards the batch. Individual scalars can be copied. Reading a setting consumes no random draw.

## Campaign mission controllers (`mission: true`)

A mod ZIP that declares a [`campaign`](../game/mod-packages.md#scripted-campaigns-campaign) must include exactly one script entry with `"mission": true` (`"api_version": 2`, `"hud": true`, `"start"` in `events`).

* **Strict mutual exclusion:** Ordinary skirmishes, Watch matches and non-campaign multiplayer rooms run only ordinary (`mission: false`) scripts, skipping every campaign controller. Campaign mission launches run **strictly** the selected campaign ZIP's mission-bound controller (publisher index `0` / script `1`)—zero ordinary gameplay scripts and zero other campaign controllers execute. This isolates `override_victory`, outcome calls, HUD rows and faults. All scripts (including dormant controllers) still count toward `MAX_SCRIPTS = 4`, linked script budgets and room consent counts.
* **Read-only `game.mission` table:** Bound once onto the mission controller via typed checked inputs (never exposed to ordinary scripts). Uses the same read-only proxy metatable as `game.options`: mutating any field or aliasing `game.mission` or its nested `houses`, `waypoints`, or `zones` tables into persisted `memory` faults the script atomically. No UI strings, locales, media bytes, wall clock or player progression enter the VM.
  * `game.mission.id` — declared mission ID string.
  * `game.mission.houses` — map from declared scenario house ID string to zero-based `HouseId` integer.
  * `game.mission.waypoints` — map from declared waypoint ID to read-only `{ x, y }` table.
  * `game.mission.zones` — map from declared zone ID to read-only `{ x1, y1, x2, y2 }` table.
* **Mission HUD helpers and reserved slots:**
  * `game.mission.objective(id, status)` updates a declared public objective ID (`status`: `"active"`, `"complete"`, or `"failed"`). Counts toward normal HUD and command budgets.
  * `game.mission.transmit(id, ticks)` posts one public radio/comm transmission banner for a declared transmission definition ID (`ticks` in `1..=1,000,000`; at most one transmission per batch; replaces any prior active transmission). A transmission posted during the tick-0 `start` batch records `posted_tick = 0` and retains its full duration through tick 1; a transmission posted after tick `T >= 1` records `posted_tick = T` and ages on subsequent ticks.
  * **Reserved keys and ScreenRow budget:** All declared objective IDs and the literal slot key `"mission_comms"` are reserved on the mission controller (`"mission_comms"` cannot be used as an objective ID; a transmission definition ID is payload and may equal an objective ID). The engine reserves **`objectives.len() + 1` of the 16 `ScreenRow` slots** at bind time (up to 9 slots), leaving the remaining slots for generic `game.hud.set` widgets. Generic `game.hud.set` or `game.hud.remove` on any reserved key faults the batch atomically; `game.hud.clear()` clears generic records while preserving reserved mission rows; a controller fault retires all records (including reserved rows).
* **`override_victory` and controller faults:** Mission success requires a final `Win` verdict for every declared human house, no human house defeated or surrendered (including accepted `Order::Surrender` recorded during pending results or grace expiry), and no AI winner. Under `override_victory`, if all human contenders are defeated or the mission controller faults (in `start` or `after_tick`, including on the final tick), the engine deterministically declares an outcome with no winners unless already committed so a disabled controller can never stall the mission indefinitely. Any controller fault always denies campaign completion and unlock, even if an outcome was already committed in the same step.

## Read the batch

* `game.version` is `1` (retained for v1 compatibility). In v2 scripts, `game.api_version` is `2` (legacy v1 scripts omit `game.api_version`, `game.map`, `u.tags`, and `e.attacker_building`). `game.tick` counts completed ticks.
* `game.map` exposes `{ width, height, coordinate_side, playable_x, playable_y, playable_width, playable_height }`. Note that Glasnost uses an isometric diamond coordinate grid: legal cell coordinates `(x, y)` lie within `0 .. coordinate_side - 1`, while `playable_*` gives the local playable rectangle. Use `game.cell(x, y)` to check `legal` and `usable` for any integer coordinate within the accepted query window `-512..=1023` (illegal coordinates inside `-512..=1023` return `{ legal = false, usable = false, ... }`; coordinates outside `-512..=1023`, such as `game.cell(1024, 0)`, fault the script).
* `game.events` is a one-based array in simulation order. The engine collects up to 128 simulation events per kind per tick (`EVENT_LIMIT`). Each script receives up to 128 simulation events matching **its** subscriptions across all kinds in a batch. `game.dropped` counts additional matches for that script. When a timer is due, the engine appends it last, so the array can contain **129 entries**.
* Unit events carry `id`, `name`, `unit_kind`, `owner` when known, cell `x` and `y`, and `health`. Names are rules IDs (up to 96 UTF-8 bytes). Owners are zero-based house indices.
* Scripts subscribed to `mod_action` always receive every committed action (up to 16 per tick). The earliest other matching events fill the remaining slots in the same 128-event limit. All retained events keep their original order. Other scripts keep their first 128 matches.
* `e.unit` / `e.building` / `e.attacker` / `e.attacker_building` / `e.source` / `e.source_building` / `e.target` / `e.target_building` are **current** capability handles if still live and eligible, or `nil`. Always check handles before writing. Multiple references to the same entity share one table in a batch.
* With `units: true`, `game.units` lists up to 256 live mobile units in ascending object ID order.
* With `buildings: true`, `game.buildings` lists up to 256 live on-map buildings in ascending object ID order.
* With `houses: true`, `game.houses` lists every house summary in house order.

The unit and building rosters each scan at most 8,192 world object records, including records that do not match. The corresponding flag (`game.units_truncated` or `game.buildings_truncated`) is `true` if another match would exceed 256 entries or if records remain unscanned. A roster can therefore be truncated even when it contains fewer than 256 entries.

### Unit handles (`u`)

Each live mobile-unit handle exposes `id`, `name`, `kind` (`"vehicle"`, `"infantry"` or `"aircraft"`), `owner` when known, `x`, `y`, `health`, `max_health`, `firepower`, `armour`, optionally `speed`, plus combat fields:

| Field | Meaning |
| --- | --- |
| `u.rank` | Current experience rank: `"rookie"`, `"veteran"` or `"elite"`. |
| `u.ammo` | Current rounds. `0` means empty and `-1` means unlimited. |
| `u.reload_left` | Stored reload countdown in ticks, or `nil` if never started. |
| `u.rearm_until` | Absolute tick when the rearm delay ends, initially `0`. |
| `u.tags` | Optional batch-start snapshot table of scalar tags attached to this unit (`nil` when untagged). Local Lua mutations to this table do not modify persisted world tags or host `*_with_tag` queries; use `unit.set_tag` / `unit.clear_tags` to persist changes. |

### Building handles (`b`)

Each live building handle exposes `id`, `name`, `kind` (`"building"`), `owner` when known, top-left cell `x` and `y`, `width`, `height`, `health`, `max_health`, `power_output`, `power_drain`, `operating` (boolean), `selling` (boolean), `ammo`, and optional batch-start snapshot `tags` table (same snapshot semantics as `u.tags`).

### House summaries (`h`)

Returned by `game.houses[i]` or `game.house(id)`: `id`, `name`, `role` (`"player"`, `"neutral"`, `"special"`), `credits`, `power_output`, `power_drain`, `power_offset_output`, `power_offset_drain`, `low_power`, `defeated`, `removed`, `human`, `ai`, `observer`, `allies` (1-based array of allied house IDs), and optional `start_x`, `start_y` (from the house's base start cell; `nil` when absent).

## On-demand spatial, tag and world queries

Avoid requesting full rosters when you only need a zone or specific entities. Queries execute on demand against the batch-start snapshot, return real capability handles usable with `unit.*` / `building.*`, cost 500 VM fuel each, and are capped at **32 queries per batch**.

| Call | Behavior and limits |
| --- | --- |
| `game.units_in_radius(x, y, r [, filter])` | Live units within exact integer cell radius `r` (`0 <= r <= 25`, `dx*dx + dy*dy <= r*r`), sorted by ascending `id`, up to 64 results. Includes ground, bridge-deck and tracked airborne units. |
| `game.units_in_rect(x1, y1, x2, y2 [, filter])` | Live units in inclusive rect (`x1 <= x2`, `y1 <= y2`, area `<= 2048` cells), sorted by ascending `id`, up to 64 results. |
| `game.buildings_in_radius(x, y, r [, filter])` | Live on-map buildings touching the radius (`0 <= r <= 25`), deduplicated across foundations, sorted by ascending `id`, up to 64 results. |
| `game.buildings_in_rect(x1, y1, x2, y2 [, filter])` | Live on-map buildings touching the rect (area `<= 2048`), deduplicated, sorted by ascending `id`, up to 64 results. |
| `game.units_with_tag(key [, value [, limit]])` | Map-wide O(tagged) search across tagged live units (`limit` `1..=64`, default `64`). Reads batch-start snapshot tags. |
| `game.buildings_with_tag(key [, value [, limit]])` | Map-wide O(tagged) search across tagged live buildings (`limit` `1..=64`, default `64`). Reads batch-start snapshot tags. |
| `game.unit_by_id(id)` / `game.building_by_id(id)` | O(log N) lookup returning a live capability handle or `nil`. |
| `game.house(house_id)` | Returns the house summary table for `house_id`. |
| `game.cell(x, y)` | Returns `{ legal, usable, level, ore_stage, ore_type, has_overlay, building_id }`. `ore_stage` is `0..=12` (`ore_type` is `nil` when `0`). When `legal` is `false`, only `legal = false, usable = false` are set and the remaining fields are `nil`. |
| `game.is_explored(house_id, x, y)` | Returns `true` if `house_id` has explored cell `(x, y)`. |

Optional `filter` table fields (all ANDed; unknown keys or > 8 keys fault with `Query`): `owner` (house ID), `ally_of` (house ID), `enemy_of` (house ID; matches owned non-allied objects), `kind` (`"infantry"`, `"vehicle"`, `"aircraft"`, `"building"`), `name` (rules ID, case-insensitive), `tag` (tag key), `tag_value` (scalar tag value; requires `tag`), `limit` (`1..=64`).

Note: under rare engine quirks where an airborne unit is untracked (neither listed in a cell nor registered in flying sectors), spatial area queries will not observe it.

## Deterministic PRNG

Each script has its own deterministic 64-bit PRNG seeded from `(match_seed, script_index, program_digest)` on first use, completely independent of simulation RNG and other scripts. Its state is persisted in saves, snapshots and replays, and rolled back atomically if a batch faults.

| Call | Behavior |
| --- | --- |
| `game.rand()` | Returns a deterministic integer in `0 ..= 2147483647`. |
| `game.rand_int(min, max)` | Returns an unbiased deterministic integer in `[min, max]` inclusive. Requires integer arguments with `-2147483648 <= min <= max <= 2147483647` and `max - min <= 2147483647`. |

## Request changes

Assigning to a handle's fields edits the Lua copy only. All commands queue into a private host buffer and are validated against the snapshot before any change applies.

### Write-only entity tokens (`spawn_*` and `transform`)

`game.spawn_unit`, `game.spawn_building`, `unit.transform` and `building.transform` return a **write-only entity token** valid for the remainder of the same batch. You can immediately pass that token to setters, tags and orders (for example, spawn a wave unit, tag it `"wave"`, and order it to attack-move in the same batch). If dynamic occupancy prevents the spawn or transform at apply time, follow-up commands on that token safely no-op. Tokens cannot be stored in `memory`.

### Unit commands (`unit.*`)

| Call | Effect |
| --- | --- |
| `unit.set_health(u, hp)` | Whole HP from `1` to `max_health`. Cannot kill or resurrect. |
| `unit.repair(u, amount)` | Positive integer up to `2,147,483,647`. Adds HP up to maximum. |
| `unit.set_firepower(u, pct)` | Outgoing firepower multiplier (`25..=300`, replaces crate bonus). |
| `unit.set_armour(u, pct)` | Armour multiplier (`25..=300`). |
| `unit.set_speed(u, pct)` | Speed multiplier (`25..=300`) for drive, ship, walk or hover units. |
| `unit.despawn(u)` | Cleanly removes `u` from play and prunes its tags. |
| `unit.transform(u, new_type)` | Replaces `u` with mobile type `new_type`, preserving owner, scaled HP (`>= 1`), facing and tags; returns a unit token. Safely no-ops without deleting `u` if terrain/occupancy is incompatible, `u` carries passengers or an attached parasite, or `u` is falling/gripped/bunkered/warping. |
| `unit.set_owner(u, house_id)` | Transfers `u` to non-removed `house_id`, detaching mind control and ending unissued route points. Already-issued orders follow the timing rules below. A transferred aircraft leaves its carrier and the carrier regenerates its slot. Launched carrier missiles keep their original owner and flight orders. |
| `unit.order_move(u, x, y)` | Direct move order to cell `(x, y)`. |
| `unit.order_attack_move(u, x, y)` | Direct attack-move order to cell `(x, y)`. |
| `unit.order_attack(u, target)` | Direct attack order against a live unit or building handle/token. |
| `unit.order_attack_cell(u, x, y)` | Force-fire attack order on cell `(x, y)`. |
| `unit.order_stop(u)` / `order_deploy(u)` / `order_guard(u)` / `order_scatter(u)` | Direct stop, deploy, guard or scatter order. |
| `unit.set_tag(u, key, value)` | Sets scalar tag (`int`, `bool` or UTF-8 string `<= 64` bytes; key `1..=32` bytes), or deletes `key` when `value` is `nil`. |
| `unit.clear_tags(u)` | Removes all tags on `u`. |
| `unit.get_tag(u, key)` | Helper returning `u.tags[key]` from the batch-start snapshot (or `nil`). |

### Building commands (`building.*`)

`game.spawn_building` and `building.transform` require a registered building with positive strength. Walls, upgrades and types with `ToTile` are ineligible. An invalid type faults the whole batch. For `game.spawn_building`, each foundation dimension must be 1–512 cells, width × height must be at most 16,384, and every foundation cell must lie in the usable area. An invalid spawn foundation faults the batch. If another object blocks placement when the command runs, only that spawn fails. A transform whose new foundation does not fit leaves the original building intact.

| Call | Effect |
| --- | --- |
| `building.set_health(b, hp)` / `building.repair(b, amount)` | Nonlethal HP setter (`1..=max_health`) and repair (`> 0`). |
| `building.despawn(b)` | Cleanly removes `b` and prunes its tags. |
| `building.transform(b, new_type)` | Replaces `b` at its top-left cell with an eligible `new_type`, preserving owner, scaled HP and tags. Returns a building token. Safely no-ops if `b` is selling, holds garrisoned/absorbed/bunkered occupants, or the new foundation does not fit. |
| `building.set_owner(b, house_id)` | Transfers `b` to `house_id`, detaching mind control and ending unissued route points. |
| `building.set_tag(b, key, value)` / `clear_tags(b)` / `get_tag(b, key)` | Per-building lifetime tags (same bounds and snapshot-read semantics as `unit.*`). |

**Pending orders after a transfer.** A unit or building may have already issued its next route point before the script changes its owner. In skirmish, that order can still take effect at the next order boundary and replace a destination set by the script. In a network game, the engine rechecks ownership and rejects the previous house’s move. A unit waiting for that move can stay in `Wait` until another order arrives. To give the new owner a fresh destination in both modes, issue the move after the next order boundary. See [S-0213, claims 15 and 16c](../../spec/simulation/S-0213-human-orders.md).

### House commands (`house.*`)

| Call | Effect |
| --- | --- |
| `house.add_credits(h, delta)` / `house.set_credits(h, amount)` | `add_credits` accepts `delta` in `-1,000,000,000 ..= 1,000,000,000` and clamps the resulting balance to `0 ..= 1,000,000,000`; `set_credits` accepts `amount` in `0 ..= 1,000,000,000`. Out-of-range arguments fault with `Fault::Value`. |
| `house.set_power_offset(h, out, drain)` / `house.add_power_offset(h, out, drain)` | Each argument must be in `-100,000 ..= 100,000` (otherwise `Fault::Value`); resulting offsets are clamped to `-100,000 ..= 100,000`. Immediately recalculates power totals, production speed and superweapon availability (without ending timed blackouts), and marks radar for recheck on the next house update. |
| `house.set_ally(a, b, allied [, mutual])` | Forms or breaks alliance between distinct non-removed houses `a` and `b` (`mutual` defaults to `true`). |
| `house.reveal_area(h, x, y, r)` | Reveals cells around `(x, y)` (radius `1..=10`, using terrain height lift; shared with allies when `ally_reveal` is enabled). |
| `house.reveal_map(h)` | Reveals the entire map for `h`. |
| `house.shroud_area(h, x, y, r)` | Re-shrouds cells around `(x, y)` (radius `1..=10`, single-house, no-op while spy satellite is active). |
| `house.shroud_map(h)` | Re-shrouds the entire map for `h`. |

### World, combat, terrain, outcome and utility commands (`game.*`)

| Call | Effect |
| --- | --- |
| `game.spawn_unit(type, house_id, x, y [, facing])` | Spawns infantry, vehicle or flying aircraft (airborne at cruise height; rockets and spawner-only aircraft rejected) on usable cell `(x, y)` with `facing` (`0..=255`, default `0`); returns a unit token. |
| `game.spawn_building(type, house_id, x, y [, instant])` | Spawns an eligible building with its top-left cell at `(x, y)`. The foundation must fit the usable area. See Building commands above. `instant = true` skips construction buildup. The default `false` plays normal buildup. Returns a building token. |
| `game.trigger_weapon(weapon, x, y [, owner])` / `game.trigger_weapon_on(weapon, target [, owner])` | Detonates an ordinary damaging rules `weapon` at cell `(x, y)` or live unit/building `target`. `trigger_weapon_on` also supports `bomb_disarm` weapons (removing a planted bomb without dealing ordinary damage); firer-dependent special warheads (mind control, Ivan bomb, electric assault, parasite, temporal, locomotor seize, airstrike, direct rocker, disguise, missile maker) fault with `Fault::Value`. |
| `game.trigger_superweapon(name_or_kind, house_id, x, y [, src_x, src_y])` | Triggers a rules superweapon (by name or kind alias: `"nuke"`, `"iron_curtain"`, `"lightning_storm"`, `"chrono_warp"`, `"paradrop"`, `"amer_paradrop"`, `"spy_plane"`, `"force_shield"`, `"psychic_reveal"`, `"genetic_mutator"`, `"psychic_dominator"`). `chrono_warp` requires explicit legal `(src_x, src_y)`. |
| `game.trigger_paradrop(house_id, x, y [, american])` | Dispatches a paradrop flight at usable cell `(x, y)`. |
| `game.set_ore(x, y, stage [, tiberium])` | Sets ore/gems at usable cell `(x, y)`: `stage = 0` clears ore; `1..=12` places ore if cell is flat, buildable, non-bridge, and free of buildings/terrain/non-ore overlays. |
| `game.clear_overlay(x, y)` | Clears a non-bridge overlay (walls cleared without refund, ore cleared via resource removal). Refuses bridge cells/overlays. |
| `game.set_terrain(x, y, terrain_type)` / `game.clear_terrain(x, y)` | Places (on clear buildable land) or removes terrain objects on usable cell `(x, y)`. |
| `game.order_group(units, kind, a, b)` | Issues `"move"`, `"attack_move"`, `"attack"`, `"attack_cell"`, `"stop"`, `"deploy"`, `"guard"` or `"scatter"` in array order. Pass a dense one-based array of unit handles or pending unit tokens. Each entry counts as one command. An empty array issues no orders. Gaps, extra keys or a single handle in place of an array fault the batch. |
| `game.defeat_house(house_id [, destroy_units])` | Defeats a contender player house (`destroy_units` defaults to `true`). |
| `game.declare_winner(house_or_array)` | Commits a win for one player house or an array of up to 16 player houses (all other player houses receive a loss). Commands are decoded when the callback finishes, so pass a dedicated array and do not mutate it afterwards in the same batch. When called in `after_tick`, the match finalizes on the next tick; when called in the `start` batch (tick 0), it finalizes at the end of tick 0. |
| `game.declare_draw()` | Commits a draw (all player houses receive a loss) with the same finalization timing as `declare_winner`. |
| `game.notify(text)` | One status message per batch of 1–96 printable ASCII characters (`Mod /` prefix). |
| `game.hud.set(id, record)` | Available only when `"hud": true` is set in the manifest (v2). Inserts or fully replaces a typed HUD widget, choice card, world ring/badge/bar, or minimap marker/ping in this script's namespace. Decoded at batch end — pass fresh table literals per call. See [mod HUD widgets](../game/mod-hud.md). |
| `game.hud.remove(id)` / `game.hud.clear()` | Available when `"hud": true`. Removes one key (idempotent if missing) or clears all HUD records owned by this script. |
| `game.log(value)` | Bounded developer log helper: up to 32 lines per invocation and 160 printable ASCII bytes per line. Surfaces in the dev log and `mod_tool check` JSON `logs` without entering `Program::digest()` or simulation hashes. |

## Keep state and stay within budget

Each batch gets a fresh VM with the shared integer Lua profile. Use local functions, conditionals, `ipairs`, `#`, `//` for integer division and `for i in range(1, 4) do` for an inclusive loop. Use decimal integers and quoted strings. Numeric `for`, floats, `/`, `^` and long bracket strings or comments are rejected. There are no standard libraries, system clock, files, network, dynamic module loading, `load` or `print`.

### Persistent `memory` and lifetime tags

* `memory` persists across batches and saves. Top-level keys must be UTF-8 strings (`<= 128` bytes). In **v1** scripts (`api_version` 1), `memory` holds up to **64** flat scalar entries (integers, booleans, or UTF-8 strings `<= 128` bytes). In **v2** scripts (`api_version` 2), values may also be nested tables (with integer or string keys) up to **depth 4**, **256 total keys**, and **16 KiB weighted size**. Cyclic tables, aliased shared table references, functions, host handles/tokens, or replacing the `memory` global itself stop the script with `VmFault::State`.
* For the v2 `memory` limit of 16 KiB, count both keys and values at every depth. Each integer costs 8 bytes, each boolean 1 byte, and each string 8 bytes plus its UTF-8 length. String keys and values are limited to 128 UTF-8 bytes each. Add 16 bytes per nested table. The root table has no overhead. For example, `memory.score = 1` costs 21 bytes.
* Per-entity tags (`unit.set_tag` / `building.set_tag`) are capped at **512 tagged objects** globally, **8 tags per object**, **32-byte keys**, and **64-byte string values**. Tags are automatically pruned whenever an object is destroyed, sold or despawned, and migrated across `transform`. Decode-time capacity accounting is conservative for `despawn`: when operating at the 512-object cap and freeing a slot for a newly tagged object in the same batch, call `clear_tags` before `despawn`.

### Hard budgets and failure isolation

Packaged scripts can use [declared Lua modules](../game/mod-packages.md#lua-modules-and-shared-libraries). A literal `require("math.step")` shares its result within one gameplay batch. All linked code shares the VM and its limits. The 64 KiB limit applies per file, with 256 KiB of source and 32 modules per entry.

* Source: 64 KiB, 16,384 compiled instructions, 2,048 constants, 128 functions.
* Each invocation has 200,000 units of fuel, an 8 MiB logical Lua heap, 32,768 objects, 4,096 stack slots and a 16 KiB string limit. Prelude initialization is free. Each host query and each `game.order_group` array check costs 500 fuel. Array checks leave the 32 world queries available.
* Each script receives up to **128** matching simulation events per batch plus **one** timer event when due, for at most **129** entries in `game.events`.
* Each of `game.units` and `game.buildings` scans up to **8,192** object records and returns up to **256** entries. Either limit can set the roster’s truncation flag.
* Per-batch action budgets:
  * **128** total commands (including `game.notify` and `game.hud.*`)
  * **64** HUD commands (`game.hud.set` / `remove` / `clear`, when `"hud": true`; per-publisher category caps: 16 screen rows, 8 choices, 4 rings, 16 unit attachments, 8 radar entries)
  * **32** host queries (`r <= 25`, rect area `<= 2048` cells, `<= 64` results per query)
  * **16** spawns (`game.spawn_unit` + `game.spawn_building`), global world cap **4,096** live objects
  * **16** transforms (`unit.transform` + `building.transform`)
  * **8** weapon detonations (`trigger_weapon` / `trigger_weapon_on`)
  * **4** superweapons / paradrops (`trigger_superweapon` / `trigger_paradrop`)
  * **16** shroud/reveal operations
  * **32** terrain/ore/overlay mutations
* A runtime error, exhausted VM/per-batch limit, invalid query, invalid command or invalid memory discards the **entire batch**, including commands, HUD changes, notice, memory edits and PRNG advances. Earlier batches remain committed, except that a faulted HUD publisher also has its prior HUD records and live choice offers retired immediately (while retaining the monotonic choice offer counter). That script stops for the match and reports its one-based position, batch tick and reason while other scripts keep running.
* Dynamic apply-time refusals—such as the 4,096-object global world cap, a blocked spawn cell, or an unsafe `transform`—safely no-op that individual action (and any same-batch follow-up commands on its pending token) without faulting the script or rolling back unrelated commands. A blocked ground-unit `spawn_unit` leaves no unit on the map while deterministically retaining any simulation RNG draws and object IDs consumed during placement creation.
* **Persistent simulation limits** apply from setup in standard skirmishes with mod actions, even without Lua. In other matches, the first v2 script batch that commits actions activates them. The limits are **4,096** live world objects, **4,096** live projectiles, **4,096** live animations shared by ordinary animations, Psychic Dominator lead-in and sweep animations, infantry makers and burning walkers, **512** live lightning-storm clouds, **4,096** live voxel debris pieces, **1,024** live particle systems, **4,096** live particles across all systems, **16,384** foundation cells per placement/deploy, **32** cluster detonations per projectile, **256** debris, bouncing-spawn, meteor-offspring, or middle-event particle requests per event, and a shared **2,048/step** cumulative allowance across secondary operations (extra cluster iterations, shrapnel fragments, airburst children, burning walkers, debris animations/pieces, bouncing-debris spawns, barrel/storm debris, middle-event particles, particle systems, storm clouds, missile-maker replacements, destructible-terrain chain blasts, aircraft firing-spot rings, and ground approach candidates in both the forward and reverse searches). Each ordinary projectile's primary detonation is always preserved even when the secondary allowance is exhausted. The engine also stops collecting diagnostic notes once it has **256**. These notes stay out of saves and state hashes.
* **Scripted object creation** has a separate allowance of **4,096 objects per game step**, shared by all scripts and simulation phases from the start batch through the last post-tick batch. Spawns, reinforcement abilities, transforms, terrain placement, paradrops and spy planes, production, conversions and secondary effects count their full creation sets, including docked aircraft, slaves and passengers. Pack-up counts the returning vehicle and its temporary workers with their own aircraft. The vehicle itself receives no new aircraft. Deferred effects count in the step that attempts creation. Once creation starts, even a discarded placement spends the full set, and removal never refunds it. A reinforcement ability checks placement and capacity before it charges the player or spends this allowance. If the set would exceed the allowance, creation consumes no IDs or creation draws and a transform leaves its source intact. Infantry-making animations, including genetic mutations and bouncing makers, retry on their next due frame. Instant buildings and building transforms skip the free unit granted at construction handover. Normal construction still checks that the free unit would fit within the live-object and ID limits.
* When the animation limit is full, the Psychic Dominator skips the new animation without consuming its object ID or random draws. A skipped lead-in lets the sweep run on the second domination update after launch. A skipped sweep animation lets the final phase start on the next update.
* A capped match allows **512 live disc lasers** and **4,096 deferred virus-death animation playbacks**. Each new disc laser or deferred playback also consumes one operation from the shared **2,048/step** secondary-operation budget.
* **Gap fields** share **65,536 entries** across all running fields. Each covered cell uses one entry. When ending a field restores exploration, the budget also reserves room for a full explored-cell snapshot per player house, including houses that could become hostile later. The engine checks the entire proposed square before starting a field and refuses it as a whole if it would exceed the budget. When the cap activates, it checks running fields in object order and stops any that no longer fit.
* **Radiation fields** share **16,384 cells** (`MAX_SCRIPTED_RAD_CELLS`). Each field counts its spread square clipped to the legal map. Overlapping cells count once per field, and even an empty field uses one entry for its timers. A new field that would exceed the budget is refused in full. A strike on an existing centre tops up its level without changing its spread or using extra space. When the cap activates, the engine keeps fields that fit in creation order, drops excess fields and rebuilds cell radiation from the retained fields if any were dropped.
* A match with mod actions or v2 scripts reserves the last object ID from setup, including before the first action. This keeps read-only matches and later mutations saveable.

## Custom game-mode patterns

### King of the Hill (KOTH)

```lua
-- manifest: { "file": "koth.lua", "events": ["start"], "every": 15, "override_victory": true }
if game.tick == 0 then
    memory.scores = { [0] = 0, [1] = 0 }
    -- Pick a validated usable hill center, falling back to a house start cell or draw.
    local mid = game.map.coordinate_side // 2
    local hx, hy = nil, nil
    if game.cell(mid, mid).usable then
        hx, hy = mid, mid
    else
        local h0 = game.house(0)
        if h0 and h0.start_x and game.cell(h0.start_x, h0.start_y).usable then
            hx, hy = h0.start_x, h0.start_y
        end
    end
    if not hx then
        game.notify("No usable hill cell on this map")
        game.declare_draw()
        return
    end
    memory.hill = { x = hx, y = hy, r = 5 }
    return
end
local hill = memory.hill
local p0 = #game.units_in_radius(hill.x, hill.y, hill.r, { owner = 0, limit = 1 }) > 0
local p1 = #game.units_in_radius(hill.x, hill.y, hill.r, { owner = 1, limit = 1 }) > 0
if p0 and not p1 then
    memory.scores[0] = memory.scores[0] + 1
    house.add_credits(0, 100)
    if memory.scores[0] >= 20 then
        game.notify("House 0 wins King of the Hill!")
        game.declare_winner(0)
    end
elseif p1 and not p0 then
    memory.scores[1] = memory.scores[1] + 1
    house.add_credits(1, 100)
    if memory.scores[1] >= 20 then
        game.notify("House 1 wins King of the Hill!")
        game.declare_winner(1)
    end
end
```

### Wave Survival with seeded PRNG & spawn tokens

```lua
-- manifest: { "file": "waves.lua", "events": ["start"], "every": 30, "units": true, "buildings": true, "override_victory": true }
-- Spawns up to 5 wave attempts (on usable cells); House 0 wins once 5 attempts have run and no wave attackers remain.
-- Replace "MTNK" with any valid mobile unit ID from your active ruleset.
if game.tick == 0 then
    memory.wave = 0
    local mid = game.map.coordinate_side // 2
    if game.cell(mid, mid).usable then
        memory.spawn = { x = mid, y = mid }
    else
        local h1 = game.house(1)
        if h1 and h1.start_x and game.cell(h1.start_x, h1.start_y).usable then
            memory.spawn = { x = h1.start_x, y = h1.start_y }
        else
            game.notify("No usable wave spawn cell on this map")
            game.declare_draw()
            return
        end
    end
    return
end
local h0_alive = false
for _, b in ipairs(game.buildings) do
    if b.owner == 0 then
        h0_alive = true
        break
    end
end
if not h0_alive then
    for _, u in ipairs(game.units) do
        if u.owner == 0 then
            h0_alive = true
            break
        end
    end
end
if not h0_alive and not game.buildings_truncated and not game.units_truncated then
    game.notify("Defenders wiped out!")
    game.declare_winner(1)
    return
end
if memory.wave >= 5 then
    if h0_alive and #game.units_with_tag("wave") == 0 then
        game.notify("House 0 survived all 5 waves!")
        game.declare_winner(0)
    end
    return
end
local sx = memory.spawn.x + game.rand_int(-2, 2)
local sy = memory.spawn.y + game.rand_int(-2, 2)
if not game.cell(sx, sy).usable then
    sx, sy = memory.spawn.x, memory.spawn.y
end
if game.cell(sx, sy).usable then
    memory.wave = memory.wave + 1
    local u = game.spawn_unit("MTNK", 1, sx, sy)
    unit.set_tag(u, "wave", memory.wave)
    local h0 = game.house(0)
    if h0.start_x then
        unit.order_attack_move(u, h0.start_x, h0.start_y)
    end
end
```

Note that `game.units_with_tag("wave")` counts live on-map attackers (assuming wave attackers are not loaded into transports or temporarily warped off-map).

### Capture the Flag (CTF) — carrier loss and flag return

```lua
-- manifest: { "file": "ctf.lua", "events": ["start", "destroyed"], "every": 10, "override_victory": true }
if game.tick == 0 then
    local h0 = game.house(0)
    local h1 = game.house(1)
    if not (h0 and h1 and h0.start_x and h1.start_x) then
        game.declare_draw()
        return
    end
    memory.bases = { [0] = { x = h0.start_x, y = h0.start_y }, [1] = { x = h1.start_x, y = h1.start_y } }
    memory.flags = {
        [0] = { x = h0.start_x, y = h0.start_y, carrier = nil, missing_since = nil },
        [1] = { x = h1.start_x, y = h1.start_y, carrier = nil, missing_since = nil },
    }
    memory.captures = { [0] = 0, [1] = 0 }
    return
end
for _, e in ipairs(game.events) do
    if e.kind == "destroyed" then
        for side in range(0, 1) do
            if memory.flags[side].carrier == e.id then
                -- Drop flag at carrier destruction cell so either team can recover or return it.
                memory.flags[side].carrier = nil
                memory.flags[side].missing_since = nil
                memory.flags[side].x = e.x
                memory.flags[side].y = e.y
            end
        end
    end
end
for side in range(0, 1) do
    local f = memory.flags[side]
    local enemy = 1 - side
    local base = memory.bases[side]
    local carriers = game.units_with_tag("flag", side)
    if f.carrier then
        -- Keep f.carrier assigned while temporarily off-map (e.g. inside a transport).
        -- Resolve the exact recorded carrier ID and clear any stale tags from earlier
        -- carriers that re-emerged after a timeout. If absent for 300 ticks (e.g.
        -- destroyed inside a transport), return the flag to base.
        local c = nil
        for _, u in ipairs(carriers) do
            if u.id == f.carrier then
                c = u
            else
                unit.set_tag(u, "flag", nil)
            end
        end
        if c and c.owner ~= enemy then
            -- A transferred carrier can no longer score for the old owner.
            unit.set_tag(c, "flag", nil)
            f.carrier = nil
            f.missing_since = nil
            if c.owner == side then
                f.x, f.y = base.x, base.y
            else
                f.x, f.y = c.x, c.y
            end
        elseif c then
            f.missing_since = nil
            f.x = c.x
            f.y = c.y
            local home = memory.bases[enemy]
            if (c.x - home.x) * (c.x - home.x) + (c.y - home.y) * (c.y - home.y) <= 9 then
                unit.set_tag(c, "flag", nil)
                f.carrier = nil
                f.x = base.x
                f.y = base.y
                memory.captures[enemy] = memory.captures[enemy] + 1
                if memory.captures[enemy] >= 3 then
                    game.declare_winner(enemy)
                end
            end
        elseif not f.missing_since then
            f.missing_since = game.tick
        elseif game.tick - f.missing_since >= 300 then
            f.carrier = nil
            f.missing_since = nil
            f.x = base.x
            f.y = base.y
        end
    else
        for _, stale in ipairs(carriers) do
            unit.set_tag(stale, "flag", nil)
        end
        local dropped = f.x ~= base.x or f.y ~= base.y
        if dropped and #game.units_in_radius(f.x, f.y, 2, { owner = side, limit = 1 }) > 0 then
            -- Friendly touch returns a dropped flag to its home base.
            f.x = base.x
            f.y = base.y
        else
            local nearby = game.units_in_radius(f.x, f.y, 2, { owner = enemy, limit = 1 })
            local u = nearby[1]
            -- A transferred carrier may still have the other flag until this batch ends.
            if u and not (u.tags and u.tags.flag ~= nil) then
                unit.set_tag(u, "flag", side)
                f.carrier = u.id
                f.missing_since = nil
            end
        end
    end
end
```

### Control Points — contested capture and permanent ownership

```lua
-- manifest: { "file": "control_points.lua", "events": ["start"], "every": 15, "override_victory": true }
if game.tick == 0 then
    local mid = game.map.coordinate_side // 2
    if not game.cell(mid, mid).usable then
        game.declare_draw()
        return
    end
    memory.tickets = { [0] = 0, [1] = 0 }
    local b = game.spawn_building("GAPILL", 0, mid, mid, true)
    building.set_tag(b, "cp", true)
    return
end
local cps = game.buildings_with_tag("cp")
if #cps == 0 then
    -- Deterministic fallback if the control point could not be placed or was destroyed.
    if memory.tickets[0] > memory.tickets[1] then
        game.declare_winner(0)
    elseif memory.tickets[1] > memory.tickets[0] then
        game.declare_winner(1)
    else
        game.declare_draw()
    end
    return
end
local cp = cps[1]
local p0 = #game.units_in_radius(cp.x, cp.y, 5, { owner = 0, limit = 1 }) > 0
local p1 = #game.units_in_radius(cp.x, cp.y, 5, { owner = 1, limit = 1 }) > 0
if p0 and not p1 then
    building.set_owner(cp, 0) -- also detaches any mind-control link
    memory.tickets[0] = memory.tickets[0] + 1
    if memory.tickets[0] >= 30 then game.declare_winner(0) end
elseif p1 and not p0 then
    building.set_owner(cp, 1)
    memory.tickets[1] = memory.tickets[1] + 1
    if memory.tickets[1] >= 30 then game.declare_winner(1) end
end
```

### Regicide — tracked king destruction

```lua
-- manifest: { "file": "regicide.lua", "events": ["start", "destroyed"], "every": 1, "houses": true, "override_victory": true }
local function find_open_cell(sx, sy, budget)
    local occ = {}
    for _, u in ipairs(game.units_in_rect(sx - 2, sy - 2, sx + 2, sy + 2)) do
        occ[u.x * 1024 + u.y] = true
    end
    for _, b in ipairs(game.buildings_in_rect(sx - 2, sy - 2, sx + 2, sy + 2)) do
        for by in range(0, b.height - 1) do
            for bx in range(0, b.width - 1) do
                occ[(b.x + bx) * 1024 + (b.y + by)] = true
            end
        end
    end
    local checked = 0
    for dy in range(-2, 2) do
        for dx in range(-2, 2) do
            if checked >= budget then return nil, nil end
            local cx = sx + dx
            local cy = sy + dy
            if not occ[cx * 1024 + cy] then
                checked = checked + 1
                if game.cell(cx, cy).usable then
                    return cx, cy
                end
            end
        end
    end
    return nil, nil
end
if game.tick == 0 then
    memory.kings = {}
    local count = 0
    memory.king_ids = {}
    memory.missing_since = {}
    local players = {}
    for _, h in ipairs(game.houses) do
        if h.role == "player" and not h.removed and not h.observer and h.start_x then
            players[#players + 1] = h
        end
    end
    -- Keep total host queries (2 rect queries + cell checks per player) within 32.
    local cell_budget = 1
    if #players > 0 then
        local rem = 32 - (#players * 2)
        if rem > #players then cell_budget = rem // #players end
    end
    for _, h in ipairs(players) do
        local kx, ky = find_open_cell(h.start_x, h.start_y, cell_budget)
        if kx then
            local k = game.spawn_unit("MTNK", h.id, kx, ky)
            unit.set_tag(k, "king", h.id)
            unit.set_armour(k, 50)
            memory.kings[h.id] = true
            count = count + 1
        end
    end
    if count < 2 then game.declare_draw() end
    return
end
local destroyed_ids = {}
for _, e in ipairs(game.events) do
    if e.kind == "destroyed" then destroyed_ids[e.id] = true end
end
local lost = {}
for _, h in ipairs(game.houses) do
    if memory.kings[h.id] and not h.defeated then
        -- Spawn tokens have no ID. Discover each king from tick 1 onwards.
        local kid = memory.king_ids[h.id]
        if not kid then
            local ks = game.units_with_tag("king", h.id)
            if #ks > 0 then
                kid = ks[1].id
                memory.king_ids[h.id] = kid
            end
        end
        -- A destroyed event has no tags. Only a known ID proves a king died.
        -- Allow 300 ticks off-map, including before the first sighting.
        local since = memory.missing_since[h.id]
        if kid and destroyed_ids[kid] then
            game.defeat_house(h.id, true)
            lost[h.id] = true
        elseif kid and game.unit_by_id(kid) then
            memory.missing_since[h.id] = nil
        elseif not since then
            memory.missing_since[h.id] = game.tick
        elseif game.tick - since >= 300 then
            game.defeat_house(h.id, true)
            lost[h.id] = true
        end
    end
end
local alive = {}
for _, h in ipairs(game.houses) do
    if memory.kings[h.id] and not h.defeated and not lost[h.id] then alive[#alive + 1] = h.id end
end
if #alive == 1 then
    game.declare_winner(alive[1])
elseif #alive == 0 then
    game.declare_draw()
end
```

### Direct Strike / Tug-of-War — periodic lane spawning

```lua
-- manifest: { "file": "tug_of_war.lua", "api_version": 2, "events": ["start"], "every": 45 }
if game.tick == 0 then
    local h0 = game.house(0)
    local h1 = game.house(1)
    if not (h0 and h1 and h0.start_x and h1.start_x) then return end
    memory.lanes = { [0] = { x = h0.start_x, y = h0.start_y }, [1] = { x = h1.start_x, y = h1.start_y } }
    return
end
if not memory.lanes then return end
for side in range(0, 1) do
    local enemy = 1 - side
    local src = memory.lanes[side]
    local dst = memory.lanes[enemy]
    local occ = {}
    for _, u in ipairs(game.units_in_rect(src.x - 2, src.y - 2, src.x + 2, src.y + 2)) do
        occ[u.x * 1024 + u.y] = true
    end
    for _, b in ipairs(game.buildings_in_rect(src.x - 2, src.y - 2, src.x + 2, src.y + 2)) do
        for by in range(0, b.height - 1) do
            for bx in range(0, b.width - 1) do
                occ[(b.x + bx) * 1024 + (b.y + by)] = true
            end
        end
    end
    local squad = {}
    local checked = 0
    for dy in range(-2, 2) do
        for dx in range(-2, 2) do
            if #squad < 2 and checked < 12 then
                local sx = src.x + dx
                local sy = src.y + dy
                if not occ[sx * 1024 + sy] then
                    checked = checked + 1
                    if game.cell(sx, sy).usable then
                        squad[#squad + 1] = game.spawn_unit("MTNK", side, sx, sy)
                        occ[sx * 1024 + sy] = true
                    end
                end
            end
        end
    end
    if #squad > 0 then
        game.order_group(squad, "attack_move", dst.x, dst.y)
    end
end
```

## Check and reproduce

Run [mod_tool check](../game/mod-authoring.md#run-the-checker) with a game folder. The default sample runs up to 90 ticks. Use `--ticks` to sample longer and `--seed` to vary the match. A sampled script fault fails the check. The `scripts` count is separate from the `lua` opponent flag. Each entry in `script_activations` counts successful batches for one gameplay script in global order, including any start batch.

Unshared rooms, Deathmatch and the map viewer exclude gameplay Lua. In rooms sharing ZIPs, the start handshake binds the exact ZIPs, ordered program identities and mod options. A reconnect uses the same accepted programs and restores the snapshot's memory, PRNG state, world extensions, mod HUD state and faults. Saves retain the ordered program identifiers, memory, PRNG state, power offsets, tags, `override_victory`, mod HUD records/offer counter and fault state. Replays identify the inputs and rerun the match. Both preserve the chosen options. Script sources come from the original ZIPs, which players can [include in either file](../match-files.md#take-mods-with-you).

## Measure the cost

From the repository root, run the [release benchmark](../../crates/sim-gate/examples/gameplay_bench.rs).

```sh
cargo run --release --locked -p glasnost-sim-gate --example gameplay_bench
```

Compare rows with the same hit count. Timing covers `Game::step`, excluding script compilation, shot setup, rendering and hash checks.
