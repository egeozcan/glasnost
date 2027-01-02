# Writing Lua map generators

Choose **Skirmish → Choose map → Generate map** on desktop or web. Pick a design,
number of starts, size and theater. Type a seed and press **Preview**, or use
**Reroll** to try another seed. **Use map** puts that exact preview into the
local map list and selects it. Play or watch a game as usual. **Back** discards
a draft. You can keep one generated map at a time until you switch folders,
load or remove a mod, change a mod option, or quit. Use the map picker to switch between layouts.
No files are added to the game folder. To [play the accepted layout together](../multiplayer.md#play-with-a-mod),
return to the main menu and host a room. Choose **Share map and host** or
**Share ZIP and map**. Peers load the exact finished layout without running a
generator. A shared ZIP still contains every file you packed, including designs.

For scripts that react to events during a match, see [gameplay Lua](lua-gameplay.md).

## Four starting points

The mounted pack's pair appears first. Try the same seed with each design.
Both pairs work in either supported pack.

| Designed for | Script | What to look for |
|---|---|---|
| Yuri's Revenge | [Switchyard](../../crates/mapgen/scripts/yr/switchyard.lua) | Left and right reflections. Where are the two wide canal crossings? |
| Yuri's Revenge | [Shatter Sea](../../crates/mapgen/scripts/yr/shatter-sea.lua) | Crooked channels and a chain of islands. Scout for the closest gems. |
| Free Pack | [Tidal Loom](../../crates/mapgen/scripts/free/tidal-loom.lua) | A rotating pinwheel of causeways. Two starts match under a half turn, four and eight under a quarter turn. |
| Free Pack | [Wild Bloom](../../crates/mapgen/scripts/free/wild-bloom.lua) | Overlapping pools, winding trails and crystal seams. Watch for flanking routes through the wetlands. |

Gold means ore, pink means gems and blue means water. The markers give the start
numbers you can choose in setup. Symmetry covers ground, resource stages and
the set of starts. Individual artwork variants and events during play can differ.

## Run your own file

Save this as `my-map.lua`. It floods a circular basin and cuts a causeway
from each base to a shared gem field.

```lua
map.require_version(1)
local r = map.radius
local width = map.rand(2, 5)
map.disc(0, 0, r // 2, "water")
local homes = map.ring(r - 20)
local mines = map.ring(r - 38)
for _, p in ipairs(homes) do
    map.line(p.x, p.y, 0, 0, width, "pave")
end
map.disc(0, 0, 8, "sand")
map.disc(0, 0, 4, "gems", 7)
for i, p in ipairs(homes) do
    map.base(p.x, p.y, mines[i].x, mines[i].y)
end
```

Add `--lua-map my-map.lua` to your desktop game's command. For example, from
the repository root after a release build, run

```sh
target/release/glasnost --game --game-dir "GAME_FOLDER" --lua-map my-map.lua
```

You can also combine `--lua-map` with one or more `client_only: true` cosmetic `--mod` or `--mod-dir` packages (for example a custom [tilesets](../game/mod-packages.md#custom-terrain-tilesets--biomes-tilesetsjson) pack providing the biome selected by `map.biome(slug)`). Gameplay mods (`rules`, `ai`, `maps`, `scripts`, `generators`) remain rejected alongside `--lua-map`.

Open **Generate map**. It starts on **Custom** and previews your file.
Try changing `width` to `2`, replacing `"pave"` with `"green"`,
or moving the random draw inside the loop to
give each arm a different width. Save the file and restart the same executable.
The desktop client reads only the file you name at launch. If the file needs
a particular number of starts, choose that number and press **Preview**.
A file error appears under **Custom**. Use the Design arrows to switch back
to a bundled script.

To share one or more designs for the browser and desktop, list the same Lua
files in the `generators` array of a [mod package](../game/mod-packages.md).
**Generate map** starts on the first mod design. Use the arrows to switch
between your designs and the built-ins.

## API versions 1 and 2

The file runs once from the top in a fresh integer Lua environment per preview.
Begin your drawing with `map.require_version(1)` or `map.require_version(2)`. The host checks this declaration
exactly once. Ignore return values from drawing calls. There is no update callback.
The result goes through the usual map loader when you start a game.

### API version 2 additions

Declare `map.require_version(2)` to unlock elevation, trees and neutral structures (rejected by the host under version 1):

| Call | Effect |
| --- | --- |
| `map.elevate(x, y, radius, level)` | Raise a filled circle to elevation `level` (`0..=8`) |
| `map.elevate_rect(x, y, x2, y2, level)` | Raise an inclusive rectangle to elevation `level` (`0..=8`) |
| `map.tree(x, y, variant)` | Place a tree (`variant >= 1`, up to `1,024` trees) on dry non-resource ground outside start clearings and structures |
| `map.structure(x, y, role)` | Place a non-overlapping neutral structure (up to `256`); `role` is `"oil"`, `"hospital"`, `"airport"`, `"bunker"` or `"tech"` |
| `map.has_trees()` | Whether the active theater palette provides trees |
| `map.has_structure(role)` | Whether the active palette provides that neutral structure role |

Both API versions also expose:

| Call | Effect |
| --- | --- |
| `map.log(value)` | Emit up to 32 developer log lines per preview (160 printable ASCII bytes each), surfaced in `mod_tool check` and `mod_tool map` JSON `logs` without affecting determinism |
| `map.biome(slug)` | Request a client-side cosmetic biome slug (`1–48` lowercase ASCII letters, digits, `.`, `_` or `-`, starting with a letter or digit) from active `tilesets.json` packs. Valid in standalone `--lua-map` / local scripts and built-in designs (last call wins). Purely visual: has **zero effect** on `.map` bytes, `map_id`, `map.theater` or simulation hashes. **Rejected in packaged mod generators** (`generators` in `mod.json`), which must bind biomes through `generator_bindings` in a client-only cosmetic package's [`tilesets.json`](../game/mod-packages.md#custom-terrain-tilesets--biomes-tilesetsjson). |

In **Generate map**, the **Biome** selector defaults to **Auto** (honoring `map.biome(slug)` or `generator_bindings`), and switching to a manual biome updates the preview and match presentation without regenerating `.map` bytes.

### Inputs

Treat these fields as constants. Assigning to the Lua table cannot change
the chosen recipe, reset the random stream or extend the map.

| Field | Value |
|---|---|
| `map.version` | `1` or `2` (updated when `map.require_version` runs) |
| `map.pack` | `"yr"` or `"free"` |
| `map.theater` | `"temperate"` or `"snow"` |
| `map.seed` | A decimal integer from 0 through 4294967295 |
| `map.players` | Requested start positions, 2 through 8 for Custom and mod designs, 2, 4 or 8 for the presets |
| `map.size` | Width and height of the square map, 80 or 104 |
| `map.radius` | 68 or 92, respectively |
| `map.options` | Read-only [mod options](#read-mod-options) captured at preview time, absent when none are active |

To reproduce a map, keep the same script, API and game version, content pack,
theater, seed, size, start count and mod options. The map seed belongs to this invocation.
The simulation and lobby have their own random streams.

### Read mod options

Both API versions read the [active settings](../game/mod-authoring.md#mod-options) by key across all enabled ZIPs. Values are booleans, signed integers or choice IDs. Save this as `lake.lua` for **Lake Guard**. The design also works on its own, with a small pond when the option is absent.

```lua
map.require_version(1)
local large = map.options and map.options.lake_size == "large"
map.disc(0, 0, large and 11 or 5, "water")
local homes = map.ring(map.radius - 20)
local mines = map.ring(map.radius - 38)
for i, p in ipairs(homes) do
    map.base(p.x, p.y, mines[i].x, mines[i].y)
end
```

Reading a setting leaves the random stream alone. Assigning to `map.options` or any of its keys, even through an alias, discards the draft. Changing a setting in setup invalidates the old preview and accepted local layout. Generate again before sharing. Guests, replays and saves use the finished layout without rerunning the script.

### Coordinates

Use whole cells measured from the centre. The playable drawing area starts clear,
at a single elevation. It contains every point with `abs(x) + abs(y) <= map.radius`.
On screen this diamond looks like a rectangle twice as wide as it is high.
Three cells of usable water surround it on every side. The game's staggered
grid adds one more navigable half-row of water along the bottom, outside
the drawing area. Symmetry covers the drawing area and the three-cell rim.

```text
 (-r, 0)                         (0, -r)
     +------------------------------+
     |             (0, 0)           |
     |              /  \            |
     |           +y     +x          |
     +------------------------------+
 (0, r)                           (r, 0)
```

Coordinates of brush centres and endpoints must each be between `-r` and
`r`, inclusive. Here `r` means `map.radius`. A brush can hang over the diamond.
Its paint is clipped. A single cell and a player start must be inside.

### Drawing

Paint in order. The last stroke at a cell wins, including over a resource.
A trailing stage is optional for ore and gems only. It defaults to 11.
All radii are integers from 0 through `map.radius`.

| Call | Effect |
|---|---|
| `map.cell(x, y, material, stage)` | One cell |
| `map.disc(x, y, radius, material, stage)` | Filled circle, including the boundary |
| `map.rect(x, y, x2, y2, material, stage)` | Filled rectangle in cell axes between opposite corners, inclusive, in either order |
| `map.line(x, y, x2, y2, radius, material, stage)` | Cells within that distance of the closed segment, including round ends. Radius 0 paints only centres exactly on the line. Use 1 or more for a continuous path. |
| `map.start(x, y)` | Add a numbered start in call order, beginning at 1. Paint stays unchanged. |
| `map.base(x, y, ore_x, ore_y)` | Add a start, clear a radius 4 path to its mine, clear discs of radius 11 at home and 6 at the mine, then place a radius 4 full ore field there. |

Materials are lowercase quoted strings. Use `"clear"` to erase a stroke, `"water"`
to block ground routes and `"rough"`, `"sand"`, `"green"` or `"pave"` to vary
dry land. The pack supplies the artwork and movement rules. A missing or
unusable decorative ground family becomes clear. `"ore"` and `"gems"` replace
any previous paint with clear ground and the specified mineral. A stage of 0
holds one unit, 11 holds twelve. Water, clear ground and both resource types
must be available.

The final layout needs exactly `map.players` starts, at least 18 cells apart
by straight-line distance. The 11 × 11 square centred at each must be entirely
clear, including the corners. Every start must connect to all others by dry
cells sharing edges. Leave room for vehicles. Custom scripts can omit ore,
place it unevenly or choose any start order.

### Iteration, symmetry and randomness

| Call | Result |
|---|---|
| `range(first, last)` | Iterator over consecutive integers, inclusive, increasing by one |
| `ipairs(items)` | Iterator over index and value, starting at 1, stopping at the first nil |
| `map.inside(x, y)` | Whether the cell is in the drawing area |
| `map.cells()` | Iterator yielding `x, y` for every drawable cell in increasing y, then increasing x |
| `map.mirror(x, y)` | Returns `y, x`, a left-right reflection on screen |
| `map.turn(x, y, quarters)` | Integer quarter turns clockwise around the centre. One returns `-y, x`. |
| `map.ring(distance)` | Array of `{x=…, y=…}` positions for the requested starts. Opposite pairs on the axes first, then diagonals at half distance rounded down. Two players use the left-right pair. Use an even distance like `map.radius - 20`. |
| `map.rand(lo, hi)` | Next seeded random integer, both endpoints included. Use signed 32-bit endpoints in order and at most 2147483647 choices. |
| `map.noise(x, y, channel)` | Integer from 0 through 65535 determined by seed and three integer arguments. Independent of iteration order and calls to `map.rand`. Use a new channel for each layer. |

For perfect symmetry, draw one random value and reuse it for each reflected
copy. Paint whole layers before moving to the next material so that a road
overwrites the same sand on every side. For chaos, try this before adding
your base sites and dry routes.

```lua
for x, y in map.cells() do
    if map.noise(x, y, 3) < 1800 then
        map.disc(x, y, map.rand(1, 4), "water")
    end
end
```

### Language and limits

Use functions, closures, tables, decimal integers, quoted strings, booleans,
`if`, `while`, `repeat` and generic `for`. Use `//` for floor division.
The shared Lua profile rejects fractions, `/`, `^`, numeric `for`, long bracket
strings and multiline comments. Standard libraries, dynamic module loading, file access,
the clock and game objects are unavailable. Only the drawing API, `range`
and `ipairs` are provided.

Packaged scripts can use [declared Lua modules](../game/mod-packages.md#lua-modules-and-shared-libraries). A literal `require("math.step")` shares its result within one map preview or generation. All linked code shares the VM and its limits. The 64 KiB limit applies per file, with 256 KiB of source and 32 modules per entry.

- Choose a regular UTF-8 file up to 64 KiB. Compilation limits include
  nesting depth 32, 128 functions, 2048 constants and 16384 instructions.
- Each preview has a budget of 8 million VM fuel units, 32 MiB logical heap,
  65536 objects, 4096 stack slots and 16 KiB strings.
- Up to 32768 drawing operations including version and starts, with two
  million candidate cells total. Each brush costs its bounding box clipped
  to the coordinate square, even if it paints over the same place repeatedly.
  A helper such as `map.base` emits several operations.
- A failure abandons the whole draft. The message identifies the Lua line
  or drawing operation when available. For drawing limits, use fewer broad
  strokes or paint only selected cells. For runtime errors, check for missing
  helper names, missing arguments or arithmetic on nil.
