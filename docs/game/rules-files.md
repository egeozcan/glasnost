# Write your own game rules

A rules file changes the game you load. You can patch your own **Red Alert 2: Yuri’s Revenge** installation or the [Free Pack](../free-pack.md), combine several changes, or supply a complete replacement. Your archives and original INI files stay untouched.

## Try a change

To share one or several files for desktop and web, list them in order in a [mod package](mod-packages.md). Choose **Mods → Add ZIP** for each archive, set the order and choose **Apply**. Rule files run in [ZIP order, then manifest order](mod-packages.md#combine-mods). For a ZIP selection, [`mod_tool explain`](mod-authoring.md#explain-a-rules-field) shows the winning value and the layers that set it on each sampled map. The standalone tools below work with the individual JSONC files.

[setup.jsonc](../../data/synthetic/user-rules/setup.jsonc) works with either game folder. It sets the default credits to 13,500 and starts with **Crates** unchecked. Both are still choices on the skirmish screen.

From the repository root, [build the desktop game](../../README.md#play-on-your-desktop). Replace `GAME_FOLDER` with your installation folder.

```sh
target/release/glasnost --game --game-dir "GAME_FOLDER" --rules data/synthetic/user-rules/setup.jsonc
```

The menu says **custom rules**. Open **Skirmish** to see the defaults. Restart to pick up saved edits. Omit `--rules` to go back to normal.

You can also [generate a local skirmish map](../dev/lua-mapgen.md). The generator uses the mounted game folder for the preview. The selected rules apply when you play the accepted map. The desktop check and export commands use installed maps only.

**In a browser**, add `?rules=pick` to the hosted play page, or use `?mode=game&rules=pick` on a local web build. Choose one JSONC file and press **Use rules**. On the hosted page, check **Use my own game folder** first to skip the Free Pack, then choose **Game folder** from the game menu. The browser reads the file locally for this session. **Continue without rules** or Escape skips the file. Reload to try another file.

## Start with your own installation

Glasnost reads `rulesmd.ini` through its usual archive lookup. It converts the gameplay fields it supports, including the applicable language, mode and map overrides (S-0005, S-0006). Your file edits those converted values. You do not need to extract the INIs, enable loose files or edit an archive.

1. Export an editable snapshot for a skirmish. Use a new filename in a private folder. The repository ignores `local-data/`.

   ```sh
   mkdir -p local-data
   target/release/glasnost --game --game-dir "GAME_FOLDER" --export-rules local-data/mine.jsonc
   ```

2. Find an ID under `sim.vehicles`, `sim.infantry` or `sim.buildings`. Follow its `primary` to `sim.weapons` and then follow `projectile` and `warhead` to their tables. Keep the exact spelling, case and spaces, even at the start of an ID. A name in a menu may be a translated label.
3. For a full replacement, edit the snapshot. For a few changes, put just those fields in a separate `patch` file, as below. Check the result without opening a window.

   ```sh
   target/release/glasnost --game --game-dir "GAME_FOLDER" --rules local-data/mine.jsonc --check-rules
   ```

4. Run the same command without `--check-rules` to play.

Both desktop tools prepare the menu and start a default two-player skirmish in memory. They use the first offered map, or the first map whose name contains `--map "NAME"`, ignoring case. A successful check prints the map number and simulation hash. A failure exits with an error. The tools do not open a window or connect to a relay, so `--backend`, `--relay`, `--relay-only` and `--ice` have no effect. The check tests setup and loading. Play a match to check that the design works, including starting forces, movement and production.

For lobby speed and credit increments, an export records the values the game actually uses. For example, an imported credit increment of zero becomes one. An unrelated patch leaves an unusual imported default or range alone.

An export includes the chosen map’s **gameplay overrides** and the default play fixes. It does not contain the map itself, art, install paths or import history. You can also use `--rules` with `--export-rules` to combine several files into one replacement for the browser. The game verifies that the export reloads on the same map before writing it. The destination must be new. For a filename that starts with a dash, include its folder (for example, `./-trial.jsonc`).

**Keep exports private.** They can contain rules from your installed game. Keep them out of source control, bug reports and shared examples.

If you’re building from source, you can also run the opt-in installation test. It finds a vehicle with a named primary weapon, edits and copies it, then loads the exported rules and patch in a skirmish. It keeps the snapshot in memory.

```sh
GLASNOST_GAME_DIR="GAME_FOLDER" cargo test -p glasnost-app --test user_rules_lane installed_rules_export_reload_and_patch -- --ignored
```

## Patch, disable and extend

This example uses **Free Pack** IDs. For an installed game substitute IDs from your own export.

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "infantry": {
      "MEWARD": { "cost": 155 },
      "MEARC": { "primary": null }
    },
    "vehicles": {
      "LANTERN": { "$copy": "MESKIFF", "primary": "Amber", "cost": 820 }
    },
    "weapons": {
      "Amber": { "$copy": "SkiffBolt", "damage": 72 }
    }
  }
}
```

- **Change a value.** The first infantry type costs 155. Other fields, including its weapon, are inherited.
- **Remove a capability.** The second infantry type has just one weapon. Removing `primary` disarms it. To restore it, set `"primary": "ArcTube"` in a later patch. For a boolean capability use `false`, for example `"crusher": false` on a vehicle. Removing the field with `null` would restore its absent-field behavior, which can be enabled by default.
- **Add a variant.** `LANTERN` copies the existing vehicle’s movement, art, owners and prerequisites, then takes a new price and a new weapon. The original keeps its weapon. A later patch can edit `LANTERN` or `Amber` by name.

Try the [working patch](../../data/synthetic/user-rules/free-pack.jsonc) together with the setup change, in order.

```sh
target/release/glasnost --game --game-dir free-pack --rules data/synthetic/user-rules/setup.jsonc --rules data/synthetic/user-rules/free-pack.jsonc
```

**Weapon slots matter** (S-0308). Look for `secondary`, `elite_primary`, `elite_secondary`, `occupy_weapon` and `elite_occupy_weapon` as well. If a record has `combat.weapon_slots` or `combat.elite_weapon_slots`, edit the entire numbered array. Each array can have up to 18 slots. Use `""` for an unused slot, preserving its position. An empty array clears those numbered slots. Removing the array with `null` lets named slots apply again. A separate elite or garrison attack can still work.

To keep a type out of normal production and starting pools while preserving its registry position, set `"tech_level": -1` and `"allowed_to_start_in_multiplayer": false` on a mobile unit. Map placements, base units, scripts and other grant mechanisms are separate.

## Skirmish upgrades

The optional `sim.general.upgrades` object enables a match-long XP balance and an **Upgrades** panel for each player in a standard skirmish. The [Field Command patch](../../crates/app/examples/field_command/content/upgrades.jsonc) is a complete example. Use a build with upgrade support. Omit the field for ordinary play or set it to `null` in a later patch to remove it.

| Field | Accepted values |
| --- | --- |
| `xp_per_kill` | 1–999 XP for each credited enemy unit kill |
| `tanks` | Up to 64 distinct vehicle IDs from the final registry with `drive` or `hover` locomotion. A tank effect requires at least one ID. |
| `offers` | One to three offers in display and computer purchase order. Each effect may appear once. |
| `offers[].effect` | `tank_speed`, `infantry_discount` or `tank_discount` |
| `offers[].cost` | 1–999 XP |
| `offers[].percent` | 1–50, a positive whole percentage. The effect sets the direction. |

The simulation credits kills and applies purchases through the normal order system. [Controls, rounding and production queues](../../crates/app/examples/field_command/#earn-and-spend-xp) work the same way for custom offers.

For branching upgrades, additional currencies and targeted abilities, see [`sim.general.mod_actions`](mod-actions.md). You can combine the two panels. Both spend the same XP balance and use the same award rate.

Standalone rules can use native effects. For a `"custom"` effect, [package the rules with a Gameplay Lua listener](mod-packages.md) subscribed to `mod_action`. Both `--check-rules` and `--export-rules` reject custom actions because loose files supply no scripts.

## Replace everything

[duel.jsonc](../../data/synthetic/user-rules/duel.jsonc) is a complete example written from scratch. Two countries start with mobile units, no bases and their own weapon. Only the vehicle’s appearance comes from the pack. Try it on a connected land map.

```sh
target/release/glasnost --game --game-dir free-pack --rules data/synthetic/user-rules/duel.jsonc
```

`"mode": "replace"` clears the imported gameplay tables, play fixes and earlier custom layers. The engine supplies its ordinary defaults for absent fields. The game still needs a compatible pack for maps, terrain and media. A replacement keeps its own gameplay rules when you select another map. Map coordinates, preplaced objects, triggers and numeric references such as overlay indices still come from that map. Preserve registry order when those references matter.

Give players distinct colours on the battlefield and radar. The eight lobby slots use positions `1, 5, 10, 14, 6, 12, 8, 7` in the `colours` array, counting from zero (S-0103). Each `hsv` triple uses values from 0 to 255. Missing positions can make both armies appear grey even when the lobby swatches differ. Keep the order from an export or use the Duel example as a starting point.

For a new skirmish, give at least two of the first ten countries `"econ": { "multiplay": true }` (S-0412). Set up country sides, units owned by each country, traversable land and an affordable starting pool. With bases enabled, list a suitable vehicle for each country under `sim.general.base_unit` (S-0009). A lobby choice such as starting credits still takes precedence over its default. Deathmatch also has [its own setup rules](deathmatch.md).

## Format reference

A file is one UTF-8 JSON object. `//` and `/* … */` comments and trailing commas are allowed. Duplicate keys are errors. `schema` must be the integer `1`. `mode` must be `"patch"` or `"replace"`.

