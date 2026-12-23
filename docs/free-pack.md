# The free pack

`crates/freepack` makes a complete set of our own game data, so that Glasnost can be played, tested and shown without an install of the game. It writes a folder of archives in the original file formats, and the ordinary importer reads that folder like an install. Nothing in the engine knows about the pack.

```
cargo run --release -p glasnost-freepack -- free-pack
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack
```

Writing the pack takes about 15 seconds. The generated folder holds files with the archives' usual extensions, so it is not committed: only its generator is.

## Provenance

Every picture, model, sound, voice, tune, map, name and number is made by the code in the crate. None is taken from, traced from or modelled on the game's data. The three sides, their units, their stories and all rules values are inventions of the pack; the values are ours and say nothing about the stock ones. Type names and keys that the engine needs by name come from the approved specs and are cited where they are written.

## What it holds

| Resource | Made by | Contents |
|---|---|---|
| Rules, art and mode settings | `rules.rs` | 3 sides, 10 countries, 16 buildings and a wall a side, 33 vehicles, ships and aircraft, 15 infantry types, weapons, 6 superweapons, neutral buildings, crates |
| Buildings | `buildings.rs`, `solid.rs` | ray-traced sprites with shadows, build-up, working parts and damage |
| Vehicles and aircraft | `units.rs`, `voxels.rs` | voxel models with their motion files |
| Infantry | `infantry.rs` | sprites in eight directions: standing, walking, firing, crawling, dying |
| Terrain | `terrain.rs` | six theaters: tiles, slopes, shores, roads, trees, rocks, ore, gems, walls, marks |
| Effects and shots | `fx.rs` | explosions, fires, deaths, superweapon effects, projectiles |
| Interface | `panel.rs`, `font.rs` | icons, cursors, buttons, health and load pips, the game font |
| Colours | `palette.rs` | palettes, their theater versions and the voxel lighting table |
| Sounds and speech | `audio.rs`, `speech.rs`, `text.rs` | effects, three announcers and a voice for every unit, spoken by a small formant synthesiser |
| Music | `audio.rs` | nine tunes |
| Maps | `maps.rs` | eight maps for 2 to 8 players, with equal starts |
| Texts | `text.rs` | the string table |

There is no campaign and there are no films. The film archive is an empty stand-in, because the importer wants it to exist.

## The three sides

- **Meridian Compact:** white shells, domes and rings with cyan light. It hovers and shoots beams.
- **Kiln Combine:** brick, black iron and furnace fire. It drives on tracks and throws shells and slag.
- **Verdant Choir:** violet flesh, bone and green sap. It walks on legs and spits.

A type's shape says what it does, and its side's materials say whose it is. A part of every type shows its owner's colour.

## Checks

- `cargo test -p glasnost-freepack` writes the pack and imports it for all six theaters: no errors, no warnings, no missing picture. It also checks that every named sound can be heard, every spoken word is in the dictionary, every label has a text, the sides share no name, weapon or voice, and each start of a map has as much ore.
- `cargo run --release -p glasnost-freepack --example sheets -- DIR [sounds]` writes contact sheets of the art, and with `sounds` every sound as a WAV file.
- The local-only tools in [development.md](development.md) take the pack's folder as `GLASNOST_GAME_DIR`, so AI games and the side audit run on it.
