# Load a mod package

A Glasnost mod is one local ZIP. It can change just one thing, such as the computer opponent, or bring its own rules, gameplay scripts, opponents, maps, generators and art together. You still need the [Free Pack](../free-pack.md) or a compatible installation of Yuri’s Revenge. Ask the author which game and version they used.

[Field Command ZIP](../../site/mods/Field-Command.zip?raw=1) · [Frost and Ember ZIP](../../site/mods/Frost-and-Ember.zip?raw=1) · [Second Wind ZIP](../../site/mods/Second-Wind.zip?raw=1) · [Signal Reach ZIP](../../site/mods/Signal-Reach.zip?raw=1) · [Author guide](mod-authoring.md) · [Agent instructions](mods-for-agents.md) · [Manifest schema](../../data/schema/mod.schema.json) · [Catalog schema](../../data/schema/mod-catalog.schema.json)

1. Open the game on [desktop](../../README.md#play-on-your-desktop) or [web](../../README.md#play-in-your-browser). Wait for the Free Pack or choose your own **Game folder**.
2. Choose **Mods → Add ZIP**, pick the file and leave it zipped. Repeat **Add ZIP** to combine mods. Read the names, sizes, content types and load order notices. Choose **Apply**.
3. Choose **Skirmish**. If the selection includes maps, the first is selected. If it has an opponent, the first computer starts on **Lua**. **Gameplay Lua** runs automatically in regular local matches, including Watch, with any opponent. Choose **Start game** or adjust the setup as usual.
4. To play the original game again, return to **Mods → Turn all off → Apply**. Your list stays available. **Remove** forgets a ZIP in memory and leaves the file on your device.

## Choose mod options

Look for **Options** in the mod's contents. After **Apply**, open **Skirmish → Mod options**. The button appears only when an enabled mod supplies settings. Scroll through them in load order. Each label shows its mod ID and key so you can tell similar settings apart.

* **Toggle** switches a setting on or off. **Previous** and **Next** cycle through named choices.
* Use **−** and **+** to move one step within a range. On long ranges the **10x** buttons move ten steps at a time.
* **Reset** restores that setting's default. Choose **Done** to return to setup. The choices apply to both play and Watch.

Set options **before** generating a map. Changing one clears the local generated layout, even if the design ignores that setting. Preview again and choose **Use map**.

Skirmish and the [host screen](../multiplayer.md#play-with-a-mod) share your local choices. The game remembers up to 32 recently edited packages by mod ID, manifest version and exact ZIP fingerprint. Changing the version or repacking with different bytes starts a separate set of defaults. Restoring an earlier ZIP can bring back its choices. Missing or invalid preferences use the defaults.

When you host a new room with your own ZIPs, the game remembers your edits once the room confirms them. Joining a room, taking over as host, reconnecting or opening a save or replay leaves your preferences alone.

## Play Comic Boom

The desktop and browser games include **Comic Boom**, switched off by default. Choose **Mods → Comic Boom → Enable → Apply**. When a vehicle you can see is destroyed, a pair of eyes blinks in the **BOOM!** above it. The animation lasts about a second. It leaves combat and sound unchanged.

The built-in offer uses no space in the list. Enabling it adds one ordinary ZIP. To switch it off, click **On** on its row and choose **Apply**. **Remove** restores the built-in offer. [Editable artwork and rebuilding instructions](../../crates/app/examples/comic_boom/).

## Combine mods

Try [Frost and Ember](../../site/mods/Frost-and-Ember.zip?raw=1) and the [Second Wind Ability add-on](../../site/mods/Second-Wind-Ability.zip?raw=1) together. Enable both and choose **Apply**. The result plays like standalone Second Wind. To try the same duel without the boost, switch the add-on from **On** to **Off** and apply again. Use either the standalone version or the pair. Enabling both copies of the ability shows a duplicate script notice. Both scripts still run. The manager compares the program source, event subscriptions and settings, so two scripts with the same filename can be different.

The manager reads enabled ZIPs from top to bottom. **Up** loads a mod earlier. **Down** loads it later. **Auto-sort load order** (**Auto-sort** on narrow screens) reorders enabled mods to satisfy declared `dependencies`, `requires` and `load_after` relations. The order also applies on desktop when you repeat `--mod` or `--mod-dir`.

**Match presentation** loads shared mods first, then your enabled client-only cosmetics. Each group keeps its list order. Gameplay keeps the shared mods’ order. The manager’s override notices and `mod_tool check` use the exact list or argument order. If a cosmetic comes before a shared mod and both set the same display name, the shared mod wins in the checker and the cosmetic wins in the match. Both tools flag this order. Move client-only cosmetics to the end or choose **Auto-sort** to align the two.

```sh
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack \
  --mod site/mods/Frost-and-Ember.zip --mod site/mods/Second-Wind-Ability.zip
```

| Content | What takes effect |
| --- | --- |
| Rules | Apply each ZIP’s files in manifest order. Later patches win on the fields they set. A replacement discards all earlier rule layers. Put a patch after the mod that adds the IDs it uses. |
| Mod options | All enabled settings appear in declaration order within each ZIP. If two use the same key, disable one of the conflicting mods before applying. |
| Gameplay Lua | All enabled scripts run in order, each with its own memory. Numbers start at 1 across the list. The manager and the room offer show the numbers for each ZIP. |
| Lua opponents (`ai` / `ais`) | Legacy `ai` uses the last enabled mod declaring it. `ais` registers up to 16 named Lua opponents across enabled mods, selectable per computer seat (last entry per title, ignoring ASCII case, wins). |
| Art | Enabled art packs **layer per target** in load order with isolated per-ZIP file namespaces and shared pixel/triangle budgets. Later layers override matching targets while earlier non-overlapping targets stay active. Targets can refer to types from other mods. Animated glTF entries (`animations`) require a client-only cosmetic ZIP. |
| VFX (`vfx`) | Client-only cosmetic `vfx.json` manifests layer in load order: later entries win per particle/beam/decal/status ID and per `(on, target)` hook; `tag_rules` combine across layers up to 64 rules. |
| Tilesets (`tilesets`) | Client-only cosmetic `tilesets.json` manifests layer in load order: later biome redefinitions replace earlier ones with the same slug and move to the end of effective load order; `map_bindings` and `generator_bindings` override per normalized key. |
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
4. Choose **Download** on a mod card. The game fetches the ZIP over a direct connection and verifies its SHA-256 digest before unpacking or indexing it. Review the verified `mod.json` metadata, origin URL, digest, byte size, pack compatibility, capabilities and dependencies. The review identifies animated models, VFX and tilesets alongside rules, mod options, art, audio, strings, effects, maps and Lua programs. It marks client-only packages that stay out of room offers and replay requirements. Choose **Install and apply**, **Add disabled** (or stage into an open draft when you have unapplied mod changes), or **Decline**. With a standalone Lua map, only client-only cosmetic packages can be added, even as disabled rows.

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

## Add doctrines, active abilities, and HUD widgets

Use a [mod action rules layer](mod-actions.md) to add research branches, custom currencies and targeted abilities to a standard skirmish. Local games and shared rooms use the same orders. Gameplay Lua can subscribe to `mod_action` for custom effects, and opt into `"hud": true` to publish [declarative mod HUD trackers, world indicators and modal choice cards](mod-hud.md).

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
| `client_only` | Optional boolean (default `false`). Marks a purely visual/audio client-only cosmetic package that never enters multiplayer offers, replay dependencies or simulation hashes. Cannot be combined with gameplay fields (`rules`, `ai`, `ais`, `scripts`, `options`, `generators`, `maps`, `modules`, `exports`, `dependencies`, `imports`, `campaign`). | Layers locally over any shared match or standalone `--lua-map` session. Required for animated glTF models in a ZIP. |
| `requires`, `conflicts`, `load_after` | Optional arrays of up to 8 mod `id` slugs each declaring dependencies, incompatibilities or preferred order. | Checked on **Apply**; use **Auto-sort load order** to fix ordering. Shared gameplay `requires` cannot target a client-only cosmetic mod. |
| `rules` | One or more [JSONC rules files](rules-files.md) in application order | Skirmish defaults, unit properties and production |
| `options` | Up to 16 [toggles, stepped integers or named choices](mod-authoring.md#mod-options) per ZIP, 32 across enabled mods | **Mod options** in Skirmish and rooms sharing the ZIPs. Gameplay and generator scripts can read the choices. |
| `scripts` | Up to four [gameplay Lua programs](../dev/lua-gameplay.md), for example `"scripts":[{"file":"koth.lua","api_version":2,"events":["start","building_captured"],"every":15,"units":true,"buildings":true,"houses":true,"override_victory":true,"hud":true}]`. A campaign ZIP declares exactly one entry with `"mission": true` (requiring `"api_version": 2`, `"hud": true` and `"start"`). | Shared rooms, local regular skirmishes and Watch run ordinary scripts only; campaign missions run strictly the selected campaign ZIP's `"mission": true` controller. |
| `campaign` | Optional [scripted campaign](#scripted-campaigns-campaign) manifest with 1–16 solo/co-op missions, localization tables, briefing/result art PNGs, WAV audio cues and per-mission scenario JSON files. Requires explicit `id` and `version` and one `"mission": true` script. | Main menu → **Campaigns** (solo briefing/play or shared co-op hosting). |
| `ai` | One [Lua opponent](../dev/lua-ai.md), such as `lookout.lua` | Choose **Lua** in Skirmish or **Mod Lua** in a shared room on any computer row. Each seat has private memory. |
| `ais` | Named [Lua opponents](../dev/lua-ai.md) (`[{"name":"…","file":"…"}]`), up to 16 across enabled mods | Selectable by name per computer seat alongside legacy `ai`. |
| `generators` | Named [Lua map designs](../dev/lua-mapgen.md), such as `crosscurrent.lua` | **Choose map → Generate map** opens on your first design. Cycle designs with the arrows. |
| `maps` | Named skirmish layouts, such as `maps/breakwater.map` from the example ZIP | **Choose map** lists each with a **Mod** prefix alongside installed maps and the last accepted generated map. |
| `art` | [Art pack](../art-packs.md) with its manifest, models, images and sidecars directly in `glasnost-art/` | Layers per target across enabled mods. For builders alone, keep the first three entries of the example `pack.json` and include `beacon.obj` and `beacon.mtl`. |
| `strings` | UTF-8 JSON file (`max 256 KiB`) with optional `labels`, `units` (bare or `kind:ID`) and `countries` maps | Presentation-only display names, tooltips and lobby country names, layered in load order. |
| `audio` | UTF-8 JSON file (`max 128 KiB`) with optional `sounds`, `speech` and `music` entries referencing WAV/AUD files in the ZIP | Custom SFX, unit voices, EVA speech and music tracks, layered in load order. |
| `vfx` | UTF-8 JSON file (`max 256 KiB`, `schema: 1`) with custom particles, beams, decals, status shaders, tag rules and event hooks. **Client-only cosmetic packages only** (forbids gameplay fields). | Presentation-only combat, trail, ground decal and unit status visuals layered locally. |
| `tilesets` | UTF-8 JSON file (`max 256 KiB`, `schema: 1`) with custom biomes, terrain layers, props, ambiance and map/generator biome bindings. **Client-only cosmetic packages only** (forbids gameplay fields). | Presentation-only terrain reskins, fog/lighting ambiance and map/generator biome selection layered locally. |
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

**Scripts** compile at selection. They run in the existing integer Lua hosts with instruction and memory limits and no file or network access. A generator runs once per preview and can request 2–8 starts. An invalid recipe leaves the generator open to adjust the inputs or change design. A runtime fault in an opponent disables the affected seat’s program. A gameplay script runs once per matching event batch. Its `events` can include v1 events (`start`, `entered`, `captured`, `damaged`, `destroyed`) or v2 events (including `mod_action`). A positive `every` adds a timer. Supply an interval or at least one event. Use `units: true` for a roster and `hud: true` (v2) for [declarative HUD trackers, choice cards and world indicators](mod-hud.md). A faulty batch is discarded and that script stops for the match (retiring any HUD widgets it published). A fault identifies its global script number. With multiple mods the game also shows its mod name and position inside that manifest. Deathmatch uses its own tactics. Only selected or explicitly accepted ZIPs supply package scripts. Maps, replays and snapshots cannot supply code.

**Client-only cosmetic packages (`client_only`, `vfx`, `tilesets`, animated glTF)** enforce a strict gameplay-exclusion rule: declaring `"client_only": true`, `"vfx"`, or `"tilesets"` forbids `rules`, `ai`, `ais`, `scripts`, `options`, `generators`, `maps`, `modules`, `exports`, `dependencies`, `imports`, and `campaign` in the same `mod.json`. A client-only ZIP cannot satisfy a library dependency. Client-only ZIPs **never** enter multiplayer room offers, room transfers, replay dependencies, saved-room requirements, or simulation/layout hashes; they apply locally for presentation only, and adding or removing them leaves shared base ZIP digests bit-for-bit identical. To ship gameplay or a scripted campaign alongside client-only visuals or animated glTF models from one source directory, keep the campaign manifest, scenarios, locales, art and audio cues in the shared base outside `<dir>/visuals/`, put the client-only visuals under `<dir>/visuals/`, and use [`mod_tool pack --split-cosmetics`](mod-authoring.md#split-cosmetics-for-multiplayer).

**Multiplayer** checks the ordered rule inputs in the room and the resolved rules, setup and map at game start. A shared room also checks the exact shared-eligible ZIPs in order and any generated map, plus the active Lua programs and settings. Client-only cosmetic ZIPs stay local and never appear in the room offer; if all enabled mods are client-only cosmetics and no generated layout is selected, hosting opens an ordinary unshared room with no offer. Everyone loads the same shared packaged art, while each peer can layer their own local client-only cosmetic sidecars on top. In an unshared room, players provide compatible local rules and installed maps. Local artwork can differ and Lua seats use the bundled strategy. Gameplay scripts stay off in unshared rooms, Deathmatch and the viewer. For saves and replays, keep the exact game, rules, map and Lua sources used for that match.

**Desktop startup** requires `--game --game-dir DIR` with one `--mod FILE.zip` per archive or `--mod-dir DIR` per unpacked mod folder (repeatable and mixable in load order). Unpacked folders pack in memory and expose one-click **Reload** in the Mod Manager on desktop. An unreadable, malformed, duplicate or over-budget input stops startup and identifies the argument by its position. If the inputs are valid but the combination cannot be played, the manager opens with the proposed order. Edit it or cancel to use the base game. Pick your map in Skirmish. Combining `--mod`/`--mod-dir` with `--map`, the viewer, benchmarks, `--check-rules`, `--export-rules` or standalone `--rules` or `--lua-ai` is unsupported. Combining `--lua-map` with `--mod`/`--mod-dir` is **allowed only when every loaded package is a client-only cosmetic package** (with no gameplay rules, match options, AI, maps, generators or scripts), which lets local Lua map scripts preview and play directly with custom tilesets and VFX. Start without standalone rules or scripts to use **Mods**. On Linux the chooser uses the desktop file portal.

### Custom VFX (`vfx.json`)

Reference a strict UTF-8 JSON file (`schema: 1`, max 256 KiB, no duplicate keys or unknown fields, at least one non-empty section) via `"vfx": "vfx.json"` in a client-only cosmetic `mod.json`. Image paths accept `.png`, `.webp`, `.jpg` or `.jpeg` up to `2048 × 2048` physical pixels (`4 MiB` at `scale: 1`, `8 MiB` at `scale: 2..=4`). Pre-decode pixel budgets cap VFX images at **4M pixels (16 MiB RGBA) active** across enabled mods and **16M pixels (64 MiB RGBA) in the local library**.

* **`particles`** (map of slug IDs, max 64 per mod and combined): `lifetime_ms` (`[min, max]` in `50..=10000`, required), `count` (`1..=64`, default `8`), `speed` (`[min, max]` in `0.0..=500.0` leptons/s, default `[20.0, 60.0]`), `spread_deg` (`0.0..=360.0`, default `360.0`), `gravity` (`-500.0..=500.0` leptons/s² along −Z, default `0.0`), `drag` (`0.0..=10.0` 1/s, default `0.0`), `z_offset` (`-512..=512` leptons, default `0`), `size` (`1..=6` logical px, default `2`), `color_start` (RGBA, default `[255,255,255,255]`), `color_end` (RGBA, default `[255,255,255,0]`), `blend` (`"alpha"` or `"additive"`, default `"alpha"`), `trail_interval_ms` (`32..=2000`, default `100`), and optional `sprite` (`{ file, columns: 1..=16, rows: 1..=16 (<= 64 cells), scale: 1..=4 (default 1), fps: 1.0..=60.0 (default 15.0), loop_frames: bool (default false), offset: [-512..=512; 2] (default [0,0]) }`; logical cell size `1..=512`).
* **`beams`** (map of slug IDs, max 32): `duration_ms` (`50..=3000`, required), `color` (RGBA with `alpha > 0`, required), `width` (`1..=5` logical px, default `2`), optional `core_color` (RGBA), `blend` (`"additive"`, `"alpha"` or `"opaque"`, default `"additive"`), `arc_segments` (`1..=16`, default `1`), `arc_jitter` (`0..=24`, default `0`; must be `0` when `arc_segments == 1`), `fade` (default `true` for `"additive"`/`"alpha"`, `false` for `"opaque"`). `"opaque"` beams require `fade: false` and `alpha == 255` on both `color` and `core_color`.
* **`decals`** (map of slug IDs, max 32): `file`, `columns` (`1..=16`), `rows` (`1..=16`, `columns * rows <= 64`), `lifetime_ms` (`0` or `250..=600000`), `scale` (`1..=4`, default `1`), `offset` (`[-512..=512; 2]`, default `[0,0]`), `frame_select` (`"random"` or `"sequence"`, default `"random"`), `fps` (`1.0..=30.0`, default `10.0`), `end_mode` (`"hold"` or `"loop"`, default `"hold"`), `fade_ms` (`0` when `lifetime_ms == 0`, else `0..=lifetime_ms`, default `0`), `blend` (`"alpha"` or `"additive"`, default `"alpha"`).
* **`statuses`** (map of slug IDs, max 32): visual unit/building styles requiring at least one of `tint`, `translucency` (`1..=3`), or `overlay` (`{ file, columns: 1..=16, rows: 1..=16 (<= 64 cells), scale: 1..=4, offset: [-512..=512; 2], fps: 1.0..=30.0 (default 10.0) }`), plus optional `priority` (`-1000..=1000`, default `0`). `tint` takes `{ mode: "mix"|"additive"|"multiply"|"desaturate"|"rim"|"scanline", color: [r,g,b], intensity: 0.05..=1.0, pulse_min?: 0.0..=intensity, pulse_hz?: 0.0..=8.0 (default 0.0) }`. When multiple statuses are active, highest `priority` wins (ties break by lexical key). Use `overlay` for a status badge. It appears only on an eligible, drawn unit or building and keeps its colors even where the badge extends into shroud. Use `tint` for effects that follow the body's lighting.
* **`tag_rules`** (array, max 64): `{ "tag": "<status_slug>", "when": { ... } }` combining all specified conditions by logical AND (at least one required): `unit_types` (`1..=16` unit/building IDs), `state` (built-in sim state: `"mind_controlled"`, `"phased"`, `"being_erased"`, `"deactivated"`, `"being_drained"`, `"smoking"`, `"shielded"`, `"iron_curtain"`, `"force_shield"`, `"cloaked"`, `"slowed"`, `"buffed"`, `"berserk"`, `"veteran"`, `"elite"`, `"damaged"`), `health_below_pct` (`1..=99`), `speed_below_pct` (`1..=199`), `speed_above_pct` (`101..=500`), `firepower_above_pct` (`101..=500`), `armour_above_pct` (`101..=500`).
* **`hooks`** (array, max 128, unique `(on, target)` per manifest; each hook must specify at least one action):

| `on` | `target` | Allowed actions & fields | Forbidden fields |
| --- | --- | --- | --- |
| `destroyed` | Optional unit/building ID (omit = default vehicle; exact > wildcard) | `particles` (`0..=4`), `decals` (`0..=2`) | `beams`, `anchor`, `apply_status`, `health_below_pct`, `delay_ms` |
| `anim` | Required animation name | `particles` (`0..=4`), `decals` (`0..=2`), `delay_ms` (`0..=10000`, default `0`) | `beams`, `anchor`, `apply_status`, `health_below_pct` |
| `weapon` | Required weapon ID | `particles` (`0..=4`), `beams` (`0..=2`), `decals` (`0..=2`), `anchor` (`"muzzle"`\|`"target"`, default `"muzzle"`), `apply_status` | `health_below_pct`, `delay_ms` |
| `warhead` | Required warhead ID | `particles` (`0..=4`), `decals` (`0..=2`), `apply_status` | `beams`, `anchor`, `health_below_pct`, `delay_ms` |
| `detonation` | **Forbidden** (anonymous detonations) | `particles` (`0..=4`), `decals` (`0..=2`) | `target`, `beams`, `anchor`, `apply_status`, `health_below_pct`, `delay_ms` |
| `move_trail` | Optional unit ID (exact > wildcard) | `particles` (**1..=4**) | `beams`, `decals`, `anchor`, `apply_status`, `health_below_pct`, `delay_ms` |
| `damaged_trail` | Optional unit/building ID (exact > wildcard) | `particles` (**1..=4**), `health_below_pct` (`1..=99`, default `50`) | `beams`, `decals`, `anchor`, `apply_status`, `delay_ms` |

Set `lifetime_ms` to `0` to disable decal expiry by age. Losing sight of the anchor or permission to see it permanently removes the decal, even for a fixed ground mark. Ring-buffer eviction and presentation resets also remove decals. Moving the camera away keeps them.

`move_trail` counts time only while a visible unit moves horizontally between consecutive ticks, including hover and jumpjet movement. Stopping, losing sight or moving more than 512 leptons in one tick resets the interval. The first sighting after a gap establishes a new starting position. `damaged_trail` can emit even while stationary.

`apply_status` takes `{ "tag": "<status_slug>", "target": "victim" | "attacker" | "self", "duration_ms": 100..=60000 }` and applies only to living units the viewer is authorized to see. Each unit can have up to eight timed tags at once.

- On a `weapon` hook, `victim` selects the targeted unit. A shot at a cell has no victim. Both `self` and `attacker` select the firer, even for a shot at a cell.
- On a `warhead` hook, `self` and `victim` select the unit hit. Use `attacker` to tag the source of the hit when known. A killed unit cannot receive a tag.

**`VfxQuality` runtime budgets** (`vfx_quality=high|medium|low` in settings; default `high` on desktop, `medium` on wasm32):

| Tier | Particles | Beams | Decals | Spawns/tick | Spot budget (acc / test) | Sprite draws | Sampled / screen px | Delayed | Trails | Tags | Count scale |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `high` | 1,024 | 128 | 256 | 128 | 8,192 / 16,384 | 128 | 2M / 4M | 256 | 512 | 512 | 1.0 |
| `medium` | 512 | 64 | 128 | 64 | 4,096 / 8,192 | 64 | 1M / 2M | 128 | 256 | 384 | 0.75 |
| `low` | 128 | 24 | 48 | 24 | 1,536 / 3,072 | 24 | 384K / 1M | 64 | 128 | 256 | 0.5 |

### Custom terrain tilesets & biomes (`tilesets.json`)

Reference a strict UTF-8 JSON file (`schema: 1`, max 256 KiB, no duplicate keys or unknown fields) via `"tilesets": "tilesets.json"` in a client-only cosmetic `mod.json`. Image paths accept `.png`, `.webp`, `.jpg` or `.jpeg` up to `2048 × 2048` physical pixels (`4 MiB` at `scale: 1`, `8 MiB` at `scale: 2..=4`). Pre-decode pixel budgets cap tileset textures at **8M pixels (32 MiB RGBA) active** across enabled mods and **32M pixels (128 MiB RGBA) in the local library**.

* **`biomes`** (array of `1..=16` biomes, unique slug IDs):
  * `id` (lowercase slug, 1–48 chars) and `name` (display label, 1–24 chars).
  * Optional `base_theater` and `auto_apply_theaters` (theater IDs: `temperate`, `snow`, `urban`, `desert`, `newurban`, `lunar`).
  * Optional `terrain` map keyed by role: `clear`, `rough`, `sand`, `green`, `road`, `water`, `shore`, `cliff`, `ramp`, `bridge`. Each layer specifies `file`, `mode` (`"seamless"` with `tile_cells: 1..=4`, default `1`, forbidding `columns`/`rows`; or `"sheet"` with required `columns`/`rows: 1..=16`, `columns * rows <= 64`, forbidding `tile_cells`), optional `scale` (`1..=4`, default `1`), `emissive` (`0.0..=1.0`, default `0.0`), `shore_blend` (`0.0..=1.0`, default `0.5`), and `face_shade` (`0.2..=1.0`, default `0.7`).
  * Optional `props` object with `default_tree`, `default_prop`, and `by_id` (up to 64 terrain-object type IDs). Each prop spec takes `{ file, scale: 1..=4 (default 1), columns: 1..=16 (default 1), rows: 1..=16 (default 1, <= 64 cells), offset: [-512..=512; 2] (default [0,0]), shadow: bool (default true) }`, with cell size `<= 512 × 512` physical / `<= 256 × 256` logical pixels.
  * Optional `ambiance` object: `ambient_tint` (`[f32; 3]` in `0.2..=2.0`, default `[1,1,1]`), `ambient_level` (`0.2..=2.0`, default `1.0`), `ground_tint` (`[f32; 3]` in `0.2..=2.0`, default `[1,1,1]`), `fog_color` (`[u8; 3]`, default `[0,0,0]`), `fog_strength` (`0.0..=0.8`, default `0.0`), `palette_saturation` (`0.0..=2.0`, default `1.0`), and `minimap_colors` (map of terrain role to `[r,g,b]`).
* **`map_bindings`** (optional map, max 128 entries): case-insensitive `map_label` or `map_id` (`map-<16 hex>`) mapped to a biome `id` declared in the same manifest.
* **`generator_bindings`** (optional map, max 64 entries): case-insensitive generator design name (matches `<name>` and `Mod <name>`) mapped to a biome `id` declared in the same manifest.

**Deterministic 5-step biome precedence** (zero effect on `.map` bytes, `map_id`, or simulation hashes):
1. Explicit `selected_biome` (generator UI manual selection > standalone Lua `map.biome(slug)` > `tilesets.json` `generator_bindings[design_name]`). If no active tileset provides the slug, the match uses the stock theater and names the missing biome at startup. If the game font is unavailable, the warning appears when you return to the menu.
2. `map_bindings` exact match on normalized `map_label` (skipped for fingerprint-only replays or ambiguous installed/packaged label collisions).
3. `map_bindings` exact match on `map_id` content hash (skipped on ambiguous installed/packaged label collisions).
4. `auto_apply_theaters` scanning deduplicated biome load order (last matching active biome wins).
5. Stock theater.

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
* Exports alone have no effect. Imported templates apply in list order immediately before the consumer's own rules. Imported PNG grids use the normal effect limits and `on` and `target` fields at the consumer's position. Bind each trigger once per consumer, including local effects. Later mods can override it. In matches, local cosmetics can override a shared binding if they fit within the remaining effect budget. Each binding uses a slot even when several triggers share one sheet.
* Declaring local or imported Lua modules reserves `require` in all Lua files in that package. Use only a direct call with one plain single- or double-quoted name in parentheses. Dynamic names, escapes in names, shadowing, private cross-package access and cycles fail validation, even in unused code. Avoid identifiers beginning with `__glasnost_` in linked code. Standalone Lua files have no loader.
* The first call runs the module in the entry's VM and caches its first return value, including `false` or `nil`. Aliases of the same module share the same object. Each AI decision, gameplay batch or generator run starts fresh. Store persistent script state in permitted `memory` values. Modules share the caller's capabilities, fuel, heap and request limits.
* Each UTF-8 source can use 64 KiB and up to 1,024 import sites. An entry including its reachable code can use 32 distinct modules, 256 KiB of authored source and 320 KiB after linking. The whole linked program, including generated helpers, gets 16,384 instructions, 128 functions and a conservative limit of 2,048 identifier and quoted-string occurrences to bound constants. Authored nesting stays at 32 levels.
* Module sources, including unused ones, can total 512 KiB per ZIP, 2 MiB enabled and 8 MiB installed. Linked compiler input counts repeated code once **per entry**, including overridden entries. The limit is 4 MiB per ZIP and per enabled set, with up to 16 MiB of locally linked input across installed ZIPs. Exported templates and sheets count against rules and image budgets even when unused. Each application also counts against the relevant rules or effect limits.

## Scripted campaigns (`campaign`)

Add an optional strict `"campaign"` object to `mod.json` (schema 1) to ship a standalone or multi-mission solo and/or co-op campaign in a shared-eligible mod ZIP. A campaign ZIP **requires** explicit `id` and `version` fields, must have a unique owner `id` among all enabled shared-eligible packages, and declares **one campaign per ZIP** (multiple campaign ZIPs can be enabled together in load order).

* **Mutually exclusive script selection (`scripts[].mission`):** Every campaign ZIP must declare **exactly one** entry in `scripts` with `"mission": true`, shared across all of that ZIP's missions. It requires `"api_version": 2`, `"hud": true`, and the `"start"` event (and may add other v2 events, `every`, `units`, `buildings`, `houses`, and `override_victory`). `"mission": true` is rejected outside campaign ZIPs. All declared scripts—including dormant mission controllers—count toward the combined 4-script limit (`MAX_SCRIPTS`), linked script budgets, `#636` module validation and room consent counts. At launch time, selections are strictly mutually exclusive:
  * **Ordinary skirmishes, Watch and non-campaign rooms** execute only the ordered regular (`mission: false`) scripts, skipping every campaign controller.
  * **Campaign missions** execute strictly the selected campaign ZIP's mission-bound controller—no ordinary gameplay scripts and no other campaign controllers run. Companion scripts cannot supply mission behavior implicitly. Named AIs (`ais`), shared rules, assets, `#636` module dependencies and canonical `#629` mod options remain usable in campaigns.
* **Missions and prerequisites:** `missions` declares **1–16** ordered missions (`mode`: `"solo"` or `"coop"`). Each mission has an `id` (`[a-z][a-z0-9_-]{0,23}`), exact same-ZIP `map` (`maps[].name`, resolved directly from the owning ZIP—never merged maps or installed maps), `scenario` JSON file, `title` and `intel` locale keys, **1–8** public `objectives` (`[{id, text}]`, never `"mission_comms"`), **0–16** `transmissions` (`[{id, text, cue?}]`; transmission IDs may reuse an objective ID), optional `art`/`cue`, optional `win_text`/`loss_text`/`win_cue`/`loss_cue`, and optional `requires` (array of unique strictly earlier mission IDs; omitting `requires` defaults to the previous mission except for the first, while `[]` starts an independent branch).
* **Locales (`locales` + `default_locale`):** Declare **1–8** locale tables keyed by unique lowercase tags (`[a-z]{2,3}(-[a-z0-9]{2,8})?`), including the required `default_locale`. Each locale JSON is a strict flat key→string object (`<= 64 KiB`, `<= 512` entries, no duplicates, no extra keys absent from the default locale). All strings must be trimmed, nonblank printable ASCII (use ASCII transliteration for non-ASCII languages). Missing keys in non-default locales fall back to `default_locale`. Length caps enforced across every locale: **64** for titles, **48** for objective labels, **1,024** for intel and win/loss text, and **192** for transmissions. Players choose a campaign's language locally at the list or briefing (including co-op guests); language never enters simulation hashes.
* **Briefing/result art PNGs (`art`):** Up to **8** single-frame PNGs per campaign ZIP, each **<= 2 MiB** and **<= 1024 × 768** pixels, capped at **2M decoded pixels per ZIP**, **4M active** across enabled mods, and **8M installed** in the local library.
* **Audio cues (`cues`):** Up to **16** unique WAV files per campaign ZIP on `"voice"` or `"music"` bus. Each WAV must be playable bounded PCM with **<= 8 MiB** raw bytes, positive duration **<= 120 seconds**, and **<= 16 MiB** decoded 16-bit PCM. Raw WAV bytes share the **32 MiB active / 128 MiB installed** mod audio budget and are streamed lazily rather than decoded at import.
* **Campaign text budget:** Combined locale and scenario JSON bytes are capped at **512 KiB per ZIP**, **2 MiB active**, and **8 MiB installed**.
* **Scenario JSON (`missions[].scenario`, `<= 64 KiB`):** Strict JSON object with `houses`, `forces`, `waypoints`, and `zones` (no unknown fields, nulls, floats, or exponents):
  * `houses` (`2..=8`, `<=` map starts): humans first in author order (1 for `"solo"`, `>= 2` for `"coop"`, all on the same team `1..=4`), followed by one or more AI opponents on other teams. Each entry specifies `id`, `role` (`"human"`|` "ai"`), exact non-passive offered `country`, `team`, unique zero-based `start`, exact `credits` (`0..=1,000,000,000`), and optional `ai` (named mod AI for AI houses only; omit for built-in default AI).
  * `forces` (`1..=128`): ordered `{kind: "unit"|"building", type, owner: "<house_id>"|"neutral", x, y, facing?}` (`facing` `0..=255`, mobile units only; at least one force per declared player house; buildings are placed instantaneously; overlapping or blocked placements fail). Mission maps must omit `[Structures]`, `[Units]` and `[Infantry]` sections. Without `override_victory`, every player house must pass `victory::passes` after placement.
  * `waypoints` (`0..=32`): `{id, x, y}` on usable map cells.
  * `zones` (`0..=16`): `{id, x1, y1, x2, y2}` inclusive ordered rectangles (`<= 2,048` cells, every cell usable).
* **Checking campaigns with `mod_tool`:** `mod_tool check` validates every declared mission first (using the full authored roster, fixed AI and sole mission controller, without CLI country overrides) before ordinary skirmish samples. Use `mod_tool check --missions-only` (or `mod_tool explain --missions-only`) to isolate mission checks and skip ordinary skirmish sampling. In a default combined check, ordinary skirmish refusals caused solely by empty skirmish starters on a mission map or by custom `#632` `mod_actions` handled only by a campaign controller are reported as non-fatal `warnings` without invalidating the campaign.

## Package limits

* **Local library vs active match:** Keep up to **32 installed mods** (disabled entries count), **256 MiB** combined compressed and expanded data, **2,048** archive entries, and up to **16 load-order profiles** in the local library (plus up to 64M effect pixels and 128 MiB audio). Active enabled mods and multiplayer shares stay within **8 enabled mods**, **64 MiB** compressed and expanded, **512** archive entries, 16M effect pixels and 32 MiB audio. Use Store or Deflate compression. Each file is limited to 16 MiB and `mod.json` to 64 KiB. Encryption and links are unsupported.
* Paths are relative to the ZIP root, ASCII case-insensitive, up to 192 bytes and eight components separated by `/`. Each component is 1–128 characters with letters, digits, spaces, hyphens, underscores and dots. No leading or trailing spaces or dots. Avoid hidden system files. Duplicate paths, case collisions, file/folder conflicts and repeated declarations of the same input fail the load. Safe extra files such as a README count toward limits. They never enter game data lookup.
* Use 1–32 ASCII characters for the mod name and 1–24 for each map, design, named AI or profile title. Letters, digits, spaces and `_ - . ' ( )` are accepted. Trim the ends. Titles must be unique within each list, ignoring case. Optional `id`, `requires`, `conflicts` and `load_after` slugs are 1–48 lowercase chars (`[a-z0-9._-]`), up to 8 entries per relation list. Optional `version` (1–32 chars), `author` (1–48 chars) and `description` (1–160 chars) are single-line printable ASCII.
* Active rules use at most 32 `.jsonc` files totaling 16 MiB (with the same combined limits on rules values and aliases).
* Each ZIP can declare one legacy `.lua` `ai` and/or named `ais`. Enabled mods together allow up to **16 named `ais`**, **4 `.lua` gameplay scripts**, **16 `.lua` generators** and **16 `.map` layouts** (count even maps, designs and AIs replaced by later entries). Each script is UTF-8 and at most 64 KiB. Up to **32 combined `effects`** (including legacy `vehicle_destroyed`) are allowed across enabled mods.
* `strings`: max 256 KiB UTF-8 JSON per mod, 2,048 entries per mod / 4,096 combined (keys 1–96 ASCII bytes, values 1–256 UTF-8 bytes).
* `audio`: max 128 KiB UTF-8 JSON per mod, 8 MiB per WAV/AUD file, 16 MiB decoded 16-bit PCM per clip, 128 `sounds` / 256 combined (1–8 files each), 64 `speech` / 128 combined, 16 `music` / 32 combined.
* `vfx`: max 256 KiB UTF-8 JSON per mod, 64 particles, 32 beams, 32 decals, 32 statuses, 64 `tag_rules`, 128 `hooks` (per mod and combined); pre-decode pixel cap of **4M pixels (16 MiB RGBA) active** / **16M pixels (64 MiB RGBA) local library**.
* `tilesets`: max 256 KiB UTF-8 JSON per mod, 16 biomes (per mod and combined), 64 `props.by_id` per biome, 128 `map_bindings`, 64 `generator_bindings`; pre-decode pixel cap of **8M pixels (32 MiB RGBA) active** / **32M pixels (128 MiB RGBA) local library**.
* `campaign`: 1–16 missions per ZIP, 1–8 locales (`<= 64 KiB`, `<= 512` entries each), 1–8 objectives and 0–16 transmissions per mission, `<= 8` single-frame PNGs (`<= 2 MiB`, `<= 1024×768`, **2M px/ZIP, 4M active, 8M installed**), `<= 16` WAV cues (`<= 8 MiB` raw, `<= 120s`, `<= 16 MiB` decoded PCM, sharing **32 MiB active / 128 MiB installed** audio budget), scenarios `<= 64 KiB` (`1..=128` forces, `<= 32` waypoints, `<= 16` zones of `<= 2,048` cells), combined campaign text **512 KiB/ZIP, 2 MiB active, 8 MiB installed**.
* The [rules limits](rules-files.md) and [art limits](../art-packs.md) still apply. Each art manifest allows 1–256 entries and 128 KiB. Recognized art files count toward the 32 MiB input budget with a maximum of 8 MiB each.

### Extra skirmish maps

The [map writer](../../crates/mapgen/src/writer.rs) and Breakwater show the accepted layout. Make a generator if you want to draw terrain in Lua. To ship one particular result, put the writer’s bytes in the ZIP and declare it under `maps`. Use the same game and terrain tiles as your players. Map triggers, map scripts and embedded rules are outside this format; for scripted objectives and preplaced mission forces, use a [`campaign`](#scripted-campaigns-campaign) manifest and scenario JSON (mission maps must omit `[Structures]`, `[Units]` and `[Infantry]`).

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