| Optional field | What you can edit |
| --- | --- |
| `sim.general` | Global gameplay values, including `economy` and setup defaults |
| `sim.land_types`, `sim.behaviours`, `sim.difficulty` | Named rows of the existing engine tables |
| `sim.countries`, `sim.infantry`, `sim.vehicles`, `sim.aircraft`, `sim.buildings` | Named countries and playable types |
| `sim.weapons`, `sim.projectiles`, `sim.warheads`, `sim.superweapons` | Named combat definitions |
| `sim.terrain_objects`, `sim.overlays`, `sim.tiberiums` | Named terrain and resource definitions |
| `sim.animations`, `sim.particles`, `sim.particle_systems`, `sim.voxel_animations` | Typed fields of simulation effects |
| `globals.quirks` | Gameplay switches, for example `"deadlock_no_yield": false`. Import-only switches `role_one_past_end` and `prism_modifier_reread_scale` are rejected. |
| `sides`, `colours` | Whole arrays in definition order. Each side’s `members` must name countries in the final ruleset. |

For field names, units and defaults see [the resolved schema](../../data/schema/ruleset.schema.json), starting at `SimData`. It describes the fields **after** merging. The player file adds `mode` and the directives below. The engine generates `registries` and `types`. Raw INI keys, import history, scripts and the separate top-level synthetic `objects` and `weapons` collections are outside this format.

