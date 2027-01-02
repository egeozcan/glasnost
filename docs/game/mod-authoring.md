# Make a Glasnost mod

Start with a working ZIP, change one thing, then play it. You can make a new army with a text editor. For fixed maps, automated tests and repeatable builds, use the tools in this checkout.

[Play a mod](mod-packages.md) · [Instructions for agents](mods-for-agents.md) · [Manifest and limits](mod-packages.md#package-limits) · [JSON Schema](../../data/schema/mod.schema.json)

## Pick a starting point

| I want to… | Start here |
| --- | --- |
| Change army size, add countries or replace the combat rules | [Frost and Ember ZIP](../../site/mods/Frost-and-Ember.zip?raw=1) · [sources](../../crates/app/examples/frost_and_ember/) |
| Award XP for kills and sell upgrades in battle | [Field Command ZIP](../../site/mods/Field-Command.zip?raw=1) · [sources](../../crates/app/examples/field_command/) · [fields and limits](rules-files.md#skirmish-upgrades) |
| Create a doctrine tree or a targeted unit or building ability | [Action fields, examples and limits](mod-actions.md) |
| Add HUD objectives, scores, timers, choice cards, ground rings, unit badges or minimap pings | [Declarative mod HUD widgets and world indicators](mod-hud.md) |
| Add a conditional ability with a timed bonus | [Second Wind ZIP](../../site/mods/Second-Wind.zip?raw=1) · [sources](../../crates/app/examples/second_wind/) · [gameplay API](../dev/lua-gameplay.md) |
| Mix a rules patch, new unit, map, generator, model and computer opponent | [Signal Reach ZIP](../../site/mods/Signal-Reach.zip?raw=1) · [sources](../../crates/app/examples/signal_reach/) |
| Make a small mod from scratch | [Opening Funds](#two-files-from-scratch) |
| Write only one component | [Six independent recipes](#six-independent-recipes) |
| Let players choose settings before a match | [Mod options](#mod-options) |
| Build a solo or co-op scripted campaign with briefings, objectives and triggers | [Scripted campaigns](#scripted-campaigns) |
| Automate a build | [Run the checker](#run-the-checker) · [Agent workflow](mods-for-agents.md) |

On GitHub, if clicking a ZIP shows a file page, choose **Download raw file**. The downloads run on the [Free Pack](../free-pack.md). Keep a clean copy of each original ZIP.

## Play before you edit

1. Open the [browser game](https://egeozcan.github.io/glasnost/play/) with the Free Pack or [start the desktop game](../../README.md#play-on-your-desktop) with a generated pack. If the hosted version predates this checkout, [run this revision locally](#build-the-tools-and-the-demos).
2. Choose **Mods → Add ZIP**. Select the unopened ZIP. Read its name and content summary, then choose **Apply → Skirmish**. Keep Deathmatch off.
3. For Frost and Ember or Second Wind, leave **Mod Narrows** selected. Change the **Country** in row one from Random to **Frost** and row two to **Ember**. Leave the second row on **AI** with **Script → Lua**. For a blue vs red match like the picture, pick colour slots 3 and 2. Colours are player choices, independent of countries.
4. Choose **Start game**. Select your four Rimes and keep moving. Ember’s Kilns have more health and a shorter reach. For a hands-off test, switch the first player to **AI** too, set both scripts to **Lua** and choose **Watch game**.
5. Press **Esc**, return to the menu and choose **Mods → Turn all off → Apply**. Check that the ordinary countries and maps are back. To try an edit, select the old version, choose **Replace ZIP** and pick the new file. Switch that row back **On** and choose **Apply**. Replacing a ZIP keeps its position and current On/Off setting.

![Frost and Ember vehicles fighting on the causeway on Narrows](../../site/mods/narrows.png)

## Make an add-on

A mod can supply just one part of a game. Try [Frost and Ember](../../site/mods/Frost-and-Ember.zip?raw=1) together with [Second Wind Ability](../../site/mods/Second-Wind-Ability.zip?raw=1). Choose **Add ZIP** twice, leave only these two entries on and choose **Apply**. The first provides the armies, opponent and map. The add-on contains only [its own manifest](../../crates/app/examples/second_wind/content/ability.json) and [wind.lua](../../crates/app/examples/second_wind/content/wind.lua). Turning it off leaves the original duel intact.

Each ZIP must include all the files it names. A rules patch can change a type introduced earlier in the list. Tell players which mods to enable, in what order and which game version you tested. Try the [combined setup](mod-packages.md#combine-mods) in the game. You can also [check several ZIPs in order](#run-the-checker) by repeating `--mod`.

### Check a library and its consumer

Use the [Steps and Rounds manifests](mod-packages.md#lua-modules-and-shared-libraries) in separate directories. Pack each from its own sources, then check the full set in load order. Packing checks each ZIP independently and charges all known code, including the minimum cost of external calls. The combined check verifies external names, pins and the full cost of the imported code. Add your game folder to exercise the scripts.

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- pack steps target/steps.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- pack rounds target/rounds.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/steps.zip --mod target/rounds.zip target/free-pack --ticks 90
```

For fast desktop edits, load `--mod target/steps.zip --mod-dir rounds` and use **Reload**. If a library changes, check its version and SHA-256 pins and rerun the combination. Lua faults in linked code identify the originating module and line when available.

## Your first edit

Make a copy called **Six a Side**. No compiler is needed for this edit.

1. Extract the **Frost and Ember** example into a new empty folder. Keep the download. Use an editor that saves plain UTF-8 without a byte order mark. Show filename extensions, especially on Windows.
2. Open `duel.jsonc`. Change `"unit_count": 4` to `"unit_count": 6`. Keep the comma. In `mod.json`, change only `"Frost and Ember"` to `"Six a Side"`.
3. [Zip these four files](#pack-the-files) at the root of a **new** ZIP. It should open like this.

```text
Six-a-Side.zip
├── mod.json
├── duel.jsonc
├── charge.lua
└── narrows.map
```

4. Load the new ZIP. Check the name **Six a Side**, the **Units** setting of 6 and six mobile units per player on Narrows. Switch countries and play again. If you see four, check the active name, the Units control and which ZIP you selected.
5. Try one more change. Give Kiln a `strength` of `325` in `sim.vehicles.Kiln`, leave Rime alone, and compare the same matchup. For a weapon change, follow `primary` to `sim.weapons.Flare`. Reducing `rof` shortens the delay between shots.

## Two files from scratch

Make an empty folder called `funds`. Put this in `mod.json`. This file is strict JSON. Keep the keys exactly as written. Comments, extra fields (including `$schema`), duplicate keys, explicit `null` and trailing commas fail.

```json
{"schema":1,"name":"Opening Funds","rules":["setup.jsonc"]}
```

Save the following as `setup.jsonc`. A rules file allows comments and trailing commas. It has its own schema number and a required merge mode.

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "general": {
      "economy": {
        "min_money": 2000, "max_money": 26000,
        "money": 13500, "money_increment": 500,
        "crates": false
      }
    }
  }
}
```

Zip those two files together. Choose **Mods → Add ZIP → Apply → Skirmish**. Expect 13,500 credits and Crates off. Both remain editable, since they are defaults. If a custom amount fails validation, check the minimum, maximum and positive increment together.

## Pack the files

With [the tools built](#build-the-tools-and-the-demos), run this from the checkout, using the folder that contains `mod.json` and a new filename.

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- pack funds target/Opening-Funds.zip
```

The packer follows the manifest, including art dependencies such as model buffers, materials and textures, as well as referenced `vfx.json` and `tilesets.json` images. It skips unrelated files, refuses links in the inputs, validates the completed archive with the game’s reader and leaves existing destinations alone. Rebuilding unchanged inputs with the same tool gives identical ZIP bytes. Check the returned `files` list, `name` and `bytes` under `scope: "pack"`. Then [check the ZIP with your base game](#run-the-checker) to test the combination. The [agent workflow](mods-for-agents.md#pack-only-the-files-you-mean-to-ship) automates both steps.

### Split cosmetics for multiplayer

Client-only visual layers (`vfx.json`, `tilesets.json`, and animated glTF `"animations"` in `glasnost-art/pack.json`) cannot be combined with gameplay fields in one `mod.json` so that optional visuals never alter multiplayer offers, replay dependencies or simulation hashes. To maintain both gameplay and client-only visuals in one source directory, keep the shared gameplay mod at `<dir>/mod.json` and place client-only visuals in `<dir>/visuals/`:

```text
my-mod/
├── mod.json                    # shared gameplay mod (rules, ai, maps, static art)
├── rules/setup.jsonc
└── visuals/                    # reserved in --split-cosmetics mode
    ├── manifest.json           # optional; or auto-discover vfx.json / tilesets.json / glasnost-art/pack.json / strings.json / audio.json
    ├── vfx.json
    ├── tilesets.json
    └── glasnost-art/
        ├── pack.json           # may include glTF "animations"
        └── unit_rig.glb
```

Run:

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- pack --split-cosmetics my-mod target/My-Mod.zip
```

* **Immutable base ZIP (`target/My-Mod.zip`):** Packed verbatim from `<dir>/mod.json`. In `--split-cosmetics` mode, the top-level directory `visuals/` (case-insensitive) is reserved at the base reader boundary: any direct or transitive base reference under `visuals/` (such as `"Visuals/dust.png"` or an audio sample in `visuals/`) is rejected before writing either archive. Adding, editing or removing `<dir>/visuals/` therefore leaves `<base.zip>` bytes and multiplayer offers **100% bit-for-bit identical**.
* **Client-only sidecar (`target/My-Mod-visuals.zip`):** Emitted beside `<base.zip>` whenever `<dir>/visuals/` declares at least one visual asset. If `<dir>/visuals/manifest.json` is present, it may declare `vfx`, `tilesets`, `art`, `strings`, `audio`, `vehicle_destroyed` and `effects` (forbidding gameplay fields); otherwise `vfx.json`, `tilesets.json`, `glasnost-art/pack.json`, `strings.json` and `audio.json` are auto-discovered. The tool synthesizes a canonical `mod.json` with `"client_only": true`, copies `version`, `author`, `description` and `target_game`, derives a unique display `name` and conflict-free slug `id` with `"load_after": [<base_effective_id>]`, validates both archives independently and pairwise before writing, and prints a `"visuals"` object in the JSON report.
* **Standalone `--lua-map` with cosmetic packs:** On desktop you can combine `--lua-map my-map.lua` with one or more `client_only: true` cosmetic `--mod` / `--mod-dir` packages (for example a tileset pack providing the biome slug returned by `map.biome(slug)`). Passing a gameplay mod alongside `--lua-map` is rejected.

To package by hand, select the **contents** of the staging folder. Opening the ZIP must reveal `mod.json` immediately. Put the output outside that folder. Use a fresh name each time. Updating an old ZIP can keep deleted files. For safety use only regular files you chose, with no links, backups, game archives or exported rules.

* **Windows**. In File Explorer, select the files and any required subfolders together and use **Compress to ZIP file**. For the two-file example, run `Compress-Archive -LiteralPath mod.json,setup.jsonc -DestinationPath ..\Opening-Funds.zip` in PowerShell from inside `funds`. Check that you saved `mod.json`, without a hidden `.txt`.
* **macOS or Linux**. From inside `funds` run `zip -X ../Opening-Funds.zip mod.json setup.jsonc`. From inside the edited duel folder run `zip -X ../Six-a-Side.zip mod.json duel.jsonc charge.lua narrows.map`. On macOS, Finder can add hidden metadata. Use the explicit command to leave it out.

Use Store or Deflate, no encryption. Use `/` inside the ZIP and the manifest. Choose short ASCII names, unique even ignoring case. Skip dotfiles, `__MACOSX`, parent directories and absolute paths. The [complete limits](mod-packages.md#package-limits) apply even to unused members. To inspect the final member list without extracting anything, run `python3 -m zipfile -l PATH.zip`.

## Build the tools and the demos

Run these commands from the root of a Glasnost source checkout. [Install Rust through rustup](../../README.md#play-on-your-desktop). Cargo selects the [pinned toolchain](../../rust-toolchain.toml). The first build needs the dependencies and can take several minutes. The native checker needs neither a window nor a running game.

```sh
cargo build --locked -p glasnost-app --example mod_tool
cargo run --locked --release -p glasnost-freepack -- target/free-pack
```

Skip the second command if you have a matching generated pack there. Use an empty, fresh location for a new pack. The folder should hold the generated `.mix` files directly. The browser cache is separate. To reproduce the downloads locally, choose new output paths and run

```sh
cargo run --locked -p glasnost-app --example mod_tool -- pack crates/app/examples/field_command/content target/Field-Command.zip
cargo run --locked -p glasnost-app --example frost_and_ember -- target/free-pack target/Frost-and-Ember.zip
cargo run --locked -p glasnost-app --example second_wind -- target/free-pack target/Second-Wind.zip
cargo run --locked -p glasnost-app --example second_wind -- --ability-only target/Second-Wind-Ability.zip
cargo run --locked -p glasnost-app --example signal_reach -- target/free-pack target/Signal-Reach.zip
cargo run --locked -p glasnost-app --example signal_reach -- --standalone target/free-pack target/standalone
```

The last command creates a new folder for four independent two-file downloads. Try [Opening Funds](../../site/mods/Opening-Funds.zip?raw=1), [Lookout](../../site/mods/Lookout.zip?raw=1), [Crosscurrent](../../site/mods/Crosscurrent.zip?raw=1) or [Breakwater](../../site/mods/Breakwater.zip?raw=1). Their [manifests](../../crates/app/examples/signal_reach/content/standalone/) reuse one input each from Signal Reach.

The builders use fixed seeds and an explicit file list. Each verifies its ZIP in memory and refuses an existing output. The [site workflow](../../.github/workflows/site.yml) compares all nine files byte for byte with the downloads. If you change a demo, rebuild it with the matching Free Pack and update the download from the verified output. Editing the ZIP alone will fail that check.

Play the version from your checkout, even before a Pages update, with

```sh
cargo run --locked --release -p glasnost-platform-native -- --game --game-dir target/free-pack --mod site/mods/Frost-and-Ember.zip
```

For fast local iteration on desktop, pass `--mod-dir DIR` instead of repacking a ZIP on every edit. It packs and loads the unpacked folder in memory, and the Mod Manager shows a one-click **Reload** button on its row to re-read changes from disk. You can also declare optional `strings.json` (labels, unit/building display names, lobby country names), `audio.json` (custom SFX, unit voices, EVA speech, music), `effects` (per-target `destroyed` and named `anim` VFX hooks), `ais` (up to 16 named Lua AIs selectable per seat), and — in `client_only: true` cosmetic packages — `vfx.json` (particles, beams, decals, status shaders) and `tilesets.json` (custom biomes, terrain, props, ambiance and map/generator biome bindings) in `mod.json`; see [manifest and limits](mod-packages.md#make-your-own-zip).

For the local browser game, follow [hosted site setup](../web.md#hosted-site) and run `cargo xtask site --serve`. Open the printed address, go to **Mods**, download the ZIP and click **Play Now**. The page never opens a mod automatically. A pull request builds and tests the site. Publication follows a push to `main` when Pages is enabled.

## Six independent recipes

Start each in a separate empty staging folder. The archive has exactly one top-level `mod.json`. File paths below are relative to that root. Keep the two required header fields and just the content fields you want. Refer to a file only once. `schema` is the format version, independent of the mod’s release number.

### 1. Rules only

Use [Opening Funds](#two-files-from-scratch), or start from its two files and use this version of `setup.jsonc` to add a new vehicle to an existing army.

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "vehicles": {
      "LANTERN": { "$copy": "MESKIFF", "cost": 875, "primary": "PulseLight" }
    },
    "weapons": {
      "PulseLight": { "$copy": "SkiffBolt", "damage": 66 }
    }
  }
}
```

Rename the mod to `Lantern Trial`. Choose **Averne**, deploy your builder and work up to the Meridian vehicle factory (`MEFACT`). Look for a new 875-credit vehicle. The copy keeps the Skiff’s owners, prerequisites, movement and appearance. The weapon copy lets you tune its hit independently. See [production](#enable-production) for a fuller test.

### 2. Lua opponent only

Put [lookout.lua](../../crates/app/examples/signal_reach/content/lookout.lua) next to this `mod.json`. When copying from GitHub use the raw file.

```json
{"schema":1,"name":"Lookout","ai":"lookout.lua"}
```

On an ordinary Free Pack skirmish, select **Lua** and watch the computer deploy its builder. For a first script of your own, replace the contents of `lookout.lua` with this one-purpose bot. It deploys and stops there.

```lua
if game.version ~= 1 then return end
for _, unit in ipairs(game.own) do
    if unit.role == "mcv" and unit.resting then
        order.deploy(unit)
    end
end
```

The host runs the file from the top once per decision, every 15 simulation ticks. There is no `tick()` callback. Reacquire handles from `game.own`, `game.icons` and `game.contacts` each time. Use `contact.relation == "enemy"` before attacking. Only public map markers, your own information and visible contacts are available. For persistent state use up to 64 short string keys in `memory` with integer, boolean or string values. Save coordinates, never a unit table. Each seat has separate memory.

All three Lua hosts use restricted integer Lua. Use `//` for division, `ipairs` for arrays and `for i in range(1, 4) do` for a loop including 4. Avoid floats, numeric `for`, `require`, `math`, `print` and filesystem calls. A runtime fault discards that decision and stops that seat. Check [the AI API, limits and tournament commands](../dev/lua-ai.md) before writing an economy or combat bot. [Charge](../../crates/app/examples/frost_and_ember/content/charge.lua) is a short combat example.

### 3. Map generator only

Create `mod.json` and `basin.lua`.

```json
{"schema":1,"name":"Basin","generators":[{"name":"Basin","file":"basin.lua"}]}
```

```lua
map.require_version(1)
local radius = map.rand(5, 11)
map.disc(0, 0, radius + 3, "sand")
map.disc(0, 0, radius, "water")
local homes = map.ring(map.radius - 20)
local mines = map.ring(map.radius - 38)
for i, p in ipairs(homes) do
    map.base(p.x, p.y, mines[i].x, mines[i].y)
end
```

Choose **Skirmish → Choose map → Generate map**. Expect **Mod Basin**. Enter seed 42, four starts, size 80, temperate, then **Preview → Use map**. Look for an inland lake. Reroll to change its radius. Changing the map recipe changes the layout independently of the match seed.

A preview runs the file once. Begin with `map.require_version(1)` exactly once. Draw on the diamond `abs(x) + abs(y) <= map.radius` around the origin. Supply exactly the requested number of starts (2–8), each with an 11 × 11 clear area, at least 18 cells apart and connected over land by edges. Leave room for armies and factories. Test both 80 and 104, temperate and snow, several seeds and all promised start counts. See [the map API](../dev/lua-mapgen.md) and [Crosscurrent](../../crates/app/examples/signal_reach/content/crosscurrent.lua) for roads, resources and rotations.

### 4. Fixed map only

For a fixed result, use the map writer once. This command uses [narrows.lua](../../crates/app/examples/frost_and_ember/narrows.lua). It draws **exactly two** starts.

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- map target/free-pack crates/app/examples/frost_and_ember/narrows.lua target/narrows.map 2 80 temperate 10
```

Arguments after `map` are the base folder, input script, new output file, start count, size, theater and seed (0–4294967295). Create the parent folder first. To freeze Basin, substitute your path to `basin.lua`, a fresh output and `4 80 temperate 42`. A successful command prints the map ID and byte count. It refuses to overwrite an existing file.

Copy the new `narrows.map` beside this `mod.json`. The script stays with your editable sources. The two-file ZIP needs no generator.

```json
{"schema":1,"name":"Narrows","maps":[{"name":"Narrows","file":"narrows.map"}]}
```

The first map is selected as **Mod Narrows**. Play against one opponent. This layout was made for a quick duel without bases and has no ore. For a base-building game use Basin or [Breakwater](#combine-the-components). Map files supply terrain, overlays, starts and optional preview data. [Layout restrictions](mod-packages.md#extra-skirmish-maps) exclude map scripts, embedded rules, missions, triggers and placed units.

### 5. Graphics only

Start a folder with this `mod.json` and a subfolder named `glasnost-art`.

```json
{"schema":1,"name":"Beacon Builders","art":"glasnost-art/pack.json"}
```

Inside `glasnost-art/` put [beacon.obj](../../crates/app/examples/signal_reach/content/glasnost-art/beacon.obj), [beacon.mtl](../../crates/app/examples/signal_reach/content/glasnost-art/beacon.mtl) and this `pack.json`. Its three targets cover the Free Pack’s starting builders.

```json
{
  "version": 1,
  "entries": [
    {"model":"MEFOUND",  "file":"beacon.obj","size":95},
    {"model":"KIWORKS",  "file":"beacon.obj","size":95},
    {"model":"VCMOTHER","file":"beacon.obj","size":95}
  ]
}
```

Zip `mod.json` and the `glasnost-art` folder together. Look for two masts on your builder before you deploy. For another colour, edit the `turquoise` material’s `Kd` in the MTL. The `team` material follows the player colour. The full Signal Reach manifest also names `LANTERN`, which only exists when its patch is present. Adding that fourth target to this standalone version will cause a fallback warning.

Models (OBJ, glTF or GLB) target vehicle or aircraft IDs. Icons target the final unit or building ID. Sprites target the resolved SHP filename. For images use PNG, WebP or JPEG. Keep all models, textures, material files and buffers directly next to `pack.json`. External paths and URLs cannot supply missing pieces. A packaged art manifest takes over the whole selected art pack. Omit `art` to keep any locally installed art pack. Check [the graphics guide](../art-packs.md) for sheet coordinates, orientation, size and budgets.

![Signal Reach with the pink twin mast builder standing between its escorts](../../site/mods/breakwater.png)

### 6. Gameplay Lua only

Create `mod.json` with this manifest. Put `rally.lua` beside it and zip the two files at the root.

```json
{"schema":1,"name":"Rally","scripts":[{"file":"rally.lua","events":["start"],"units":true}]}
```

In `rally.lua`, give the first mobile unit belonging to each of the first two players extra armour and announce the change. The roster arrives in object ID order.

```lua
local seen = {}
for _, u in ipairs(game.units) do
    if (u.owner == 0 or u.owner == 1) and not seen[u.owner] then
        unit.set_armour(u, 150)
        seen[u.owner] = true
    end
end
game.notify("Rally! The first unit on each side has extra armour.")
```

Choose **Mods → Add ZIP → Apply → Skirmish**. Check **Gameplay Lua** on the menu and the Rally message in the match. The ability is active even with a non-Lua opponent. To check a change during battle, [try Field Repairs](../dev/lua-gameplay.md#try-it-with-two-files). For a timer, events and per-vehicle memory together, edit [Second Wind](../../crates/app/examples/second_wind/content/wind.lua). Increase `game.tick + 90` to `game.tick + 180` for a longer boost. Rebuild the ZIP and use **Watch game** to observe it. To display persistent objectives, scores, timers, choice cards, ground rings, unit badges/bars or minimap pings from a v2 script, add `"hud": true` to its `scripts` entry and see [declarative mod HUD widgets](mod-hud.md). The [API reference](../dev/lua-gameplay.md) explains how to work within the event, command, roster and memory limits.

## Mod options

Give players a choice without shipping several ZIPs. **Lake Guard** combines a starting armour bonus with a choice of lake size. Put this complete `mod.json` beside [guard.lua](../dev/lua-gameplay.md#read-mod-options) and [lake.lua](../dev/lua-mapgen.md#read-mod-options). Copy each linked code block into the named file.

```json
{
  "schema": 1,
  "id": "lake-guard",
  "name": "Lake Guard",
  "version": "1.0",
  "scripts": [{ "file": "guard.lua", "events": ["start"], "units": true }],
  "generators": [{ "name": "Lake", "file": "lake.lua" }],
  "options": [
    {
      "key": "guard_enabled", "label": "Starting guard", "type": "bool",
      "description": "Give the first mobile unit on each side extra armour.",
      "default": true
    },
    {
      "key": "guard_armour", "label": "Guard armour (%)", "type": "int",
      "min": 110, "max": 200, "step": 10, "default": 150
    },
    {
      "key": "lake_size", "label": "Lake size", "type": "enum",
      "choices": [
        { "id": "small", "label": "Pond" },
        { "id": "large", "label": "Deep lake" }
      ],
      "default": "small"
    }
  ]
}
```

[Pack the three files](#pack-the-files) and [check the ZIP](#run-the-checker). Apply it, open **Skirmish → Mod options**, choose **Deep lake**, then preview **Mod Lake**. Try **Pond** with the same seed. Start a match with **Starting guard** on and look for the guard message. Turn it off for the next match. The declarations supply controls and values. The scripts decide what they do.

### Declaration rules

* `options` is optional in schema 1. Omit it or use `[]` for no options. A nonempty list can be the only content of a ZIP, for example to supply settings to a companion script. Older clients that predate this field reject it, even when empty.
* Use up to **16 options per ZIP** and **32 across enabled ZIPs**. Keep the whole manifest within 64 KiB. Each option needs `key`, `label`, `type` and `default`. You can add a `description`. Option and choice labels take 1–40 printable ASCII characters, descriptions 1–160. Use one line with no leading or trailing spaces.
* Give the package a stable `id` matching `[a-z0-9][a-z0-9_.-]{0,47}`. If omitted, the game joins the alphanumeric parts of the name with hyphens and lowercases the result (`Lake Guard` becomes `lake-guard`). An option owner's ID must be nonempty and unique among enabled packages eligible for sharing. A key must match `[a-z][a-z0-9_]{0,31}` and be unique across the full selection. Prefix keys to avoid clashes. Load order cannot resolve a duplicate.

| `type` | Additional required fields | Accepted values and defaults |
| --- | --- | --- |
| `bool` | None | JSON `true` or `false` |
| `int` | `min`, `max`, `step` | Signed 32-bit JSON integers throughout. Require `min < max` and positive `step`. Starting at `min`, whole steps must reach both the default and `max`, with at most 1,000 steps to `max`. Negative bounds are allowed. |
| `enum` | `choices` | 2–16 objects with `id` and `label`. IDs match `[a-z0-9][a-z0-9_.-]{0,31}`. Within one list, IDs must be unique and labels must differ ignoring ASCII case. Use an ID such as `"large"` for the default. |

The loader rejects missing, repeated, unknown or misplaced fields, explicit `null`, wrong types and out-of-range defaults. For example, `155` misses the armour step, `150.0` and `15e1` fail integer parsing, and `"Deep lake"` is a label. Run `mod_tool check` with the full load order to catch conflicts. With a game folder it exercises generators and matches using manifest defaults, independent of [local choices](mod-packages.md#choose-mod-options).

## Scripted campaigns

Build a standalone mission or a multi-stage solo and co-op campaign in one shared mod ZIP. Campaigns use deterministic scenario openings, localized briefings, optional PNG art and WAV cues, and a single isolated `mission: true` Gameplay Lua v2 controller. All limits and schema details live in [the package reference](mod-packages.md#scripted-campaigns-campaign) and [the gameplay API](../dev/lua-gameplay.md#campaign-mission-controllers-mission-true).

### Walkthrough: original two-mission solo + co-op campaign

Create a fresh folder `northern-front/` with this layout:

```text
northern-front/
├── mod.json
├── maps/
│   ├── harbor.map          # 2+ starts, no [Structures]/[Units]/[Infantry]
│   └── bridges.map         # 3+ starts, no [Structures]/[Units]/[Infantry]
├── ai/
│   └── sentinel.lua        # named AI opponent
├── scripts/
│   └── campaign.lua        # sole mission: true controller (api_version 2, hud: true)
├── loc/
│   ├── en.json             # default locale (printable ASCII)
│   └── es.json             # optional translation (falls back to en)
├── art/
│   └── landing.png         # <= 1024x768 single-frame PNG, <= 2 MiB
├── audio/
│   └── radio.wav           # playable PCM WAV, <= 120s, <= 8 MiB raw
└── scenarios/
    ├── bay.json            # solo mission (1 human vs 1 AI)
    └── bridges.json        # co-op mission (2 humans vs 1 AI)
```

Write `mod.json` with an explicit `id` and `version`, your packaged `maps`, an optional named opponent under `ais`, exactly one `"mission": true` controller in `scripts`, and the `campaign` block:

```json
{
  "schema": 1,
  "id": "northern-front",
  "version": "1.0.0",
  "name": "Northern Front",
  "maps": [
    { "name": "Harbor", "file": "maps/harbor.map" },
    { "name": "Bridges", "file": "maps/bridges.map" }
  ],
  "ais": [{ "name": "Sentinel", "file": "ai/sentinel.lua" }],
  "scripts": [
    {
      "file": "scripts/campaign.lua",
      "api_version": 2,
      "hud": true,
      "units": true,
      "events": ["start", "destroyed", "building_destroyed"],
      "every": 15,
      "override_victory": true,
      "mission": true
    }
  ],
  "campaign": {
    "title": "story",
    "default_locale": "en",
    "locales": [
      { "id": "en", "file": "loc/en.json" },
      { "id": "es", "file": "loc/es.json" }
    ],
    "art": [{ "id": "landing", "file": "art/landing.png" }],
    "cues": [{ "id": "radio", "file": "audio/radio.wav", "bus": "voice" }],
    "missions": [
      {
        "id": "bay",
        "mode": "solo",
        "map": "Harbor",
        "scenario": "scenarios/bay.json",
        "title": "m1_title",
        "intel": "m1_intel",
        "art": "landing",
        "cue": "radio",
        "objectives": [
          { "id": "reach_dock", "text": "obj_dock" },
          { "id": "clear_guard", "text": "obj_guard" }
        ],
        "transmissions": [
          { "id": "ambush", "text": "tx_ambush", "cue": "radio" }
        ],
        "win_text": "m1_win",
        "loss_text": "m1_loss"
      },
      {
        "id": "bridges",
        "mode": "coop",
        "map": "Bridges",
        "scenario": "scenarios/bridges.json",
        "title": "m2_title",
        "intel": "m2_intel",
        "requires": ["bay"],
        "objectives": [{ "id": "hold_crossing", "text": "obj_crossing" }]
      }
    ]
  }
}
```

Define the solo scenario in `scenarios/bay.json` with preplaced forces, a named AI opponent, a waypoint and a zone (use exact country and unit/building IDs from your target base, such as Free Pack `Averne`/`MERV` or your own rules):

```json
{
  "houses": [
    { "id": "crew", "role": "human", "country": "Averne", "team": 1, "start": 0, "credits": 1500 },
    { "id": "guard", "role": "ai", "country": "Kirov", "team": 2, "start": 1, "credits": 1000, "ai": "Sentinel" }
  ],
  "forces": [
    { "kind": "unit", "type": "MESKIFF", "owner": "crew", "x": 36, "y": 36, "facing": 64 },
    { "kind": "unit", "type": "MESKIFF", "owner": "crew", "x": 37, "y": 36, "facing": 64 },
    { "kind": "unit", "type": "KIANVIL", "owner": "guard", "x": 46, "y": 44, "facing": 192 }
  ],
  "waypoints": [{ "id": "wave_spawn", "x": 48, "y": 44 }],
  "zones": [{ "id": "dock", "x1": 40, "y1": 38, "x2": 43, "y2": 41 }]
}
```

For the co-op mission in `scenarios/bridges.json`, place **two or more** `"role": "human"` houses first on the same team (`"team": 1`), followed by one or more `"role": "ai"` opponents on a different team (`"team": 2`), each with a unique `start` index and at least one opening force.

Write the shared mission controller in `scripts/campaign.lua`. Read immutable scenario coordinates and house indices from `game.mission`, update public objectives via `game.mission.objective(id, status)`, post localized radio banners via `game.mission.transmit(id, ticks)`, and implement triggers (timer, zone entry, destruction, timeout and win/loss) using normal Gameplay Lua v2 queries and commands:

```lua
local m = game.mission
local crew = m.houses.crew
local guard = m.houses.guard

if game.tick == 0 then
    memory.ambush = false
    if m.id == "bay" then
        game.mission.objective("reach_dock", "active")
        game.mission.objective("clear_guard", "active")
    else
        game.mission.objective("hold_crossing", "active")
    end
    return
end

if m.id == "bay" then
    -- Zone entry trigger: send an enemy counterattack wave once when a human enters "dock".
    if not memory.ambush then
        local z = m.zones.dock
        local entered = game.units_in_rect(z.x1, z.y1, z.x2, z.y2, { owner = crew, limit = 1 })
        if #entered > 0 then
            memory.ambush = true
            game.mission.objective("reach_dock", "complete")
            game.mission.transmit("ambush", 180)
            local wp = m.waypoints.wave_spawn
            local u = game.spawn_unit("KIANVIL", guard, wp.x, wp.y, 192)
            unit.order_attack_move(u, z.x1, z.y1)
        end
    end

    -- Destruction trigger: win once the dock was reached and no guard units remain.
    local enemy_alive = false
    for _, u in ipairs(game.units) do
        if u.owner == guard then
            enemy_alive = true
            break
        end
    end
    if memory.ambush and not enemy_alive and not game.units_truncated then
        game.mission.objective("clear_guard", "complete")
        game.declare_winner(crew)
        return
    end

    -- Timeout loss trigger after 18,000 ticks.
    if game.tick >= 18000 then
        game.mission.objective("clear_guard", "failed")
        game.declare_winner(guard)
    end
end
```

Pack and validate both missions (and verify mission-only isolation):

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- pack northern-front target/Northern-Front.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/Northern-Front.zip target/free-pack --missions-only --ticks 90
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/Northern-Front.zip target/free-pack --ticks 90
```

When you apply the ZIP in the game, **Campaigns** appears on the main menu. Solo missions start directly from the briefing screen; co-op missions open the shared room host flow with fixed seats and options pinned from the pre-room editor.

## Combine the components

Start with the contents of the [Signal Reach download](../../site/mods/Signal-Reach.zip?raw=1). This is its complete file tree. The [builder](../../crates/app/examples/signal_reach/main.rs) adds [setup.jsonc](../../data/synthetic/user-rules/setup.jsonc) and writes Breakwater from Crosscurrent with `4 104 temperate 71`. The [other files](../../crates/app/examples/signal_reach/content/) already have the right names.

```text
mod.json
rules/setup.jsonc
rules/lantern.jsonc
lookout.lua
crosscurrent.lua
maps/breakwater.map
glasnost-art/pack.json
glasnost-art/beacon.obj
glasnost-art/beacon.mtl
```

Use the [complete manifest](mod-packages.md#make-your-own-zip). To rebuild manually, start in the staging folder with exactly those nine files.

```sh
zip -X ../My-Reach.zip mod.json rules/setup.jsonc rules/lantern.jsonc lookout.lua crosscurrent.lua maps/breakwater.map glasnost-art/pack.json glasnost-art/beacon.obj glasnost-art/beacon.mtl
```

Expect 14,500 credits, Crates off, a Lua seat, **Mod Breakwater**, **Mod Crosscurrent** and the replacement builder. Change the second patch to `"money": 15500`. If you see 13,500 instead, check the layer order. To omit a component, remove its field and its files. If you drop the Lantern patch, also drop its model mapping. One opponent can serve multiple seats. Multiple designs and fixed maps each need a unique title within their list.

## Add a third country and army

A country is the player’s lobby choice. A side groups countries. A distinct army comes from the units, buildings and weapons those countries own. A new side label alone supplies none of them.

* The Free Pack groups ten countries under three sides. The lobby examines the **first ten registrations total** and offers the ones with `econ.multiplay` true. A hidden country still occupies one of those positions. Appending country eleven to the Free Pack will not make it selectable. A skirmish has up to eight seats, subject to the map’s start count.
* A replacement can give each of those ten countries its own side, or let several share one. Some mechanics still have three defaults. For a fourth or later side, [crew survivors](../../crates/deterministic/sim/src/combat/survivors.rs) use the technician, [ordinary paradrops](../../crates/deterministic/sim/src/superweapons/planes.rs) use the second payload group and [default disguises](../../crates/deterministic/sim/src/cloak/disguise.rs) use the third default. Check these mechanics before promising fully independent behavior for every side.
* Start with a **fresh copy** of Frost and Ember. Its [duel.jsonc](../../crates/app/examples/frost_and_ember/content/duel.jsonc) replaces the gameplay tables. `North` and `South` are sides. `Frost` and `Ember` are the countries that own `Rime` and `Kiln`. Their weapons link to the `Flash` projectile and `Impact` warhead. The aliases `MESKIFF` and `KIANVIL` supply Free Pack media.

Add this file as `gale.jsonc` next to `duel.jsonc`.

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sides": [
    {"name":"North","members":["Frost"]},
    {"name":"South","members":["Ember"]},
    {"name":"West","members":["Gale"]}
  ],
  "sim": {
    "countries": {
      "Gale": {"$new":true,"econ":{"multiplay":true,"side":"West"}}
    },
    "vehicles": {
      "Squall": {
        "$copy":"Rime","owner":["Gale"],"primary":"Gust",
        "strength":300,"speed":9
      }
    },
    "weapons": {
      "Gust": {"$copy":"IceNeedle","range":"7","rof":27,"damage":47}
    }
  }
}
```

Change the name in `mod.json` to `Three Winds` and its rules line to `"rules": ["duel.jsonc", "gale.jsonc"],`. Keep `charge.lua` and `narrows.map`. Zip the five files. Pick **Gale** against **Frost**, then **Ember** against **Gale**. Expect four Squalls in Gale’s squad. The new vehicle looks like Rime because its copy also inherits the art alias. Give it a model targeting `Squall` to distinguish it visually. Narrows still has two starts. For three simultaneous players include a connected map with at least three starts.

### Understand the layers

1. **Start from the right base.** Gameplay IDs, terrain, overlays and art bindings depend on the pack. Our examples target the Free Pack. For your own installed Red Alert 2 with Yuri’s Revenge, use the [local export and check commands](rules-files.md#start-with-your-own-installation) to inspect that installation privately. State which base a player needs. A ZIP never supplies the whole game.
2. **Choose the scope.** `patch` merges into the prior result. Objects merge recursively. Later scalar values and complete arrays win. That is why `gale.jsonc` lists all three sides. `null` removes an existing field outside an array. A boolean `false` can differ from an absent field. `replace` clears the imported gameplay tables, play fixes and earlier layers and starts with engine defaults for absent fields. Place a replacement first.
3. **Choose a template.** In a patch, plain IDs must exist. Use `"$new":true` for a new record or `"$copy":"ID"` for a template of the same kind from the preceding result. Copies are independent. Same-layer references work, such as `Squall.primary` naming `Gust`. A same-layer copy of a newly created template needs another file. In a replacement, declarations are implicit. Omit `$new` and `$copy`.
4. **Wire the definitions.** Use exact gameplay IDs. Keep records in registration order. A weapon generally needs a projectile and warhead. Verify normal, elite, secondary, garrison and numbered slots. For a new mobile type choose compatible `$art` of the same kind, ownership, movement, health, speed, sight, price, tech level, and the fields for each weapon. `$art` supplies media only. An optional model override in `pack.json` still targets the new ID. Supply passable `sim.land_types` for each movement class.
5. **Keep the data types.** Use integers for costs, delays and damage. Use strings for decimal distances (`"8.5"`) and terrain speeds (`"85%"`). Warhead `verses` uses strings like `"1"`. Avoid floating-point JSON numbers. Use the [rules guide](rules-files.md#format-reference) for directives and the [resolved schema](../../data/schema/ruleset.schema.json) to find field types under `SimData`. That schema describes the result after merging. Feeding it an authored patch will give misleading errors.
6. **Check starts.** Give at least two countries a valid side, `econ.multiplay` and an affordable starting pool with `allowed_to_start_in_multiplayer`, a compatible owner and passable ground. Preserve available space around starts. The **Units** control is a requested count. Costs, available types and placement affect the result. For colours, keep all 15 positions in the example. Eight lobby choices read array indices `1, 5, 10, 14, 6, 12, 8, 7`.

### Enable production

For an economy game, start from a patch on the Free Pack. Enabling `bases` on a duel does not create missing buildings. Trace one working production path before adding a new one.

| Step | Free Pack example | Check in play |
| --- | --- | --- |
| Spawn | `sim.general.base_unit` includes `MEFOUND`. Its owners include Averne. | Start as Averne and find the builder. |
| Deploy | `MEFOUND.deploys_into` leads to `MEYARD`. The yard has `construction_yard`, `factory: "building"` and `undeploys_into`. | Select the builder on clear land, press **D**, and check the sidebar. |
| Build | Power, refinery and barracks lead to `MEFACT`. Its `econ.prerequisite` uses `PROC` and `BARRACKS`. | Check power, resources and build space. Place a factory with a clear exit. |
| Produce | `MEFACT` has `factory: "vehicle"`. `MESKIFF.econ.prerequisite` contains `MEFACT`. Lantern copies that gate. | Queue a Lantern and make sure it emerges, moves and fires. |

If the button never appears, check owners, prerequisites, production category and tech level. If a builder cannot deploy, check both IDs, the target building’s foundation and nearby obstacles. A parser cannot decide whether a build order is reachable. When adding a whole faction, walk that path for each country and make sure the AI can follow it too.

## Run the checker

Run from the repository root with UTF-8 paths. Each command prints one JSON object. The first example checks the ZIP alone. The others use a [generated Free Pack](#build-the-tools-and-the-demos) to play skirmishes.

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Frost-and-Ember.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Frost-and-Ember.zip target/free-pack Frost Ember
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Frost-and-Ember.zip --mod site/mods/Second-Wind-Ability.zip target/free-pack Frost Ember --seed 0 --ticks 91
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Signal-Reach.zip target/free-pack
```

The first command prints

```json
{"matches":[],"mods":["Frost and Ember"],"name":"Frost and Ember","notices":[],"ok":true,"scope":"archive"}
```

Add each further ZIP with `--mod FILE.zip` or unpacked folder with `--mod-dir DIR` in [load order](mod-packages.md#combine-mods). You can also use `--mod` or `--mod-dir` for the first input and `--game-dir DIR` for the folder. The same combined limits, overrides and duplicate script notices apply to archive and game checks. Use a game check to resolve the rules, load art, exercise the Lua hosts and play. The checker uses a fresh client, leaves each match and removes the selection without opening a window or changing saved settings.

The checker uses the exact argument order. A live match layers client-only cosmetics after shared mods, preserving order within each group. If `notices` flags a cosmetic before a shared mod, pass all shared mods first and cosmetics last to reproduce the match’s presentation winners.

For a game check, optionally give both country IDs, human first and CPU second. Omit both to use Random. Match seed `--seed` accepts 0 through 4294967295 and defaults to 193. Use `--ticks` from 1 through 1000000 to change the default 90-tick limit **per sample**. Matches can end earlier. Add `--missions-only` (without country overrides) to validate only declared campaign missions and skip ordinary skirmish, generator and extra installed-map samples. These options require a game folder.

| Field | What to assert |
| --- | --- |
| `ok`, `scope`, `name` | Exit 0, `true`, `"skirmish"` (or `"missions"` with `--missions-only`, `"archive"` without a game folder) and either the mod name or a count such as `"2 mods"`. |
| `mods`, `notices`, `warnings` | Manifest names in load order, nonblocking override notices, and optional non-fatal `warnings` (such as skipped ordinary skirmish samples on mission maps without skirmish starters, campaign-only `mod_actions` refusals in default combined check, or uncounted mission forces under `override_victory`). Duplicate gameplay programs still run separately. |
| `campaigns` | Optional array (present when any enabled ZIP declares `campaign`) summarizing each campaign's `owner_id`, `owner_version`, `locales`, solo/co-op counts and ordered `missions`. |
| `matches` | Every declared campaign mission runs **first** in package and mission order (even when multiple missions share a map), followed in default mode by one sample per effective fixed map (or the first installed map if none), each effective generator and up to four additional installed maps matching tileset bindings. |
| `tileset_coverage` | Optional top-level array with one result per declared map, generator or theater binding. See the coverage rules below. |
| `source`, `index`, `mission` | `mission`, `maps`, `installed`, `tileset_installed` or `generators` and the one-based position in that group. Mission samples also include a `mission` object with `owner_id`, `owner_name`, `mission_id`, `mode`, `map_name`, full authored `players`, `objectives`, `controller_script` and `isolated_controller: true`. Generators use four starts, size 80, temperate, map seed 42. |
| `map`, `seed` | Layout content ID and **match** seed. Changing the match seed leaves the generator recipe alone. |
| `rules_hash` | Resolved simulation rules for this layout. A weapon edit can change it before any vehicle fires. |
| `credits_setting`, `starting_credits` | Selected starting money and the first two houses' actual balances at spawn. Mission samples also include full-roster `house_starting_credits`, `house_starting_units` and `house_starting_buildings` across all 2–8 houses. |
| `starting_units`, `starting_buildings` | Counts of on-map mobile units and buildings for the first two seats at spawn. An ordinary non-mission seat with neither fails the sample. |
| `lua`, `named_ais` | The selection supplied an AI and a Lua seat was selected. `named_ais` appears when named `ais` are present. Check the actual tactics in play. |
| `scripts`, `script_activations` | Number of active gameplay programs (`1` isolated controller for mission samples) and successful event batches per program in load order. One batch can contain several events or produce no effects. A runtime fault fails the check. |
| `logs` | Optional array (omitted when empty, up to 64 lines per sample) containing bounded non-hashed `game.log` / `map.log` output from gameplay Lua, AI and mapgen previews. |
| `diagnostics` | Optional array per sample. Each art warning includes `severity` and `message`, plus the package name in `provider`, one-based `entry` and `named_ai` when applicable. Missing clips and animations on OBJ models use the rest pose and pass with a warning. |
| `start`, `ticks`, `state` | Simulation hash at launch, ticks run and final simulation hash. Repeat with identical inputs. |

A tool error exits nonzero and prints `{"ok":false,"error":"…"}`. Cargo or an OS failure before the tool starts can give no report. A valid archive can still refer to the wrong game or fail in a match. The checker reports failed simulation ticks, sampled script errors and observed packaged-art fallbacks.

In `tileset_coverage`, use `binding_kind`, `binding_key` and `biome_id` to identify a declaration. Map labels and content hashes share one set of keys. A winning map binding reports how it matched, so even a name like `map-0000000000000000` can win as `map_label`. The zero-based `declaring_provider` indexes `mods`. A winning binding also reports `winning_provider`, which can differ when a later package redefines the biome. When present, `row` indexes `matches` from zero. Script log limits do not truncate coverage or diagnostics.

The checker assigns the first applicable `status` below. A binding that did not win gets a `reason` and can still pass the check.

| Status | Meaning |
| --- | --- |
| `won` | The binding selected the biome for at least one sample. An exact generator name takes precedence over its alias with or without the `Mod ` prefix. |
| `shadowed` | Another binding won a matching sample (`superseded_by_binding`), or a later biome definition dropped the theater and the map used stock art (`superseded_to_stock`). |
| `budget_skipped` | Only installed maps beyond the four additional samples matched. |
| `unmatched` | No map or generator matched. |

One short test cannot cover every seed, country, camera angle, long-game strategy or production chain. If a design deliberately requires two starts, test with `mod_tool map` using two starts and play the result. The default four-start preview will still fail. To ship just that result, use `maps` like Narrows.

### Explain a rules field

Pass a dotted path, the same ZIPs (or `--mod-dir DIR` folders) and a game folder. This resolves the same missions and layouts as `check` without playing the matches (add `--missions-only` to explain only campaign missions).

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- explain sim.weapons.IceNeedle.damage site/mods/Frost-and-Ember.zip target/free-pack
cargo run --locked -q -p glasnost-app --example mod_tool -- explain sim.general.economy.money site/mods/Signal-Reach.zip --mod site/mods/Opening-Funds.zip target/free-pack
```

The first shows 55 damage. In the second, Signal Reach sets 13,500 and then 14,500. Opening Funds wins with 13,500 on both layouts. In each `matches` entry, compare `rules_hash` with the game check. Read the resolved `path`, JSON `value` and ordered `history`. The last entry has `effective: true`. A removal shows `action: "removed"` and a null value. A replacement starts a fresh history. When only the original game or map provides the field, the report labels it **Base game or map** and omits private import details.

Choose a single field under `sim` or `globals.quirks`, or a whole `sides` or `colours` array. Use the exact ID even if it contains dots. A field that was never defined has no history to show. The command reports the merged rules before any in-game changes.

### Diagnose the first failure

| Symptom | Next step |
| --- | --- |
| No **Mods** button | Wait for the base game. Start a regular game without separate `--rules`, `--lua-ai` or `--lua-map` overrides or a benchmark. Check that the build contains mod support. |
| Missing `mod.json` or invalid ZIP entry | Inspect the ZIP root and the reported entry. Rezip only the needed files, with no outer directory, hidden files, links or backslashes. Check the [byte and count limits](mod-packages.md#package-limits). |
| `mod.json` line and column, wrong field or type | Validate strict UTF-8 JSON. Use arrays for `rules`, `maps` and `generators`. `ai` and `art` are single strings. Omit unused fields. |
| Missing or already used | Compare the manifest against the actual member list. Give each declaration its own file. Check spelling and extensions. |
| `Rules 2`, unknown ID, invalid copy or field | Check the second file in the ordered array. Find the exact ID in this base and the preceding layers. Look for an unexpected replacement, a decimal without quotes or a missing `$new`. |
| Country missing or wrong army | Check registration order, `econ.multiplay`, side membership and owners. Set the country on each row explicitly. |
| Match exits immediately or a seat is empty | Inspect starting forces, base units, costs, clear ground, passability and Short game. A no-base duel needs a viable mobile pool. |
| Generator compiles but has no preview | Check `map.require_version(1)`, requested starts, clear squares, paths and Lua limits. Try the same seed with `mod_tool map`. |
| Gameplay Lua fails to load or stops in play | Find the numbered entry in `scripts`. For compilation errors, check the file and line. For runtime faults, check handle availability, integer ranges and `memory` limits. See [gameplay diagnostics](../dev/lua-gameplay.md#keep-state-and-stay-within-budget). |
| Duplicate gameplay scripts | Switch off one copy if you only want the ability once. The standalone Second Wind already includes Second Wind Ability. |
| AI loads but stands still | Look for **Lua AI stopped** during play or in the console. Run `mod_tool check` with the game folder. Verify **Lua**, regular Skirmish, compatible units, vision and available icons. Avoid storing tables in `memory`. Test in Watch mode. |
| Missing MTL, wrong model or original sprite | Inspect the first `glasnost-art` warning after leaving. Check IDs, target kinds, sibling files, orientation, frame ranges and size. Ensure the object is actually on screen. |
| `client_only` / `vfx` / `tilesets` or animated glTF rejected in ZIP | Remove gameplay fields (`rules`, `ai`, `ais`, `scripts`, `options`, `generators`, `maps`) from cosmetic ZIPs, or move client-only visuals and animated glTF models into `<dir>/visuals/` and run `mod_tool pack --split-cosmetics`. |
| `map.biome()` rejected in a mod generator | Packaged mod generators cannot call `map.biome(slug)`. Bind the generator design name via `generator_bindings` in a client-only cosmetic `tilesets.json` instead. |
| Edits have no effect | Close the match, build a new ZIP and use **Mods → Replace ZIP → Apply**. Check the displayed name and defaults. Files are held in memory during play. |

For a successful change, try both desktop and web, return to the menu, remove the mod and start a base skirmish. If a selection fails, the current game stays usable. If only a particular map fails, try another or return to the menu and remove the mod. Tell players which build and base you used and how to reproduce a working matchup.

## Sharing and multiplayer

Keep the intended ZIP order when testing a combination. The host can [share the selection](../multiplayer.md#play-with-a-mod) in a browser or relay room. Give the ZIP a clear name and include only files you want every guest to receive. Test with a guest who has just the target base game. Check your map, artwork, country choices and any **Mod Lua** seats on both clients. Gameplay scripts run for all sides after acceptance. An unshared room uses matching local rules, installed maps and the bundled Lua strategy, with gameplay scripts off. Keep the exact game, base, map, ordered rules and Lua sources for a saved game or replay.

Ship only your own or permitted files. Exclude local exports, archives and extracted assets. Keep source scripts for any frozen layout, along with the map seed, size, theater, starts and intended base. A package can change armies, display strings, audio, layered art, VFX hooks, scripted solo/co-op campaigns and how battles play within the engine’s existing mechanics. There is no hook for a custom simulation loop, native code or arbitrary loose game data in this format.
