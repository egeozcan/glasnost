# Writing Lua opponents

In **Skirmish**, set a computer's **Script** to **Lua** and choose its **Difficulty**.
For a match you can observe, switch **You** to **AI** and choose **Watch game**.
The bundled strategy [Tide](../../crates/deterministic/ai/src/lua/tide.lua) builds by role,
sends scouts to likely bases and attacks visible enemies. It works with the game's own
rules loader. No original AI files are required. Tide is a starting point for authors.
It has no naval transport plan or special-ability controls.

Use [gameplay Lua](lua-gameplay.md) to add abilities that can affect both sides
of a match. They run independently of the selected opponents.

## Try a change

From the repository root, copy Tide and run a short tournament on the synthetic map.
This needs no installation or graphics device.

```sh
cp crates/deterministic/ai/src/lua/tide.lua my-bot.lua
cargo build --release -p glasnost-tools --bin glasnost-headless
target/release/glasnost-headless ai-tournament entrants=lua:hard,default \
    lua=my-bot.lua ticks=6000 out=local-lane/my-duel
target/release/glasnost-headless ai-replay \
    local-lane/my-duel/replays/game-000.replay lua=my-bot.lua
```

Compare the hash to game 0 in `local-lane/my-duel/report.txt`. Try changing the wave
size near the top of your copy. Re-run the tournament with a new output directory
to keep the first report. The executable can stay the same.

