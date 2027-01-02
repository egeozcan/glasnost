# Load a mod package

A Glasnost mod is one local ZIP. It can change just one thing, such as the computer opponent, or bring its own rules, gameplay scripts, opponents, maps, generators and art together. You still need the [Free Pack](../free-pack.md) or a compatible installation of Yuri’s Revenge. Ask the author which game and version they used.

[Field Command ZIP](../../site/mods/Field-Command.zip?raw=1) · [Frost and Ember ZIP](../../site/mods/Frost-and-Ember.zip?raw=1) · [Second Wind ZIP](../../site/mods/Second-Wind.zip?raw=1) · [Signal Reach ZIP](../../site/mods/Signal-Reach.zip?raw=1) · [Author guide](mod-authoring.md) · [Agent instructions](mods-for-agents.md) · [Manifest schema](../../data/schema/mod.schema.json) · [Catalog schema](../../data/schema/mod-catalog.schema.json)

1. Open the game on [desktop](../../README.md#play-on-your-desktop) or [web](../../README.md#play-in-your-browser). Wait for the Free Pack or choose your own **Game folder**.
2. Choose **Mods → Add ZIP**, pick the file and leave it zipped. Repeat **Add ZIP** to combine mods. Read the names, sizes, content types and load order notices. Choose **Apply**.
3. Choose **Skirmish**. If the selection includes maps, the first is selected. If it has an opponent, the first computer starts on **Lua**. **Gameplay Lua** runs automatically in regular local matches, including Watch, with any opponent. Choose **Start game** or adjust the setup as usual.
4. To play the original game again, return to **Mods → Turn all off → Apply**. Your list stays available. **Remove** forgets a ZIP in memory and leaves the file on your device.

## Play Comic Boom

The desktop and browser games include **Comic Boom**, switched off by default. Choose **Mods → Comic Boom → Enable → Apply**. When a vehicle you can see is destroyed, a pair of eyes blinks in the **BOOM!** above it. The animation lasts about a second. It leaves combat and sound unchanged.

The built-in offer uses no space in the list. Enabling it adds one ordinary ZIP. To switch it off, click **On** on its row and choose **Apply**. **Remove** restores the built-in offer. [Editable artwork and rebuilding instructions](../../crates/app/examples/comic_boom/).

## Combine mods

Try [Frost and Ember](../../site/mods/Frost-and-Ember.zip?raw=1) and the [Second Wind Ability add-on](../../site/mods/Second-Wind-Ability.zip?raw=1) together. Enable both and choose **Apply**. The result plays like standalone Second Wind. To try the same duel without the boost, switch the add-on from **On** to **Off** and apply again. Use either the standalone version or the pair. Enabling both copies of the ability shows a duplicate script notice. Both scripts still run. The manager compares the program source, event subscriptions and settings, so two scripts with the same filename can be different.

The manager reads enabled ZIPs from top to bottom. **Up** loads a mod earlier. **Down** loads it later. **Auto-sort load order** (**Auto-sort** on narrow screens) reorders enabled mods to satisfy declared `dependencies`, `requires` and `load_after` relations. The order also applies on desktop when you repeat `--mod` or `--mod-dir`.

```sh
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack \
  --mod site/mods/Frost-and-Ember.zip --mod site/mods/Second-Wind-Ability.zip
```

| Content | What takes effect |
| --- | --- |
| Rules | Apply each ZIP’s files in manifest order. Later patches win on the fields they set. A replacement discards all earlier rule layers. Put a patch after the mod that adds the IDs it uses. |
| Gameplay Lua | All enabled scripts run in order, each with its own memory. Numbers start at 1 across the list. The manager and the room offer show the numbers for each ZIP. |
| Lua opponents (`ai` / `ais`) | Legacy `ai` uses the last enabled mod declaring it. `ais` registers up to 16 named Lua opponents across enabled mods, selectable per computer seat (last entry per title, ignoring ASCII case, wins). |
| Art | Enabled art packs **layer per target** in load order with isolated per-ZIP file namespaces and shared pixel/triangle budgets. Later layers override matching targets while earlier non-overlapping targets stay active. Targets can refer to types from other mods. |
| Strings | Custom `strings` files layer in load order across `labels`, `units` and `countries`; later entries win per key. |
| Audio | Custom `audio` manifests layer in load order across `sounds`, `speech` and `music`; later entries win per ID/name. |
| Effects / vehicle destruction | `effects` (per-target `destroyed` and named `anim` VFX hooks) and legacy `vehicle_destroyed` layer per `(on, target)`. The default `destroyed` slot (no `target`) is shared with `vehicle_destroyed`. |
| Maps and designs | Each category keeps the last entry with a given title, ignoring ASCII case. Other entries keep their relative order. |

Each file path, including a model’s textures, refers only to the ZIP that declared it. Two ZIPs can both contain `setup.jsonc`. Give each mod a distinct manifest name, ignoring ASCII case. To update a mod, choose **Replace ZIP** (**Replace** on narrow screens) on its row. Pick the new file and choose **Apply**. The row keeps its position and On/Off setting. Cancelling the picker or choosing an invalid ZIP leaves the original in place. On desktop, mods loaded with `--mod-dir` also expose a one-click **Reload** button in the manager to re-read changes from disk.

Use Tab or the arrow keys to move, Enter or Space to activate and Page Up or Page Down to read a long list. **Cancel** or Escape discards pending changes. A failed import keeps the draft intact. If Apply fails, fix the order or switch off the incompatible entries and try again. Your previous game stays available.

The game keeps the local library across restarts: `<config>/glasnost/mods.json` and `<config>/glasnost/mods/<sha256>.zip` on desktop, and IndexedDB in the browser, including up to 16 saved load-order profiles. Applying a change to the enabled files or their order resets skirmish setup and the generated map. Editing only disabled entries preserves them. Successfully loading another game folder keeps the library available while re-checking `target_game` compatibility.

## Play together

Choose **Multiplayer** after applying your selection. In a browser or relay room choose **Share mods and host** (**Share mod and host** for one ZIP). Each guest reviews the offer and chooses **Download and join**. The game checks every ZIP and uses the list for this room, keeping each guest’s local choices intact. Share only distributable files. All files in every enabled ZIP travel together, including unused extras and overridden content. Disabled ZIPs stay local. See the [multiplayer guide](../multiplayer.md#play-with-a-mod) for generated maps, private rooms and reconnects.

## Browse the mod catalog

Both the browser and desktop games can browse static JSON mod catalogs directly from the Mod Manager without making any network requests until you open the catalog or follow a catalog link.

1. Open **Mods → Catalog** (on very short screens, scroll to **Browse catalog** at the bottom of the Installed list).
2. Type in the search box to filter by mod name, ID, author, summary, or tag (every space-separated word must match). Toggle **All / Compatible** to show only mods compatible with your currently mounted pack.
3. Use **Switch**, **Add feed**, and **Remove** to manage up to 16 custom catalog feed URLs alongside the built-in curated feed (`site/mods/catalog.json` on the hosted site). Custom feed URLs and your active feed selection persist in settings.
4. Choose **Download** on a mod card. The game fetches the ZIP over a direct connection, verifies its SHA-256 digest before unpacking or indexing it, and opens a dedicated verification and consent review screen showing the verified `mod.json` metadata, origin URL, `SHA-256: VERIFIED` digest, byte size, pack compatibility, declared capabilities (rules, art, audio, strings, effects, maps, gameplay Lua, Lua AIs, map generators), and dependencies. Nothing is ever auto-enabled: choose **Install and apply**, **Add disabled** (or stage into an open draft when you have unapplied mod changes), or **Decline**.

## Share a mod by URL

Share a direct link to any hosted mod ZIP pinned to its 64-character hexadecimal SHA-256 digest:

```text
https://egeozcan.github.io/glasnost/play/?mod=https://example.org/mods/My-Mod.zip&sha256=<64-hex-sha256>
```

You can also link directly to a catalog feed with `?catalog=https://example.org/mods/catalog.json`, or combine both (`?mod=...&sha256=...&catalog=...`). Links targeting the hosted site root forward to `/play/` with all query parameters intact; on the standalone web build, `?mod=`, `?sha256=`, or `?catalog=` automatically launch game mode.

On desktop, pass the same parameters alongside `--game --game-dir DIR` (without conflicting `--mod`, `--mod-dir`, `--rules`, `--lua-ai`, `--lua-map`, `--map`, `--viewer`, `--bench`, `--offscreen`, `--check-rules`, or `--export-rules`):

```sh
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack \
  --mod-url https://example.org/mods/My-Mod.zip \
  --mod-sha256 <64-hex-sha256>

cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack \
  --catalog-url https://example.org/mods/catalog.json
```

* **Mandatory SHA-256 verification:** `?sha256=` / `--mod-sha256` is required for every direct mod URL. The game hashes the downloaded bytes and rejects any mismatch before opening or indexing the ZIP.
* **Explicit consent:** Remote mods always open the verification and consent screen after hashing and inspection. A link never auto-enables or silently applies a mod.
* **Direct HTTPS only:** Remote URLs must use `https://` (`http://` is permitted only for local development on `localhost`, `127.0.0.1`, or `[::1]`, and an `https://` page or feed cannot reference a localhost target). HTTP `3xx` redirects are rejected without following.

## Host a static JSON catalog

Any static host (GitHub Pages, Cloudflare R2, S3, Netlify, or a local server) can publish a mod catalog feed conforming to [`data/schema/mod-catalog.schema.json`](../../data/schema/mod-catalog.schema.json). See [`site/mods/catalog.json`](../../site/mods/catalog.json) for the official Free Pack catalog example.

Top-level fields (`additionalProperties: false`, no `null` values on optional fields):

| Field | Requirement |
| --- | --- |
| `schema` | Integer `1` (required) |
| `name` | 1–48 printable ASCII characters (required) |
| `description`, `homepage`, `updated` | Optional catalog metadata (`homepage` must be a valid `https://` or localhost URL) |
| `mods` | Array of 0–256 mod entries (required) |

Each entry in `mods` declares `id` (unique lowercase slug `1–48` chars), `name` (1–32 chars matching `mod.json`), `author` (1–48 printable ASCII), `version` (1–32 ASCII), `summary` (1–160 printable ASCII), `url` (relative to the catalog URL or absolute), `bytes` (exact ZIP size, `1..=64 MiB`), and `sha256` (lowercase 64-hex SHA-256 digest), plus optional `tags` (up to 8 lowercase slugs), `target_game` (`"any"`, `"free"`, or `"yr"`), `thumbnail`, and `homepage`.

Hosting requirements:

* **HTTPS and localhost rules:** Serve catalogs and ZIPs over `https://`. Plain `http://` is accepted only for `localhost`, `127.0.0.1`, and `[::1]`, and a non-localhost `https://` feed cannot reference localhost entries.
* **No redirects:** Serve catalog JSON and mod ZIPs from direct URLs returning `200 OK`. Both desktop and browser clients reject `3xx` redirects.
* **CORS headers for web clients:** Cross-origin hosts must send `Access-Control-Allow-Origin: *` (or the game’s origin) on both the catalog JSON and the `.zip` files.
* **Size limits:** Catalog feeds are capped at **512 KiB**; each mod ZIP is capped at **64 MiB**.

## Play Field Command

[Download Field Command](../../site/mods/Field-Command.zip?raw=1) for the Free Pack and start a standard skirmish. Each enemy unit you destroy earns your army 10 XP. Click or tap **Upgrades** at the lower left. After two kills choose +5% tank speed or 10% cheaper infantry, or save 40 XP for 8% cheaper tanks. Each purchase lasts for this match. The computer earns and spends its own XP. See [eligible units, controls and editable rules](../../crates/app/examples/field_command/).

## Play Frost and Ember

Choose **Frost** for yourself and **Ember** for the computer. Leave **Mod Narrows** selected and choose **Start game**. Each army gets four vehicles. Frost’s Rimes have the reach and speed to keep moving, while Ember’s Kilns have the advantage at close range. The Charge opponent uses the public start markers and visible contacts.

The [source](../../crates/app/examples/frost_and_ember/) contains a complete replacement with two countries, two sides, new units and weapons, a Lua opponent and the script that produced the fixed map. Use the [author guide](mod-authoring.md#build-the-tools-and-the-demos) to reproduce the ZIP, [change the starting army](mod-authoring.md#your-first-edit) or [add a third country](mod-authoring.md#add-a-third-country-and-army).

## Play Second Wind

[Download Second Wind](../../site/mods/Second-Wind.zip?raw=1) and choose **Mods → Add ZIP → Apply** with the Free Pack ready. Look for **Gameplay Lua** on the menu. Start **Frost** against **Ember** on **Mod Narrows**. For a hands-off match, switch **You** to **AI**, choose **Lua** for both computers and select **Watch game**.

The opening message explains the ability. The first time a vehicle survives a hit below half health, it regains a quarter of its maximum HP and hits 50% harder. The bonus ends on the first 15-tick timer pulse at least 90 ticks later. A vehicle gets one activation per match. The [gameplay script](../../crates/app/examples/second_wind/content/wind.lua) controls the ability for both sides. The [Charge opponent](../../crates/app/examples/frost_and_ember/content/charge.lua) independently orders its own vehicles.

To [build and check this ZIP](../../crates/app/examples/second_wind/), use the same commands as for Frost and Ember with the `second_wind` example. See the [gameplay API](../dev/lua-gameplay.md) for a two-file mod without an opponent or a custom map.

## Play Signal Reach

[Signal Reach](../../crates/app/examples/signal_reach/) is a complete example for the Free Pack. Run these commands from the repository root. Skip the first command if you have already generated the pack. Choose a new output filename each time.

```sh
cargo run --release -p glasnost-freepack -- free-pack
cargo run -p glasnost-app --example signal_reach -- free-pack signal-reach.zip
```

Choose **Mods → Add ZIP → Apply** on the hosted Free Pack or run the desktop game with the ZIP already selected.

```sh
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack --mod signal-reach.zip
```

* **Breakwater** offers four starting positions around a reservoir. Its layout was made with Crosscurrent, seed 71, size 104, temperate terrain. Try **Choose map → Generate map** for a fresh **Mod Crosscurrent** preview. Change the seed or number of starts, then choose **Preview → Use map**.
* **Lookout** deploys its builder, develops a base and sends patrols toward the other start markers. To watch it, change **You** to **AI**, select **Lua** and choose **Watch game**.
* Start with **14,500 credits** and **Crates** off. The second rules file changes the first file’s credit default and adds a `LANTERN` vehicle with a `PulseLight` weapon. Look for the twin masts on your starting builder. The same model in a smaller size targets the new vehicle.

The example [builder](../../crates/app/examples/signal_reach/main.rs) reads the Free Pack terrain palette, runs the design, writes the finished layout to the ZIP and validates the package. It includes the [setup patch](../../data/synthetic/user-rules/setup.jsonc) and these [editable sources](../../crates/app/examples/signal_reach/content/). It copies no game archives.

### Try one part of Signal Reach

Each download works on its own with the Free Pack. Enable several together to combine them. The full Signal Reach also includes the Lantern rules and custom models.

| Download | What to look for |
| --- | --- |
| [Opening Funds](../../site/mods/Opening-Funds.zip?raw=1) | 13,500 starting credits and Crates off |
| [Lookout](../../site/mods/Lookout.zip?raw=1) | Select **Lua** and watch the computer build its base |
| [Crosscurrent](../../site/mods/Crosscurrent.zip?raw=1) | **Choose map → Generate map → Mod Crosscurrent** |
| [Breakwater](../../site/mods/Breakwater.zip?raw=1) | A fixed four-start layout under **Mod Breakwater** |

The [builder and editable manifests](../../crates/app/examples/signal_reach/) reproduce these ZIPs.

## Make your own ZIP

Start small. For a rules-only mod, put `setup.jsonc` and a text file named `mod.json` in an empty folder. Copy the setup patch linked above and use this manifest.

```json
{"schema":1,"name":"Opening Funds","rules":["setup.jsonc"]}
```

Use [`mod_tool pack`](mod-authoring.md#pack-the-files) to package just the referenced files, or run `zip ../funds.zip mod.json setup.jsonc` from that folder. Open the ZIP and check that `mod.json` is at the top level. Choose **Mods → Add ZIP → Apply → Skirmish** and look for **13,500** credits. To try an edit, change the patch, make a fresh ZIP and choose **Mods → Replace ZIP → Apply**.

Here is the full Signal Reach manifest. Use UTF-8 JSON with no comments, trailing commas, duplicate keys or extra fields. Keep `schema`, `name` and any one or more content fields. Omit unused fields.

```json
{
  "schema": 1,
  "name": "Signal Reach",
  "rules": ["rules/setup.jsonc", "rules/lantern.jsonc"],
  "ai": "lookout.lua",
  "generators": [{ "name": "Crosscurrent", "file": "crosscurrent.lua" }],
  "maps": [{ "name": "Breakwater", "file": "maps/breakwater.map" }],
  "art": "glasnost-art/pack.json"
}
```

To use an individual component, keep just its line alongside `schema` and `name` and remove any trailing comma. Put every referenced file inside the ZIP. For example, an opponent needs just `lookout.lua` beside `{"schema":1,"name":"Lookout","ai":"lookout.lua"}` in `mod.json`. For the other components, these are the files and choices to try.

| Field | What to include | Where to try it |
| --- | --- | --- |
| `id`, `version`, `author`, `description`, `target_game` | Optional metadata and base-game compatibility (`"any"`, `"free"` or `"yr"`). `id` is a lowercase slug (`1–48` chars) used for relations. | Shown in the Mod Manager and `mod_tool check` metadata. |
| `modules`, `exports`, `dependencies`, `imports` | Optional [Lua modules and shared libraries](#lua-modules-and-shared-libraries). | Load providers before consumers. |
| `requires`, `conflicts`, `load_after` | Optional arrays of up to 8 mod `id` slugs each declaring dependencies, incompatibilities or preferred order. | Checked on **Apply**; use **Auto-sort load order** to fix ordering. |
| `rules` | One or more [JSONC rules files](rules-files.md) in application order | Skirmish defaults, unit properties and production |
| `scripts` | Up to four [gameplay Lua programs](../dev/lua-gameplay.md), for example `"scripts":[{"file":"koth.lua","api_version":2,"events":["start","building_captured"],"every":15,"units":true,"buildings":true,"houses":true,"override_victory":true}]` | Shared rooms, local regular skirmishes and Watch. Programs run in list order for all sides. |
| `ai` | One [Lua opponent](../dev/lua-ai.md), such as `lookout.lua` | Choose **Lua** in Skirmish or **Mod Lua** in a shared room on any computer row. Each seat has private memory. |
| `ais` | Named [Lua opponents](../dev/lua-ai.md) (`[{"name":"…","file":"…"}]`), up to 16 across enabled mods | Selectable by name per computer seat alongside legacy `ai`. |
| `generators` | Named [Lua map designs](../dev/lua-mapgen.md), such as `crosscurrent.lua` | **Choose map → Generate map** opens on your first design. Cycle designs with the arrows. |
| `maps` | Named skirmish layouts, such as `maps/breakwater.map` from the example ZIP | **Choose map** lists each with a **Mod** prefix alongside installed maps and the last accepted generated map. |
| `art` | [Art pack](../art-packs.md) with its manifest, models, images and sidecars directly in `glasnost-art/` | Layers per target across enabled mods. For builders alone, keep the first three entries of the example `pack.json` and include `beacon.obj` and `beacon.mtl`. |
| `strings` | UTF-8 JSON file (`max 256 KiB`) with optional `labels`, `units` (bare or `kind:ID`) and `countries` maps | Presentation-only display names, tooltips and lobby country names, layered in load order. |
| `audio` | UTF-8 JSON file (`max 128 KiB`) with optional `sounds`, `speech` and `music` entries referencing WAV/AUD files in the ZIP | Custom SFX, unit voices, EVA speech and music tracks, layered in load order. |
| `effects` | Array of presentation-only PNG sprite-sheet VFX hooks (`on`: `"destroyed"` or `"anim"`, `target`, `file`, `columns`, `rows`, optional `offset` and `scale`) | Per-target unit/building destruction and named animation VFX hooks, layered per `(on, target)`. |
| `vehicle_destroyed` | Legacy PNG sprite sheet and its grid, as in [Comic Boom](../../crates/app/examples/comic_boom/content/mod.json) | Shares the default `"destroyed"` slot (no `target`) for any visible vehicle destruction. |

To rebuild Signal Reach, edit a copy of the [nine files in the example](mod-authoring.md#combine-the-components). From the folder containing `mod.json`, list the files explicitly to leave out backups and hidden metadata. Choose a new output name each time so old entries cannot carry over.

```sh
zip -X ../My-Reach.zip mod.json rules/setup.jsonc rules/lantern.jsonc lookout.lua crosscurrent.lua maps/breakwater.map glasnost-art/pack.json glasnost-art/beacon.obj glasnost-art/beacon.mtl
```

### How the parts fit

**Effects and vehicle destruction** play PNG sprite-sheet animations (presentation-only). Set `file` to a PNG and specify positive `columns` and `rows`. The grid must divide the image exactly into 1–64 frames of at most 512 × 512 logical pixels each (optional `scale` `1..=4`). `scale: 1` limits are 4 MiB PNG, 4,096 pixels per side and 1,048,576 pixels total. Frames run left to right, then top to bottom, at 48 ms per frame on the game clock. Optional `offset` moves the centre in pixels, right then down, from −512 to 512 per axis (default `[0, 0]`). Entries in `effects` take `on: "destroyed"` (optional unit/building `target` ID, or omit for the default vehicle-destruction slot shared with legacy `vehicle_destroyed`) or `on: "anim"` (required animation/shot-animation `target` name), layering per `(on, target)` in load order.

**Rules** follow the same patch and replacement semantics as `--rules`. A replacement discards earlier layers. Use a private `--export-rules` snapshot to find gameplay IDs and `--check-rules` on the separate files to diagnose errors. Targets must resolve at menu time and on the chosen map. Generation uses the game folder’s terrain palette. The match uses your final rules. Keep numeric references, especially overlay registry positions, compatible with the layouts you supply or generate.

**Graphics** use the final IDs, so models and icons can name a new type from your rules. Sprites use the resolved SHP filename. Enabled mods’ `glasnost-art/pack.json` files **layer per target** in load order, keeping each ZIP’s file namespace isolated while sharing pixel and triangle budgets. Include all textures, buffers and materials beside each layer’s `pack.json`; neither other ZIPs nor an installed art pack can fill gaps inside that layer. The installed pack is used when no enabled ZIP declares `art`.

An invalid declaration or missing primary file stops the load. A missing sidecar, bad model or unknown target at match load skips that entry and falls back to game graphics. A model can also turn out to be invisible at a particular angle during play. When you return to the menu, the game shows one warning explaining any such fallback.

**Scripts** compile at selection. They run in the existing integer Lua hosts with instruction and memory limits and no file or network access. A generator runs once per preview and can request 2–8 starts. An invalid recipe leaves the generator open to adjust the inputs or change design. A runtime fault in an opponent disables the affected seat’s program. A gameplay script runs once per matching event batch. Its `events` can include `start`, `entered`, `captured`, `damaged` and `destroyed`. A positive `every` adds a timer. Supply an interval or at least one event. Use `units: true` for a roster. A faulty batch is discarded and that script stops for the match. A fault identifies its global script number. With multiple mods the game also shows its mod name and position inside that manifest. Deathmatch uses its own tactics. Only selected or explicitly accepted ZIPs supply package scripts. Maps, replays and snapshots cannot supply code.

**Multiplayer** checks the ordered rule inputs in the room and the resolved rules, setup and map at game start. A shared room also checks the exact ZIPs in order and any generated map, plus the active Lua programs and settings. Everyone loads the same packaged art. In an unshared room, players provide compatible local rules and installed maps. Local artwork can differ and Lua seats use the bundled strategy. Gameplay scripts stay off in unshared rooms, Deathmatch and the viewer. For saves and replays, keep the exact game, rules, map and Lua sources used for that match.

**Desktop startup** requires `--game --game-dir DIR` with one `--mod FILE.zip` per archive or `--mod-dir DIR` per unpacked mod folder (repeatable and mixable in load order). Unpacked folders pack in memory and expose one-click **Reload** in the Mod Manager on desktop. An unreadable, malformed, duplicate or over-budget input stops startup and identifies the argument by its position. If the inputs are valid but the combination cannot be played, the manager opens with the proposed order. Edit it or cancel to use the base game. Pick your map in Skirmish. Combining `--mod`/`--mod-dir` with `--map`, the viewer, benchmarks, `--check-rules`, `--export-rules` or standalone `--rules`, `--lua-ai` or `--lua-map` is unsupported. Start without standalone rules or scripts to use **Mods**. On Linux the chooser uses the desktop file portal.

## Lua modules and shared libraries

To split a script inside one ZIP, add `"modules":[{"name":"math.step","file":"lib/step.lua"}]` to its manifest. Put `return function(n) return n + 1 end` in `lib/step.lua`. Any packaged AI, gameplay script, generator or module in that ZIP can now call `local step = require("math.step")` and use `step(4)`. The name is a declaration, so the game never searches folders or guesses filenames.

To share that helper between ZIPs, package a library first. This example also offers a rules patch and a two-frame PNG sheet. Supply your own evenly divisible horizontal sheet in `flash.png` and a normal [rules file](rules-files.md) in `start.jsonc`. Omit the corresponding entries in both manifests if you only need Lua.

```json
{
  "schema": 1, "id": "steps", "name": "Steps", "version": "1.0",
  "modules": [{"name": "math.step", "file": "lib/step.lua"}],
  "exports": {
    "modules": ["math.step"],
    "rules": [{"name": "start", "file": "start.jsonc"}],
    "assets": [{"name": "fx.flash", "file": "flash.png", "columns": 2, "rows": 1}]
  }
}
```

A second ZIP can use those exports. Put `local step = require("shared.step")` and `memory.count = step(memory.count or 0)` on separate lines in `round.lua`.

```json
{
  "schema": 1, "name": "Rounds",
  "dependencies": [{"id": "steps", "version": "1.0"}],
  "imports": {
    "modules": [{"from": "steps", "name": "math.step", "as": "shared.step"}],
    "rules": [{"from": "steps", "name": "start"}],
    "assets": [{"from": "steps", "name": "fx.flash", "on": "destroyed"}]
  },
  "scripts": [{"file": "round.lua", "every": 30}]
}
```

Enable **Steps** before **Rounds**. Each library needs an explicit `id`. Each direct dependency pins its exact manifest `version`, its entire ZIP's `sha256` (64 lowercase hex digits), or both. Both must match when present. Repacking can change the digest. A dependency can have dependencies of its own. Enable every provider in order and choose a compatible base game. **Auto-sort** fixes order. It cannot supply missing ZIPs, resolve cycles or choose a replacement. Catalog installs never fetch dependencies automatically. A shared room includes all enabled shared ZIPs in order and binds their exact bytes to the match, including libraries with no Lua entry points.

* Use at most 8 direct dependencies. Keep each `modules`, `rules` or `assets` list in the library declarations to 32 entries. Give each logical name or alias 1–64 lowercase ASCII letters, digits, underscores and separating dots. Start each segment with a letter or underscore. Omit the `.lua` suffix. Use a separate declared file for each role.
* Modules are private by default. Import public names from direct dependencies only. Each alias must be unique and separate from local names. A library helper retains access to its own private helpers and imports. Neither `requires` nor `load_after` grants access to exports. Use `dependencies` alone for a required library.
* Exports alone have no effect. Imported templates apply in list order immediately before the consumer's own rules. Imported PNG grids use the normal effect limits and `on` and `target` fields at the consumer's position. Bind each trigger once per consumer, including local effects. Later mods can override it.
* Declaring local or imported Lua modules reserves `require` in all Lua files in that package. Use only a direct call with one plain single- or double-quoted name in parentheses. Dynamic names, escapes in names, shadowing, private cross-package access and cycles fail validation, even in unused code. Avoid identifiers beginning with `__glasnost_` in linked code. Standalone Lua files have no loader.
* The first call runs the module in the entry's VM and caches its first return value, including `false` or `nil`. Aliases of the same module share the same object. Each AI decision, gameplay batch or generator run starts fresh. Store persistent script state in permitted `memory` values. Modules share the caller's capabilities, fuel, heap and request limits.
* Each UTF-8 source can use 64 KiB and up to 1,024 import sites. An entry including its reachable code can use 32 distinct modules, 256 KiB of authored source and 320 KiB after linking. The whole linked program, including generated helpers, gets 16,384 instructions, 128 functions and a conservative limit of 2,048 identifier and quoted-string occurrences to bound constants. Authored nesting stays at 32 levels.
* Module sources, including unused ones, can total 512 KiB per ZIP, 2 MiB enabled and 8 MiB installed. Linked compiler input counts repeated code once **per entry**, including overridden entries. The limit is 4 MiB per ZIP and per enabled set, with up to 16 MiB of locally linked input across installed ZIPs. Exported templates and sheets count against rules and image budgets even when unused. Each application also counts against the relevant rules or effect limits.

## Package limits

* **Local library vs active match:** Keep up to **32 installed mods** (disabled entries count), **256 MiB** combined compressed and expanded data, **2,048** archive entries, and up to **16 load-order profiles** in the local library (plus up to 64M effect pixels and 128 MiB audio). Active enabled mods and multiplayer shares stay within **8 enabled mods**, **64 MiB** compressed and expanded, **512** archive entries, 16M effect pixels and 32 MiB audio. Use Store or Deflate compression. Each file is limited to 16 MiB and `mod.json` to 64 KiB. Encryption and links are unsupported.
* Paths are relative to the ZIP root, ASCII case-insensitive, up to 192 bytes and eight components separated by `/`. Each component is 1–128 characters with letters, digits, spaces, hyphens, underscores and dots. No leading or trailing spaces or dots. Avoid hidden system files. Duplicate paths, case collisions, file/folder conflicts and repeated declarations of the same input fail the load. Safe extra files such as a README count toward limits. They never enter game data lookup.
* Use 1–32 ASCII characters for the mod name and 1–24 for each map, design, named AI or profile title. Letters, digits, spaces and `_ - . ' ( )` are accepted. Trim the ends. Titles must be unique within each list, ignoring case. Optional `id`, `requires`, `conflicts` and `load_after` slugs are 1–48 lowercase chars (`[a-z0-9._-]`), up to 8 entries per relation list. Optional `version` (1–32 chars), `author` (1–48 chars) and `description` (1–160 chars) are single-line printable ASCII.
* Active rules use at most 32 `.jsonc` files totaling 16 MiB (with the same combined limits on rules values and aliases).
* Each ZIP can declare one legacy `.lua` `ai` and/or named `ais`. Enabled mods together allow up to **16 named `ais`**, **4 `.lua` gameplay scripts**, **16 `.lua` generators** and **16 `.map` layouts** (count even maps, designs and AIs replaced by later entries). Each script is UTF-8 and at most 64 KiB. Up to **32 combined `effects`** (including legacy `vehicle_destroyed`) are allowed across enabled mods.
* `strings`: max 256 KiB UTF-8 JSON per mod, 2,048 entries per mod / 4,096 combined (keys 1–96 ASCII bytes, values 1–256 UTF-8 bytes).
* `audio`: max 128 KiB UTF-8 JSON per mod, 8 MiB per WAV/AUD file, 16 MiB decoded 16-bit PCM per clip, 128 `sounds` / 256 combined (1–8 files each), 64 `speech` / 128 combined, 16 `music` / 32 combined.
* The [rules limits](rules-files.md) and [art limits](../art-packs.md) still apply. Each art manifest allows 1–256 entries and 128 KiB. Recognized art files count toward the 32 MiB input budget with a maximum of 8 MiB each.

### Extra skirmish maps

The [map writer](../../crates/mapgen/src/writer.rs) and Breakwater show the accepted layout. Make a generator if you want to draw terrain in Lua. To ship one particular result, put the writer’s bytes in the ZIP and declare it under `maps`. Use the same game and terrain tiles as your players. Missions, triggers, scripts and embedded rules are outside this format.

* Use printable ASCII, LF or CRLF and a final newline. No comments, repeated sections or duplicate keys. Allow up to 511 bytes per line, 65,536 lines and 4 MiB per map, with 32 MiB total map text and a separate 32 MiB total for decoded packed blocks across enabled ZIPs.
* Supply `[Map]` with `Size=0,0,width,height`, `LocalSize=left,top,width,height` inside that area and a supported `Theater`. Dimensions must be 2–160. Supply `[Waypoints]` with consecutive keys starting at `0` for 2–8 distinct playable cells encoded as `1000*y+x`. Use unsigned decimal coordinates of up to six digits. Keep each coordinate list within 63 bytes and place commas immediately after the digits.
* Supply a complete `[IsoMapPack5]` with one 11-byte record per legal cell (height levels `0..=14`) and an optional zero end record. Start waypoints are checked for usability at their stored terrain height. `[OverlayPack]` and `[OverlayDataPack]` are optional together, each decoding to 512 × 512 bytes. For overlays, set `NewINIFormat=2` or later in `[Basic]` (use `4` when also including object sections). `[Preview]` with `Size=0,0,width,height` and `[PreviewPack]` are optional together, with exactly three bytes per pixel, at most 1,024 on either side and 524,288 pixels. Use padded base64 in consecutive keys starting at `1` with at most 127 characters per value. Each packed chunk expands to at most 8,192 bytes.
* Optional object sections (`[Terrain]` up to 1,024 entries, `[Structures]` up to 256 entries with 6–17 fields, `[Units]` up to 256 entries with 7–14 fields, `[Infantry]` up to 256 entries with 8–14 fields) require `NewINIFormat=4` or later in `[Basic]`. Each entry value is at most 127 bytes, uses plain decimal integers, `0`/`1` booleans and legal cells inside the map footprint. Anti-trigger tag checks require object tag fields to be literally `None` (or empty only as the final field).
* Optional `[Header]` gives `NumberStartingPoints`, `StartX`, `StartY`, `Width`, `Height` and matching `Waypoint1` through `WaypointN` distinct marker pairs within that extent, including the edges. Width and height must be positive. Both `StartX + Width` and `StartY + Height` must be at most 1,024. Optional `[Basic]` accepts `Name`, `NewINIFormat`, `MinPlayers`, `MaxPlayers`, `GameMode`, `MultiplayerOnly` and `TiberiumGrowthEnabled`. Use the spelling shown here.

## Check a package

If a ZIP fails to load, read the menu message and check the root manifest, referenced filename or rules layer. If a match fails to start, check the selected map and whether your target IDs, terrain and media exist in that game. Go back to the menu to remove the mod. Share only content you are allowed to distribute. Keep game archives, extracted assets and private rules exports out of shared ZIPs.

For quick checks, [run mod_tool](mod-authoring.md#run-the-checker) with one ZIP or several in order. To trace a rules change, [explain the field](mod-authoring.md#explain-a-rules-field). Use the [diagnostic table](mod-authoring.md#diagnose-the-first-failure) for common failures. To compare the demos across platforms, build Signal Reach as above, make a second Free Pack with the [local art example](../art-packs.md#try-it-with-the-free-pack) in `art-base`, and run

```sh
GLASNOST_FREE_PACK="$PWD/free-pack" GLASNOST_MODERN_PACK="$PWD/art-base" GLASNOST_MOD_ZIP="$PWD/signal-reach.zip" \
  cargo test -p glasnost-app --lib mod_tests -- --include-ignored --nocapture > mod-test.log
cargo xtask web --release
node web-tests/mods.mjs --free-pack free-pack --mod signal-reach.zip --native mod-test.log
node web-tests/mods.mjs --free-pack free-pack --duel --mod site/mods/Frost-and-Ember.zip --native mod-test.log
node web-tests/mods.mjs --free-pack free-pack --gameplay --mod site/mods/Second-Wind.zip --native mod-test.log
node web-tests/mods.mjs --free-pack free-pack --gameplay --mod site/mods/Frost-and-Ember.zip --add-on site/mods/Second-Wind-Ability.zip --native mod-test.log
```

The test executable runs from the app crate, so the three environment variables use absolute paths. See [browser test setup](../web.md) for Chromium. After `cargo xtask site`, replace `--free-pack free-pack` with `--site` to check the hosted build. The browser test compares native map and game hashes at the start and after 16 ticks, removes the mod, reloads the same ZIP, then plays a base skirmish. Signal Reach also exercises a generated layout. The `--duel` and `--gameplay` runs select Frost and Ember on Narrows. The latter also checks rejection of a ZIP with invalid gameplay Lua. The native Second Wind test follows a Watch match through combat and expiry.

To compare the four standalone Signal Reach downloads together with Field Command, build the site and [the native checker](mod-authoring.md#build-the-tools-and-the-demos), then run `node web-tests/mods.mjs --site --standalone`. This compares the rules and simulation hashes from `mod_tool check` with the browser on both Breakwater and a generated Crosscurrent map.

## Check shared rooms

Build the release site and install the [Chromium test prerequisites](../web.md). Run from the repository root with the same checkout for both builds.

```sh
cargo xtask site
node web-tests/browser-rooms.mjs --mods
GLASNOST_FREE_PACK="$PWD/target/free-pack" cargo test --locked -p glasnost-app --lib \
  mod_tests::free_pack::ordered_mods -- --ignored --nocapture > ordered.log
node web-tests/browser-rooms.mjs --ordered ordered.log
GLASNOST_FREE_PACK="$PWD/target/free-pack" cargo test --locked -p glasnost-app --lib \
  net_tests::content::demos -- --ignored --nocapture --test-threads=1
```

The browser test joins a manual WebRTC room with a fresh guest, declines once, then accepts Second Wind at phone width and compares the opening game and two checkpoints. The relay tests use two native clients to check both armies on Narrows, a Second Wind activation and reconnect, and Signal Reach’s maps, models and Lua opponent. The ordered test replaces one ZIP and reorders two competing patches in the host manager and checks the winning rules against the native result on both peers. The mixed test adds 60 MiB of synthetic files to an in-memory copy of Frost and Ember and shares it with the ability add-on. A Chromium guest with its own local mods cancels during preparation, retries on a loopback relay and compares checkpoints with the native host. The browser test profile permits that local connection. The distribution ZIPs are unchanged.
