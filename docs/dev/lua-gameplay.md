# Gameplay Lua for mods

Give a vehicle a last stand, reward a capture, tune reinforcements or schedule a repair pulse. A gameplay program can see and change units on **all sides**, including units under shroud. It runs automatically in regular local skirmishes, Watch games and [rooms sharing the ZIP](../multiplayer.md#play-with-a-mod). Every player can review the script notice before accepting. A [Lua opponent](lua-ai.md) gets its own player's view and issues orders. A [map script](lua-mapgen.md) runs during map generation. Each has a separate environment.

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

Zip those two files at the root. Choose **Mods → Add ZIP → Apply → Skirmish** on desktop or web. No AI selection is required. To reset the ability, start a new match. To try an edit, choose **Replace ZIP** (**Replace** on narrow screens) on the mod’s row, pick the new ZIP and choose **Apply**.

The [Second Wind download](../../site/mods/Second-Wind.zip?raw=1) includes a complete duel with a per-vehicle version of this ability. See its [manifest](../../crates/app/examples/second_wind/content/mod.json), [Lua source](../../crates/app/examples/second_wind/content/wind.lua) and [play instructions](../game/mod-packages.md#play-second-wind).

## Choose when to run

Add up to four entries to `scripts` in [mod.json](../game/mod-packages.md). The four-script limit also applies to the [combined active list](../game/mod-packages.md#combine-mods). Each entry names a distinct UTF-8 `.lua` file from the ZIP. Code runs at file scope once per batch. Only declared files compile, and selecting a package never executes its gameplay code.

| Field | Meaning |
| --- | --- |
| `file` | Required ZIP path. A file can serve only one role. |
| `events` | Optional array of unique names from the table below, excluding `timer`. |
| `every` | Optional integer from 1 to 1,000,000. Add a timer at that interval in simulation ticks. |
| `units` | Optional boolean, default `false`. Include the bounded roster on each invocation. |

Supply at least one event or an interval. This entry requests a separate start call, two kinds of hit and a periodic timer.

```json
{"file":"wind.lua","events":["start","damaged","destroyed"],"every":15,"units":true}
```

| `e.kind` | When it occurs | Extra fields |
| --- | --- | --- |
| `"start"` | Once at tick zero, before the first AI decision and simulation tick | None. Request the roster to inspect starting forces. |
| `"entered"` | A live mobile unit enters the map in play, including re-entry after transport | Unit fields below |
| `"captured"` | An on-map mobile unit changes owner | `previous_owner` when known |
| `"damaged"` | A standard combat hit reduces a live mobile unit's HP and it survives that hit | `before`, optional `attacker_id` and `attacker` |
| `"destroyed"` | A lethal combat hit on a live mobile unit | Same hit fields, `health = 0` and no `unit` |
| `"timer"` | At each positive multiple of `every`, after any unit events | None |

Setup placement, buildings, terrain, healing, property setters and disappearance without a combat hit do not generate these unit events. A sinking or crashing unit is already lost, even if it retains HP. A death weapon can complete nested hits before the original killing hit completes.

After each tick, including the final one, the engine delivers one batch to each interested script in ZIP order, then manifest order. Each program has separate memory. With no matching event or timer the script does no work. `start` is its own batch. The timer follows the simulation, so pausing also pauses it.

The main menu warns when two enabled scripts have identical source text, event subscriptions, timer and roster settings. Open **Mods** to find each mod and script number. Both still run and count towards the four-script limit. For example, the standalone Second Wind duel already includes the ability in the separate Second Wind Ability add-on.

## Read the batch

* `game.version` is `1`. `game.tick` counts completed ticks.
* `game.events` is a one-based array in simulation order. Each script receives the first 128 unit events matching **its** subscriptions. `game.dropped` counts additional matches for this script in this batch. The timer still arrives last. A script listening only for captures has its own allowance even during a flood of damage.
* Each unit event has `id`, `name`, `unit_kind`, `owner` when known, cell `x` and `y`, and `health`. These are facts at the event. The name is the rules ID, limited to 96 UTF-8 bytes. Owners are zero-based house indices. A hit's `before` is HP immediately before the hit.
* `e.unit` is the subject's **current** handle if still eligible. `e.attacker` works the same way for the source of a hit. They can be `nil`, for example when a second hit killed the subject this tick, the attacker was a building or the unit boarded a transport. Always check handles before writing. Multiple references to the same unit share one table in a batch.
* With `units: true`, `game.units` lists live on-map infantry, vehicles (including ships) and aircraft in ascending object ID order. It holds at most 256 units, scanning at most 8,192 object records. `game.units_truncated` warns that the roster or scan reached its limit. Without the option both fields are `nil`. Event handles are resolved independently of these caps.

Each handle `u` exposes `id`, `name`, `kind` (`"vehicle"`, `"infantry"` or `"aircraft"`), `owner` when known, `x`, `y`, `health`, `max_health`, `firepower`, `armour` and optionally `speed`. The last three are instance multipliers rounded to whole percentages. Use `u.id` to recognise a unit in a later batch. IDs and fields on their own grant no write access.

Roster entries, event subjects and attackers share these read-only combat values. They reflect the live unit when the script’s batch begins.

| Field | Meaning |
| --- | --- |
| `u.rank` | Current experience rank, one of `"rookie"`, `"veteran"` or `"elite"`. |
| `u.ammo` | Current rounds. Zero means empty and −1 means unlimited. |
| `u.reload_left` | Stored reload countdown in ticks, or `nil` if it has never started. Damage can set this on any unit. Only vehicles use it for automatic reload. It can pause while moving or fall below zero at full ammo. |
| `u.rearm_until` | Absolute tick when the rearm delay ends, initially zero. The deadline can be in the past. Other conditions can still prevent firing. |

For example, `u.rank == "elite" and u.ammo ~= 0 and game.tick >= u.rearm_until` selects elite units with ammunition whose rearm delay has passed. Check for a live handle before reading these fields.

## Request changes

| Call | Argument and effect |
| --- | --- |
| `unit.set_health(u, hp)` | Whole HP from 1 to `u.max_health`. Cannot kill or resurrect. |
| `unit.repair(u, amount)` | Positive integer up to 2,147,483,647. Adds HP up to maximum. |
| `unit.set_firepower(u, percent)` | Outgoing firepower. 150 means 1.5 times the base factor. |
| `unit.set_armour(u, percent)` | Higher armour reduces damage for hits that apply defences. |
| `unit.set_speed(u, percent)` | Movement factor for units with `u.speed`, using drive, walk or hover movement. |
| `game.notify(text)` | One message per batch of 1–96 printable ASCII characters. Appears with a `Mod /` prefix when the status font is available. |
| `game.log(value)` | Bounded developer log helper: up to 32 lines per invocation and 160 printable ASCII bytes per line. Surfaces in the dev log and `mod_tool check` JSON `logs` without entering `Program::digest()` or simulation hashes. |

All percentage arguments are whole numbers from 25 to 300. They **replace** the same per-instance bonuses used by crates. Use 100 to reset. Other modifiers such as terrain still apply. The engine does not undo a change after a timer expires. The script must do that itself.

Assigning to a handle's fields edits the Lua copy only. Setters queue changes against the original table identity. A copied table or a numeric ID fails validation. Snapshots stay fixed until the batch finishes. After successful validation, changes apply in issue order, so repeated repairs add up and the last absolute setter wins. Later scripts see earlier scripts' committed changes. Changes never trigger further script calls in the same tick.

## Keep state and stay within budget

Each batch gets a fresh VM with the shared integer Lua profile. Use local functions, conditionals, `ipairs`, `#`, `//` for integer division and `for i in range(1, 4) do` for an inclusive loop. Use decimal integers and quoted strings. Numeric `for`, floats, `/`, `^` and long bracket strings or comments are rejected. There are no standard libraries, host callbacks, system clock, random generator, files, network, `require`, `load` or `print`. Use `game.log(value)` for non-hashed diagnostics (installed separately so it does not consume user VM fuel).

Only `memory` persists. Each script has its own table of up to 64 string keys with integer, boolean or string values. Keys and strings are UTF-8, at most 128 bytes each. Remove a key by assigning `nil`. Keep the table itself. Storing handles, tables or functions, using numeric keys, or replacing `memory` stops the script. Track a small set of active abilities and clear spent entries when appropriate. For a large army, plan for dropped events and units outside the roster.

* Each file is limited to 64 KiB, 16,384 compiled instructions, 2,048 constants and 128 functions. The compiler also bounds nesting.
* Each invocation has 200,000 units of VM fuel, 8 MiB of logical Lua heap, 32,768 objects, 4,096 stack slots and a 16 KiB string limit. These limits bound work and allocations. They do not guarantee a frame time.
* At most 128 commands per batch, including a notice. When reacting to many units, limit the number of changes, especially when making several calls per unit. Prefer event handles and infrequent timers. Request a roster only when needed.
* A runtime error, exhausted limit, invalid command or invalid memory discards the **entire batch**, including its message and memory edits. Earlier batches remain committed. That script stops for the match and reports its one-based position across all enabled ZIPs, batch tick and reason. In a multi-mod game the display also identifies the package and local script number. On a narrow screen, long package names can follow in a separate message. Tick zero means the start batch. Narrow screens shorten the message to keep simultaneous errors visible. Check the game log for the full diagnostic. Other scripts keep running. Script messages are suppressed while a new fault is displayed. Messages never enter the game hash.

## Check and reproduce

Run [mod_tool check](../game/mod-authoring.md#run-the-checker) with a game folder. The default sample runs up to 90 ticks. Use `--ticks` to sample longer and `--seed` to vary the match. A sampled script fault fails the check. The `scripts` count is separate from the `lua` opponent flag. Each entry in `script_activations` counts successful batches for one gameplay script in global order, including any start batch. Several hits and a timer in one batch count once. A script can run without using an ability, so also check the effect and its expiry in play.

Unshared rooms, Deathmatch and the map viewer exclude gameplay Lua. In shared rooms, the start handshake binds the exact ZIPs and the ordered program identities. A reconnect uses the same accepted programs and restores the snapshot’s memory and faults. Saves retain the ordered program identifiers, memory and fault state. Replays identify the inputs and rerun the match. Neither carries executable code. Keep the same build, resolved rules, map, exact script sources, order, options and any AI strategy. For local skirmishes, the engine APIs `Game::load_with_scripts` and `Game::run_replay_with_scripts` require those programs from an explicit local selection. The headless `ai-tournament`, `ai-replay` and `path-report` commands accept `--mod ZIP` and `--mod-dir DIR` (repeatable in load order; `ai-tournament` and `ai-replay` also accept `mod=ZIP` / `mod-dir=DIR`) to load gameplay mods and reproduce their recordings. The `--lua-ai` option supplies only an opponent.

## Measure the cost

From the repository root, run the [release benchmark](../../crates/sim-gate/examples/gameplay_bench.rs).

```sh
cargo run --release --locked -p glasnost-sim-gate --example gameplay_bench
```

Compare rows with the same hit count. The base has no Lua. An idle subscriber gets no matching events. The timer requests a roster every 15 ticks, so check the mean and 95th percentile as well as the median. A no-op script pays for building the batch but issues no commands. The write cases update memory and set firepower on every delivered hit.

The 16-hit case uses event handles alone. The 160-hit case runs four scripts, each requesting a full 256-unit roster and receiving 128 events with 32 dropped. It exercises the limits on a busy tick. Timing covers `Game::step`, excluding script compilation, shot setup, rendering and hash checks. Each of seven runs rotates the test order, warms up for 30 ticks and measures 180 ticks. Results depend on the machine and the work each script does.