For a desktop match, add `--lua-ai my-bot.lua` to your usual `glasnost --game`
command. The native client reads one UTF-8 file at launch. Restart it after editing.
All Lua seats in a local regular skirmish use that program with separate memory.
For desktop or browser play, put the same file in a [mod package](../game/mod-packages.md)
as legacy `ai` (last enabled wins) or inside `ais` (up to 16 named Lua AIs across enabled mods, selectable per computer seat).
Choose **Mods → Add ZIP → Apply** and the first computer starts on **Lua**.
`glasnost-headless` supports `--mod ZIP` and `--mod-dir DIR` (repeatable in load order) in `ai-tournament`, `ai-replay` and `path-report`; `ai-tournament` and `ai-replay` also accept `mod=ZIP` / `mod-dir=DIR`.
In [shared rooms](../multiplayer.md#play-with-a-mod) that include an opponent,
choose **Mod Lua** for that strategy. Other rooms use the bundled strategy.
The desktop `--lua-ai` override stays local. Deathmatch retains
its own tactics. Maps, asset folders and replays never select or load script files.

## One decision

A fresh Lua environment runs the file from the top once every 15 simulation ticks,
staggered by house. The host supplies `game`, `memory`, `order`, `ipairs` and
`range`. This complete example deploys, builds one power plant and places it.
It reacquires the yard and sidebar icons every time. Try it in a fixture tournament.

```lua
if game.version ~= 1 then return end
memory.turns = (memory.turns or 0) + 1
local yard
for _, unit in ipairs(game.own) do
    if unit.role == "mcv" then order.deploy(unit) end
    if unit.role == "yard" then yard = unit end
    if unit.role == "power" then return end
end
if not yard then return end

for _, item in ipairs(game.icons) do
    if item.role == "power" then
        if item.ready then
            order.place_near(item, yard)
        elseif item.available and (item.stage == 0 or item.on_hold)
               and item.price <= game.credits then
            order.build(item)
        end
        return
    end
end
```

Tables in the lists are handles for **this decision only**. Pass the original table to
an order. A copy with identical fields cannot stand in for it. Changing a field changes
your local copy only. Lists use one-based indices. Their order can change as pieces
appear or move. Keep facts such as a destination's `x` and `y` in `memory`, then find
the actors again next time. Assign `nil` to forget a key. Other globals disappear.

## Player view, version 1

| Field on `game` | Meaning |
| --- | --- |
| `version`, `tick` | API version and simulation tick about to run |
| `difficulty` | `"easy"`, `"normal"` or `"hard"` for this seat. Use it to change tactics. It grants no bonuses. |
| `credits`, `power`, `drain` | Own funds, power output and demand |
| `starting_credits` | Starting funds selected in the lobby |
| `bases`, `crates`, `short_game`, `superweapons`, `build_off_ally`, `redeploy` | Match options, all booleans |
| `map` | `width`, `height`, lowercase `theater`, `water_percent` and `starts` |
| `own` | Up to 256 selectable own pieces. Each has `x`, `y`, `kind`, `role`, `name`, `relation = "own"`, `health` (percent) and `resting` (idle, guard, area guard or stop). |
| `contacts` | Up to 256 visible selectable contacts. Same position and type fields, with `relation` of `"enemy"`, `"ally"` or `"neutral"`. No health, orders or resting flag. |
| `icons` | Up to 192 own sidebar offers, each with `kind`, `role`, `name`, `price`, `queued` (displayed count or 0), `available` (icon lit), `stage` (clock stage or 0), `ready` and `on_hold` |
| `ore` | Up to 64 explored resource cells with `x` and `y`, in map scan order |

`kind` is `building`, `vehicle`, `infantry`, `aircraft` or `other`. `role` is an
estimate from the loaded rules (overridable via optional [`ai_role`](../game/rules-files.md#format-reference)), one of `mcv`, `yard`, `power`, `refinery`,
`barracks`, `factory`, `harvester`, `army` or `other`. `name` is the type name
from those rules, limited to 96 UTF-8 bytes. Base vehicles and yards come first in
the piece lists, followed by other pieces in cell order. Filtering precedes truncation.

Positions are isometric game cells. `width` and `height` describe the diamond,
so they are not independent maximum coordinates. `map.starts` contains at most eight
numbered preview markers, each with `number`, `x` and `y`. These are approximate
cells projected from the preview, with no occupants or assigned houses.
`water_percent` estimates the fraction of blue-dominant pixels uploaded by the map picker, rounded
to a whole percent. Artwork, snow and custom palettes can mislead it. A missing,
all-black or incorrectly sized image gives `nil` water and an empty list. The picker
can show a marker with a missing coordinate defaulted to zero during import.
Lua uses the same default and skips markers that cannot be projected onto the map.
Scout to learn more.

Observation uses the seat's own skirmish shroud and detection rules. A building
can become visible through a foundation cell. The host withholds contacts excluded
by the player's cursor rules, including invisible types, as well as units currently
shown in disguise. Watch mode's extra visibility never enters the
snapshot. No engine IDs, seed, opponent balances, production queues, private
waypoints, terrain grid or live world queries are available.

## Orders

| Call | Player action |
| --- | --- |
| `order.deploy(unit)`, `order.stop(unit)`, `order.guard(unit)`, `order.scatter(unit)` | Press the corresponding command key for one own piece |
| `order.move(unit, x, y)`, `order.attack_move(unit, x, y)` | Click a cell, including a scouting destination in shroud |
| `order.attack(unit, contact)` | Attack a visible non-allied contact |
| `order.harvest(unit, field)` | Click a resource cell from `game.ore` |
| `order.build(icon)` | Left-click to start, queue or resume production, or release a completed unit |
| `order.hold(icon)`, `order.cancel(icon)` | Right-click when it would hold or cancel respectively. A running item needs a hold first. |
| `order.place(icon, x, y)` | Place a completed building at the given cursor cell, using the player's preview |
| `order.place_near(icon, building)` | Try a fixed sequence of cursor positions around an owned building until a preview passes |

Orders have no return value. The host resolves them after the decision. A blocked move
may pick a nearby cell just as a player's click would. Placement requires explored
ground across the entire foundation rectangle, even for tiles. There are at most 512 placement previews
per decision. Unavailable actions, missing funds and blocked locations follow the normal
game rules. Check the next snapshot and try again if appropriate.

## Language, limits and diagnostics

The game uses Moonseed's Lua 5.4 interpreter in a restricted integer profile. Use
functions, locals, tables, conditionals, `while`, `repeat` and generic loops.
`ipairs(list)` walks consecutive entries. `for i in range(1, 5) do ... end` walks
ascending integers including both ends. Use decimal integer literals, `//` for
division, quoted strings and `--` line comments. The compiler rejects floating
point, exponent and hex literals, `/`, `^`, numeric `for` and long brackets.
There are no standard libraries, file or network operations, timers, randomness,
dynamic module loading, debug hooks or printing. For debugging, call `game.log(value)`
(up to 32 lines per invocation, 160 printable ASCII bytes per line); it writes to
the dev log and `mod_tool check` JSON `logs` without stealing user VM fuel or
affecting `Program::digest()` or simulation hashes.

Packaged scripts can use [declared Lua modules](../game/mod-packages.md#lua-modules-and-shared-libraries). A literal `require("math.step")` shares its result within one AI decision. All linked code shares the VM and its limits. The 64 KiB limit applies per file, with 256 KiB of source and 32 modules per entry.

- Source is limited to 64 KiB, 32 levels of block and delimiter nesting, 128 functions,
  2,048 constants per function and 16,384 instructions in total.
- A decision has 200,000 units of VM fuel, 8 MiB of logical heap, 32,768 live objects,
  4,096 stack slots, 16 KiB per string and 64 requests.
- `memory` takes up to 64 string keys with integer, boolean or string values.
  Keys and text values are UTF-8 up to 128 bytes each. Do not replace the table itself.

A bad source file fails at launch with a compilation diagnostic. A runtime error,
bad handle, malformed argument, invalid memory or exceeded quota discards the entire
decision and stops that seat. The match can continue. The client reports the error
once. A tournament reports a failed game and returns an error. An ordinary refusal
by the game leaves the seat active.

## Saves and replays

Keep the exact Lua file, including comments and whitespace. The game saves private
memory, faults, the public map summary and a program digest. It saves no source or
VM. For Lua games the replay's rules identifier gains a suffix covering the API
version, trusted helpers, source and public map summary. The underlying simulation
rules hash is unchanged. The loader rejects a different strategy or a replay with
a different preview summary before running a decision.

For a pathing report from a custom match, supply the strategy explicitly with
`glasnost-headless path-report FILE --lua-ai my-bot.lua` (or `--mod ZIP` / `--mod-dir DIR` for a mod package). The snapshot includes
the program identity, even when captured before the first tick. With `--any-build`,
the tool still checks your file and API version. A change to the bundled Tide alone
does not invalidate a report from a custom strategy.

Engine hosts can call `Game::set_lua_program` before the first local skirmish tick,
then supply the same `Program` to `Game::load_with_lua` and
`Game::run_replay_with_lua`. The ordinary entry points use Tide. Ordinary network
games include the bundled program in the setup fingerprint when a Lua seat is present.
Shared games bind the accepted files and the active program identities.
`Game::install_room_scripts` applies the selected programs before the first tick.
`Game::restore_room` takes the same programs from the receiving client’s fresh game.

For a mod that also includes [gameplay scripts](lua-gameplay.md#check-and-reproduce),
pass `--mod ZIP` or `--mod-dir DIR` (in load order) to `ai-tournament`, `ai-replay` or `path-report` so the engine receives both AI and gameplay programs.

When extending the API, update the projection, order translation and tests together.
Keep the VM independent of the world. Check the [Lua tests](../../crates/deterministic/ai/src/lua/tests.rs)
and run `cargo xtask gate` for the native and WebAssembly match. Bump `VERSION` for
incompatible API changes.
