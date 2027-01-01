# Optional art packs

To share the same art in a ZIP or play it with the hosted Free Pack, put `glasnost-art` beside `mod.json` in a [mod package](game/mod-packages.md). Choose **Mods → Add ZIP → Apply** in the game. Enabled mod art packs **layer per target** in load order, keeping each ZIP’s file namespace isolated while sharing pixel and triangle budgets: later layers override matching targets while earlier non-overlapping targets stay active. Bundle each model and its sidecars in the same ZIP that declares it. Art can target a unit introduced by another mod in the [same list](game/mod-packages.md#combine-mods).

Add a folder named `glasnost-art` beside the game's `.mix` archives. Put a `pack.json` manifest and any replacement files inside it. Use the same game folder on desktop and in the browser. The browser's **Game folder** picker needs the **parent** folder with the archives.

Each player can choose their own art. Replacements stay local and affect drawing only. The game still uses the original rules, object positions, animation timing, orders, save format and multiplayer checks. To turn the pack off, rename or remove `glasnost-art` and reload the game folder. Pick it again in the browser after editing any files.

## Try it with the free pack

Run these commands from the repository root. Choose a new output directory if you already have a folder called `free-pack`. If you already generated the [free pack](free-pack.md), skip the first command.

```sh
cargo run --release -p glasnost-freepack -- free-pack
cargo run -p glasnost-app --example modern_art -- free-pack
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack
```

The [example generator](../crates/app/examples/modern_art/main.rs) creates only `free-pack/glasnost-art` and refuses to replace an existing folder. It draws its own art. No external models or images are needed. Start a skirmish as **Lithe**, **Vesper** or **Umbrel**, the three Verdant Choir countries. Look for the lightning bolt on the Acid Cell icon, the Grafter's hovering beacon and the Beetle's new skimmer body. Order a vehicle to move in a different direction to see it turn. In the web build, select the generated game folder on the main menu. The bundled web pack has no local overrides.

## Write a manifest

A pack can have just one entry. This excerpt uses type IDs and a sprite filename from the free pack. See the [complete example](../crates/app/examples/modern_art/pack.json) for all six formats.

```json
{
  "version": 1,
  "entries": [
    { "model": "VCBEETLE", "file": "foil.glb", "size": 73 },
    { "model": "VCMOTH", "file": "sweep.gltf", "size": 95, "yaw": 0 },
    { "sprite": "VCGRAFT.shp", "file": "beacon.png", "columns": 8, "rows": 9,
      "offset": [0, -13], "team_color": [255, 0, 255] },
    { "icon": "VCGRAFT", "file": "beacon.webp" }
  ]
}
```

Use exactly one target per entry and only the fields listed here. Target and file names are ASCII case-insensitive. The first valid entry for a target wins. A model takes priority over a vehicle's sprite. An icon and a model can name the same type.

| Target | How to identify it | Optional fields |
| --- | --- | --- |
| `model` | Vehicle or aircraft type ID in the rules (or `building` / `infantry` with explicit `kind`) | `kind`, `size`, `yaw`, `scale` (`version: 2`), `turret_file`, `barrel_file`, `turret_offset`, `barrel_offset`, `animations` (`version: 1` or `2`) |
| `sprite` | Resolved SHP filename including its extension, as used by the map renderer | `columns`, `rows`, `first`, `offset`, `team_color`, `scale` (`version: 2`) |
| `icon` | Building, vehicle, infantry or aircraft type ID in the rules | `kind`, `scale` (`version: 2`) |

### Higher-resolution assets (`version: 2`)

Set `"version": 2` in `pack.json` to opt into higher-resolution assets while keeping full compatibility with `version: 1` packs and the original simulation/save/multiplayer behaviour. Each `sprite`, `model`, or `icon` entry accepts an optional `"scale"` integer in `1..=4` (default `1`):

- **`sprite`:** The cell dimensions (`width / columns`, `height / rows`) must be divisible by `scale` and stay within 512 × 512 logical pixels (up to 2048 × 2048 physical pixels). `offset` remains in 1× map pixels.
- **`model`:** Rasterises crisp poses up to `scale` (capped by the active display density) while keeping the exact 1× logical bounds, picking footprint, and upright depth anchor.
- **`icon`:** Fits up to `scale ×` the sidebar card size into dedicated RGBA icon pages (falling back to 1× if page space is exhausted).
- **`version: 2` budgets:** Raises per-image decoding to 16,777,216 pixels, decoded pack images to 67,108,864 pixels, and sprite sheet pixels to 33,554,432 pixels while leaving `version: 1` limits unchanged. Mod `vehicle_destroyed` grids in `mod.json` also accept optional `"scale": 1..=4` with a shared 16,777,216-pixel aggregate cap across loaded HD effects.

If different type lists share an ID, specify the `kind` or the ambiguous entry will be skipped. For example, `{"model":"DUAL","kind":"aircraft","file":"wing.glb"}` leaves the vehicle named DUAL alone. Omitting `kind` on a `model` searches only `vehicle` and `aircraft`; supply explicit `"kind": "building"` or `"kind": "infantry"` to target structures or infantry with custom 3D models. Icons accept `building`, `vehicle`, `infantry` or `aircraft`.

Use the internal IDs from the rules or the asset viewer. Display names can differ. A single SHP can supply more than one type. A theater-specific sprite requires the filename used in that theater, such as `TREE01.TEM` on temperate free-pack maps. The same extension on a terrain tile does not make it a sprite. If the game recognises a sprite but the current map does not load it, the pack skips that mapping silently and saves its budget for other entries.

Keep all files, including sidecars and textures, directly inside `glasnost-art`. Use unique filenames up to 128 characters with ASCII letters, digits, spaces, dots, hyphens and underscores. Avoid leading or trailing spaces or dots. Paths, links on disk, URLs, percent escapes and case collisions are unsupported. The pack cannot look up files from unrelated folders, archives or the network.

## Images

Use still PNG, WebP, JPG or JPEG files. PNG and WebP support alpha. Zero-alpha pixels leave the underlying drawing and depth untouched. Partial alpha blends against the scene. The map uses 16-bit colour. Literal colours on sprites and models respond to brightness and shroud but keep their hue during palette tint effects. Team accents follow the house palette. Sidebar icons keep their own colours and aspect ratio. They fit inside 68 × 52 pixels, or 62 × 50 when the faction frame has smaller slots. Alternate promotion icons, production shading, buttons and click areas still use the game's existing logic.

A single image replaces all visible colour frames of its sprite. To replace just one, give its zero-based `first` frame. For a sheet, `columns` and `rows` default to 1 and must divide the image exactly. Cells run left to right, then top to bottom, starting at `first` (default 0). All cells must fit in the original frame range. The game keeps original frames outside that range, shadows and depth companions. In the example, eight ready frames and 64 walk frames change while the other actions keep their normal artwork.

If a replacement sprite frame exceeds the remaining cache space, the renderer tries lower resolutions down to 1×. If none fits, it draws the original SHP frame at its own offset. A transparent replacement that fits stays transparent. Optional effects can skip a frame when their cache is full.

The cell's centre lands at the original draw point. Use `offset` in map pixels, positive right and down, to adjust it. A matching RGB triplet in `team_color` selects the owner ramp for remappable sprites and keeps the original alpha. Other colours are literal. Supported targets include map colour sprites, building parts and the harvesting animation (`OREGATH.SHP`). Terrain tiles, depth and lighting masks, cursors, status markers, fog and radar data use the original files.

## Models

Export a static, triangulated model with **+Y up and +Z forward**. The centre of its bounding box footprint sits on the unit's ground point. `size` sets the 3D bounding box diagonal in map pixels, default 64, range 4–128. Positive `yaw` rotates clockwise in degrees, from −360 to 360. Use a material named `team` for shaded house colours.

A model replaces the entire body. Without turret/barrel files it turns as one piece through the game's 32 headings and modelled turrets do not aim independently. For articulated vehicles, supply optional `turret_file` and/or `barrel_file` (OBJ, glTF or GLB directly inside `glasnost-art`) with optional `turret_offset` and `barrel_offset` (`[x, y, z]` finite float offsets within `±1000.0`, default `[0, 0, 0]`). Aircraft use their flight heading when flying and draw at the unit's altitude. The renderer uses flat directional lighting, a depth buffer within the model and the usual unit depth test against the map. Shadows follow the ground. It caches the result per entry and heading.

- **[glTF 2.0](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html)** supports binary `.glb`, JSON `.gltf` with local `.bin` files or embedded base64, the selected scene or first scene, node transforms, multiple triangle primitives, float positions, optional unsigned 8/16/32-bit indices, vertex colours, base colour factors and textures on `TEXCOORD_0`. Use PNG or JPEG textures as siblings, data URIs or embedded buffer views. Texture sampling is nearest-neighbour. Export without required extensions, compression, sparse accessors or morph targets. Static entries (without `"animations"`) reject skinning; animated glTF entries (with `"animations"`) support skeletal skinning (`JOINTS_0` + `WEIGHTS_0`, optional `inverseBindMatrices`) and node-transform animation (`STEP`, `LINEAR`, `CUBICSPLINE` on `translation`, `rotation`, `scale`), while rejecting `JOINTS_1`/`WEIGHTS_1` and `"weights"` channels.
- **OBJ** supports positions, texture coordinates, normals in face references, positive and negative indices, triangles and convex polygons. Use a local `.mtl` for named materials with `Kd`, `map_Kd`, `d` or `Tr`. Keep texture filenames literal, without map options. Triangulate concave faces before exporting.
- Physically based material effects and authored normals do not drive the drawing. Masked textures discard cutouts. For partial transparency the nearest surface blends with the map. Multiple translucent surfaces within one model do not accumulate.

### Animated glTF models (`animations`)

Both `version: 1` and `version: 2` manifests accept an optional `"animations"` object on `model` entries to drive skeletal or node-transform glTF 2.0 clips from unit state:

```json
{
  "model": "VCBEETLE",
  "kind": "vehicle",
  "file": "beetle_rig.glb",
  "size": 76,
  "animations": {
    "idle": "IdleLoop",
    "move": { "clip": "WalkCycle", "scale_with_speed": true, "reference_speed": 6.0, "steps": 12 },
    "attack": { "clip": 2, "speed": 1.5, "steps": 8 },
    "deploy": "Unfold",
    "death": "Collapse"
  }
}
```

- **Supported states:** `idle`, `move`, `attack`, `turret_rotate`, `radar_spin`, `deploy`, and `death`.
- **Shorthand vs. object binding:** A state value may be a clip name string or 0-based glTF animation index, or an object `{ "clip": <name|index>, "loop"?: bool, "speed"?: 0.05..=20.0 (default 1.0), "scale_with_speed"?: bool (default true for move, false otherwise), "reference_speed"?: 0.1..=100.0 (leptons/tick, default 6.0), "steps"?: 2..=24 (default 12) }`.
- **Looping rules:** `loop` defaults to `true` for continuous states (`idle`, `move`, `turret_rotate`, `radar_spin`) and `false` for one-shot/transition states (`attack`, `deploy`, `death`). Setting `"loop": true` on `attack`, `deploy` or `death` is rejected.
- **Movement speed scaling:** When `scale_with_speed` is enabled on `move`, clip speed scales by `speed_leptons_per_tick / reference_speed`, clamped to `0.25×..=4.0×`.
- **Missing clip vs. omitted state fallback:**
  - If a state is **explicitly declared** in `"animations"` but its clip does not exist in the glTF (or the entry uses an OBJ model), the loader emits a warning and deterministically falls back to the model's pinned `1×` rest pose (never substituting `idle`): `attack` holds the rest pose for 1 tick, `deploy` retains custom deploy ownership at the rest pose, and `death` spawns a bounded 1-tick rest ghost.
  - If a state is **omitted**, `attack`, `deploy` and `death` keep the standard non-custom path (no attack state, stock deploy animation, no death ghost), while `move`, `turret_rotate` and `radar_spin` fall back to `idle` when resolved, or else the pinned `1×` rest pose.
- **Client-only ZIP requirement:** Inside a [mod package](game/mod-packages.md), `"animations"` is allowed only in a client-only cosmetic ZIP (`"client_only": true` in `mod.json` with no gameplay fields, or placed under `<dir>/visuals/` and packaged with [`mod_tool pack --split-cosmetics`](game/mod-authoring.md#split-cosmetics-for-multiplayer)). Loose `glasnost-art/` folders beside game archives are always local-only and always allow `"animations"`.

## Troubleshooting

For an installed art folder, search for `glasnost-art` in the desktop log or the browser console. The map viewer also lists import warnings. An entry number, target or file and a short reason identify a skipped replacement. The first 24 entry failures are reported individually. A damaged JSON document, unsupported version or oversized manifest disables the optional pack. A missing, ambiguous, unsupported or oversized asset skips its mapping.

If a static model has no visible pixels or exceeds the drawing budget at a heading, the renderer tries the default 1× rest pose. If that also fails, it uses the original drawing. If an animated pose fails to render, the renderer uses the model's pinned rest pose when available and logs the entry, facing and reason once per model. The same rest pose can appear briefly while the renderer waits for the next frame's drawing budget. That temporary delay produces no warning.

For a [mod ZIP](game/mod-packages.md), check the menu when you load it and again after you play. The game checks declarations and primary files on selection. A missing sidecar, bad model or unresolved target can still skip an entry at match load. The first import warning appears on return to the menu. Import warnings stay out of the log. If an icon fails to register or a replacement cannot be drawn during play, the renderer also logs the entry number or icon identifier and a short reason.

| Resource | Limit |
| --- | --- |
| Manifest | 128 KiB and 256 entries |
| Files read | 8 MiB each, 32 MiB total including the manifest |
| Images | 4096 per side; `version: 1`: 4,194,304 pixels each, 16,777,216 decoded pixels overall; `version: 2`: 16,777,216 pixels each, 67,108,864 decoded pixels overall |
| Sprites | 1024 cells per sheet, ±512 pixels per offset; cell size ≤ 512 × 512 logical pixels (up to 2048 × 2048 physical pixels at `scale: 4`); sheet pixels across mappings: 4,194,304 (`version: 1`) / 33,554,432 (`version: 2`) |
| Mixed vehicle sprites | ≤ 512 × 512 logical pixels (up to 2048 × 2048 physical pixels) for the combined body, turret and barrel. Up to 4096 combinations cached across recent redraws: 4,194,304 pixels (`version: 1` / 1×) or 16,777,216 pixels (`version: 2` / HD, stepping down density if remaining budget is smaller) |
| Mod `vehicle_destroyed` | 1–64 frames, ±512 pixels per offset, cell size ≤ 512 × 512 logical pixels (up to 2048 × 2048 physical); `scale: 1`: 4 MiB PNG, 1,048,576 pixels; HD (`scale: 2..=4`): 16 MiB PNG, `min(1,048,576 × scale², 16,777,216)` pixels per sheet, 16,777,216 pixels aggregate across loaded HD effects |
| Sidebar | 128 main icon replacements |
| Geometry | Static models: 65,536 triangles per model, 131,072 across decoded static models. Animated models: **16,384 assembled triangles** (`body + turret + barrel <= 16,384`, so base + shadow stays within a redraw's 65,536-triangle budget). Materials: up to **255 authored glTF materials** (**256 total** including the implicit default) or 255 named OBJ materials per model |
| glTF | 4096 nodes, 64 levels, 256 buffers and 256 images, bounded JSON complexity |
| Animated glTF rigs | 16 skins, 64 joints per skin, 32 animations, 256 channels per animation, 512 keyframes per sampler, 512 rig instances; clip duration ≤ 3,600 s; animated excursion radius ≤ 2.5× rest span; cross-layer pack budgets of **8 MiB** retained rig bytes, **131,072** expanded rig triangles, 65,536 expanded key values, and 2,000,000 sweep triangles |
| Model loading across layers | 64 MiB of primary model files passed to decoders, 131,072 static triangle decodes, 131,072 expanded rig and rest triangles, 65,536 expanded key values and 8,000,000 rig evaluation units. Canonical 1× rest validation shares 64,000,000 work units, with at most 8,000,000 triangle bounding-box samples per pose. |
| Model images | Pinned 1× poses reserve `32 × (size + 2)²` pixels per mapping from 8,388,608 pixels. Transient HD (`scale > 1`) static model poses share a separate 16,777,216-pixel cache. Animated poses share up to **512 cached poses** and **8,000,000 total charged pixels** (≤ 40 MiB retained, 24 MiB scratch cap), budgeted per redraw at 12 work units (desktop) / 6 (wasm32), 65,536 triangles, 16M raster area samples (8M per pose), and 262,144 output pixels. Resolving a fully transparent HD rectangle spends its output pixels and keeps the previous visible image. Each static heading has a work limit of 8M samples (1×) / 12M samples (HD) across triangle bounding boxes. |

The assembled triangle limit applies to every model with an `animations` declaration, including OBJ models that fall back to their rest pose. The cross-layer byte and triangle budgets include those rest meshes and the separate parts of articulated infantry and buildings. A shared OBJ body without separate parts counts once per layer. Each articulated mapping creates its own copies, even when several mappings reference the same files.

A rejected mapping releases its geometry storage. Work already started still counts across all layers, including repeated decoding of a discarded source. Rig decoding charges the planned triangle and key expansion once preflight passes. Within a layer, identical rejected model declarations and failed source decodes reuse the previous error.

Each rig evaluation costs one unit per active node, joint, sampled channel and deformed vertex across all mesh instances. This includes raw and normalized rest evaluations. Each new clip sweep reserves the entire step grid against both evaluation and sweep triangle limits before sampling, even if an early sample fails. Mappings in the same layer reuse the raw bounds or error for the same file, body centre, resolved clip and step count. Different sizes, yaw angles and attachments still get their own projected bounds.

Rest validation charges one unit per scratch sample and triangle for the body and any shadow up front, then one per triangle bounding-box sample processed. A failed validation leaves the unused allowance available for smaller mappings. Animated mappings and explicit building and infantry models keep the validated image for reuse across sessions. Opening a scene copies only these prepared poses within the model pixel reservation. Static vehicles and aircraft try a default pose only on demand. Their fallback attempts share 16,000,000 work units per scene, with the same setup and sample charges and 8,000,000-sample per-pose ceiling.

Use smaller models, fewer overlapping triangles or smaller sheets if a limit is reached. Decoding attempts count toward the input and expansion limits, including failures. Entries that use the same image file or the same texture range and media type in a shared glTF `.bin` reuse the decoded image. Views of the same embedded texture range and media type share a decode within one document. Earlier accepted entries keep their space.

## Check compatibility locally

To repeat the integration test, start with two copies of the generated free pack. Leave one untouched and run the example generator on the other. Set `GLASNOST_FREE_PACK` to the clean folder and `GLASNOST_MODERN_PACK` to the other, then run

```sh
cargo test --locked -p glasnost-app --test modern_art -- --ignored
```

The test plays the same seed twice, checks for different rendered pixels and matching multiplayer start values, compares save and replay bytes, and loads each run's save and replay under the other art setup.