The [switch definitions](../../crates/deterministic/rules/src/quirks.rs) explain which behaviors the engine implements. Five compatibility switches currently have no gameplay effect. These are `one_sided_building_distance`, `first_comment_only`, `two_sound_cues`, `passability_laser_fence_lost` and `observer_position_handoff`. Leave them out to avoid changing the rules hash unnecessarily.

- Use integers for integer values, such as a weapon’s `damage` or `rof` in ticks. Write decimal fields as strings such as `"6.5"` for range in cells and `"85%"` for a land speed. A warhead’s `verses` uses plain decimal strings without percent signs. No floating-point JSON numbers.
- Optional `ai_role` hints override heuristic AI classification on modded unit and building types: `"mcv"`, `"yard"`, `"power"`, `"refinery"`, `"barracks"`, `"factory"`, `"harvester"`, `"army"` or `"other"` (opt-out). Roles are kind-validated: buildings accept `"yard"`, `"power"`, `"refinery"`, `"barracks"`, `"factory"` or `"other"`; units (`sim.infantry`, `sim.vehicles`, `sim.aircraft`) accept `"mcv"`, `"harvester"`, `"army"` or `"other"`.
- Animation keys are case-sensitive. Use the [infantry sequence names](../../crates/convert/src/sim.rs) from the first column of `SEQUENCE_KINDS`, such as `walk`. For `econ.slot_names`, use `PreProductionAnim`, `ProductionAnim`, `SpecialAnim`, `SpecialAnimTwo` or `SpecialAnimThree`.
- Each weapon position list (`combat.weapon_flh` and `combat.elite_weapon_flh`) takes up to 18 coordinate triples, one per slot. Warhead `verses` takes up to 11 multipliers in armour class order (S-0313, S-0305).
- Map cells can use overlay indices 0–254. Index 255 means an empty cell (S-0009). New overlays must fit this range. A replacement can keep a longer imported list if it preserves the names at the extra positions. The Free Pack uses 244 positions, leaving room for 11 additions.
- Under `sim.tiberiums`, changing a resource’s `image` updates the overlay indices used to draw the resource and spread it to new cells (S-0112, S-0401). Image 2 preserves the earlier slope count. Setting `image` to `null` clears the run too. An explicit `image_run` in the same file takes priority. Its three integers give the first overlay index, the number of flat sprites (12) and the number of sloped sprites (0 or 8). Keep all positions within 0–254. To edit an exported image number, remove that array so the engine calculates the run.
- Apply patches in argument order, after the converted game and the lobby’s optional play fixes. Objects merge recursively. Later scalar values and complete arrays win. In a replacement array, omit unwanted fields from each object. Outside arrays, `null` removes an existing field. To avoid misspelled deletions, removing a missing field is an error. Disabling a single field keeps the registered type and its index. Deleting a complete registered type in a patch is rejected.
- In a patch, an ID alone edits an existing record. Use `"$new": true` to declare a fresh one, or `"$copy": "ID"` to copy an existing record of the same kind from the **previous** layer. You can link a new weapon from a unit in the same file. Copying a new definition as a template requires a subsequent file. A copy is independent of later edits to its source.
- In a replacement, every record declares a type, including `{}`. Leave out `$new` and `$copy`. Record order is registration order. Patches append new names in file order. Avoid tools that alphabetize objects.
- Use `"$art": "ID"` on a new definition to select a pack type of the same kind. Infantry, vehicles, aircraft and buildings need matching pack IDs or a valid alias. A copy normally keeps its source’s media. An animation uses the selected pack section for start and stop sounds too. In an optional [art pack](../art-packs.md), model and icon overrides target the new gameplay ID. Sprite overrides use the resolved SHP filename. An art alias alone supplies no gameplay fields and cannot open a path.
- Keep any `"$legacy": "ID"` in an exported replacement. It identifies the original gameplay record behind a copy that still uses an unresolved link. The game checks that exact name, field and position against the import. This marker copies no values. It is independent of `$art` and is only allowed in replacement files.
- Targets must exist both at menu load and on the chosen map. An ID introduced only by a specific map cannot be the target of an ordinary menu patch. An exported replacement includes that map’s definitions. The game checks media against the selected map when you start. If only that map supplies a type, play on that map or use a compatible `$art` alias. Use `--map` when checking the match you plan to play.
- Selected files have a combined limit of 16 MiB, 32 files, 250,000 JSON values and 1,024 copies or aliases. The reader allows 32 levels of nesting. Keys are at most 255 UTF-8 bytes each and 512 bytes together along one path. When you change a credit or unit default or range, the default must fit the nonnegative range. The credit increment is positive and the maximum starting unit count is at most 1,024. For `sim.general.lobby_game_speed` use a speed index from 0 (fastest) to 6 (slowest), per S-0201.

**Troubleshooting.** Check the filename, line and field in the error. Compare the ID with a fresh export from the same folder and map. Unknown fields and invalid numbers fail the load. Some fields represent one imported key twice, such as a building’s `naval` and `combat.naval`. Set both when the validator asks. Files load once at startup. No folder, map or multiplayer peer can select a rules file for you.

**Link checks.** The loader checks the final named and numbered weapon slots, death weapons, projectile and warhead links on weapons, airburst and shrapnel weapons, a superweapon’s `weapon_type`, country owners and starting base vehicles. This includes links inherited by copies. If the importer shortened a type ID without shortening a weapon reference (S-0004), you can keep that reference in its original slot. Check other links, such as a vehicle’s `deploys_into` or a particle’s `warhead`, in play. The engine can treat an unknown name there as absent.

**Multiplayer and saves.** Use the same game data and ordered files on every client. A [shared ZIP](../multiplayer.md#play-with-a-mod) supplies its rule layers to each guest. Standalone files stay local. The lobby compares a fingerprint that ignores local filenames, whitespace and comments, but preserves key order. The match, replay and save use the resolved simulation hash. An exported replacement can play the same while having a different hash because the raw import records are absent. Keep the original file stack for existing saves and replays.
