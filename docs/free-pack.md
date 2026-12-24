# The free pack

`crates/freepack` makes a complete set of our own game data, so that Glasnost can be played, tested and shown without an install of the game. It writes a folder of archives in the original file formats, and the ordinary importer reads that folder like an install. Nothing in the engine knows about the pack.

```
cargo run --release -p glasnost-freepack -- free-pack
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack
```

Writing the pack takes two to three minutes on four cores. The generated folder holds files with the archives' usual extensions, so it is not committed: only its generator is.

## Provenance

Every picture, model, sound, voice, tune, map, name and number is made by the code in the crate. None is taken from, traced from or modelled on the game's data. The three sides, their units, their stories and all rules values are inventions of the pack; the values are ours and say nothing about the stock ones. Type names and keys that the engine needs by name come from the approved specs and are cited where they are written.

## What it holds

| Resource | Made by | Contents |
|---|---|---|
| Rules, art and mode settings | `rules.rs` | 3 sides, 10 countries, 16 buildings and a wall a side, 33 vehicles, ships and aircraft, 15 infantry types, weapons, 6 superweapons, neutral buildings, crates |
| Buildings | `buildings.rs`, `solid.rs` | ray-traced sprites with shadows, build-up, working parts and damage |
| Vehicles and aircraft | `units.rs`, `voxels.rs` | voxel models with their motion files |
| Infantry | `infantry.rs` | sprites in eight directions: standing, walking, firing, crawling, dying |
| Terrain | `terrain.rs` | six theaters: tiles, slopes, shores, roads and their crumbling ends, trees, rocks, ore, gems, walls, marks |
| Effects and shots | `fx.rs`, `volume.rs` | explosions, fires, deaths, superweapon effects, projectiles |
| Icons | `cameo.rs`, `portrait.rs` | ray-traced scenes of every type and superweapon |
| Interface | `panel.rs`, `font.rs` | cursors, buttons, health and load pips, the game font |
| Colours | `palette.rs` | palettes, their theater versions and the voxel lighting table |
| Sounds and speech | `audio.rs`, `speech.rs`, `text.rs` | effects, three announcers and a voice for every unit, spoken by a small formant synthesiser |
| Music | `audio.rs` | nine tunes |
| Maps | `maps.rs` | eight maps for 2 to 8 players, with equal starts |
| Texts | `text.rs` | the string table |

There is no campaign and there are no films. The film archive is an empty stand-in, because the importer wants it to exist.

## The three sides

- **Meridian Compact:** polished steel domes, pale trim and rings with cyan light. It hovers and shoots beams.
- **Kiln Combine:** riveted black iron, brick and furnace fire. It drives on tracks and throws shells and slag.
- **Verdant Choir:** patinated copper, brass pipes and glass vats of green acid. It walks on legs and spits.

A type's shape says what it does, and its side's materials say whose it is. A part of every type shows its owner's colour.

## Art direction

Campy Cold War retro-futurism meets military model kits and the film advertising of the 1990s. The machinery convinces, and is exaggerated on purpose.

**In the game** everything is a painted miniature seen from above: chunky shapes, oversized guns, muted industrial metal with hard highlights and dark recesses, one light from the left and a clear shadow. The owner's colour is the only saturated paint. Glow is for lamps, fire and acid. Ground stays duller than what stands on it. Fire and smoke are bodies of gas (`volume.rs`): white heat that breaks up into flame, blackens with soot and pales as it drifts off. Discharges burst the same way in cyan and green, acid is a liquid with drops and a pool, and shields can be seen through. Ore stands as square crystals in the rock that bore them. Nothing has an outline.

Each side carries its materials through all it owns. The Compact has pale domes, round pads and rings, and yellow jerrycans on its hulls. The Combine has brick deckhouses, glowing fireboxes, hazard stripes and square pads. The Choir has ribs, copper hoops, vats and eight-sided pads, and each of its walkers has a hull colour of its own, so that a herd does not melt into one. Walls, wrecks, explosions and leaks of a ruined building follow suit. A building is hollow: a hole in it shows dark rooms, floors and firelight behind a torn edge. Most town buildings have a recoloured twin, so that streets do not repeat.

**The icons** (`cameo.rs`, `portrait.rs`) sell the same models as film stars: a low camera in perspective, a tight frame, mirrored metal, a warm key light against a cold rim, and smoke, ruins or a burning sky behind. Soldiers are portraits, with faces or masks modelled for the purpose. A building is shown by one object that says what it does: a tank on the foundry's hook, an anchor for the harbour, a moth on its perch. Behind them lie places: quays, burning towns, snow peaks, searchlights. The subject stands above the strip with the name. The film is developed with bloom, grain and a palette of its own, which the pack writes as the icons' palette.

## Checks

- `cargo test -p glasnost-freepack` writes the pack and imports it for all six theaters: no errors, no warnings, no missing picture. It also checks that every named sound can be heard, every spoken word is in the dictionary, every label has a text, the sides share no name, weapon or voice, and each start of a map has as much ore.
- `cargo run --release -p glasnost-freepack --example sheets -- DIR [sounds]` writes contact sheets of the art, and with `sounds` every sound as a WAV file.
- The local-only tools in [development.md](development.md) take the pack's folder as `GLASNOST_GAME_DIR`, so AI games and the side audit run on it.
