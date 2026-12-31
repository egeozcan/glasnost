# The free pack

`crates/freepack` makes a complete set of our own game data, so that Glasnost can be played, tested and shown without an install of the game. It writes a folder of archives in the original file formats, plus an optional presentation-only `glasnost-hd.mix` companion archive (2× terrain tiles, buildings, infantry, terrain objects, ore, walls and 2× true-colour sidebar icons, paired with native 2× voxel rasterisation on HiDPI displays). The ordinary importer reads the standard archives like any install, and `glasnost-hd.mix` stays strictly in the presentation layer so rules, saves, replays, lockstep and mods are unaffected.

```
cargo run --release -p glasnost-freepack -- free-pack
cargo run --release -p glasnost-platform-native -- --game --game-dir free-pack
```

Writing the pack takes about one to three minutes depending on core count. The repository holds the generator, its sidebar artwork and its voice recordings. The generated game archives stay out of version control.

The hosted game ([web.md](web.md), "Hosted site") comes with the pack and its 2× HD companion archive built in.

Try [Frost and Ember](game/mod-packages.md#play-frost-and-ember) to duel with two replacement armies, [Second Wind](game/mod-packages.md#play-second-wind) for a Lua ability that repairs a vehicle under fire, or [Signal Reach](game/mod-packages.md#play-signal-reach) for a new Lua opponent, map design, skirmish map, vehicle and artwork in one ZIP. For a two-ZIP example, [combine Frost and Ember with Second Wind Ability](game/mod-packages.md#combine-mods). Choose **Mods → Turn all off → Apply** to play the original pack again. [Make your own mod](game/mod-authoring.md) with the same files.

Try [custom game rules](game/rules-files.md) to change a unit, give a new variant its own weapon, or play a mobile skirmish with a complete replacement ruleset.

To try alternative vehicle and aircraft models, an animated sprite and sidebar icons on a locally generated pack, see [Optional art packs](art-packs.md). The example is a separate command and leaves the generated archives untouched.

## Provenance

The crate generates the battlefield sprites, models, sound effects, music and maps. We made the [sidebar illustrations](../crates/freepack/cameos/) with OpenAI image generation, using text descriptions of the pack's own units, buildings and powers. The spoken unit replies use our own script and the built-in voices of [Inworld TTS-1.5 Max on fal.ai](https://fal.ai/models/fal-ai/inworld-tts/api). The three sides, their units, their stories and all rules values are inventions of the pack. Nothing comes from the game's data. Type names and keys that the engine needs by name come from the approved specs and are cited where they are written.

## What it holds

| Resource | Made by | Contents |
|---|---|---|
| Rules, art and mode settings | `rules.rs` | 3 sides, 10 countries, 16 buildings and a wall a side, 33 vehicles, ships and aircraft, 15 infantry types, weapons, 6 superweapons, neutral buildings, crates |
| Buildings | `buildings.rs`, `solid.rs` | ray-traced sprites with shadows, build-up, working parts and damage |
| Vehicles and aircraft | `units.rs`, `voxels.rs` | voxel models with their motion files |
| Infantry | `infantry.rs` | sprites in eight directions: standing, walking, firing, crawling, dying |
| Terrain | `terrain.rs` | six theaters: tiles, slopes, shores, roads and their crumbling ends, trees, rocks, ore, gems, walls, marks |
| Effects and shots | `fx.rs`, `fx/weapons.rs`, `volume.rs` | muzzle flashes, projectiles, impacts, fires, deaths, superweapon effects |
| Icons | `cameos/`, `cameo.rs`, `cameo/sheets.rs` | captioned illustrations for units, buildings, walls and superweapons |
| Interface | `panel.rs`, `font.rs` | cursors, buttons, health and load pips, the game font |
| Colours | `palette.rs` | palettes, their theater versions and the voxel lighting table |
| Sounds and speech | `audio.rs`, `audio/`, `speech.rs`, `speech/recordings.rs`, `text.rs`, `voices/` | effects, recorded unit replies and three synthesised announcers |
| Music | `audio/music.rs`, `audio/music/` | three screen themes and six skirmish tracks in stereo |
| Maps | `maps.rs`, `maps/atlas.rs` | 28 maps for 2 to 8 players, including the 20 below |
| Texts | `text.rs` | the string table |

There is no campaign and there are no films. The film archive is an empty stand-in, because the importer wants it to exist.

## Firing and hitting

The three flak emplacements cover the air. A unit with separate ground and air weapons picks one for the target under the pointer. The attack cursor shows the range of that weapon. The Thumper, Ironbreaker, Bile Snail and Deep One can reach over a slope, but a fast vehicle can drive out of the way before the shot lands. The Dropforge releases a guided bomb on its attack run.

Select the Cantor and click an enemy to take control of it. Click the Cantor itself to shriek at nearby enemies, sparing allies. The Burner's tank bursts when the Burner dies. The Furnace Rocket first lights the ground and forms a fireball. The blast and fallout follow when the fireball breaks.

You can aim the Furnace Rocket, Halo Storm, Grand Chorus and Far Whisper on the radar. Aim Slag Plating and Aegis Field on the battlefield. Aegis Field needs a building belonging to you or an ally. Clicking an enemy leaves the shield ready.

The Combine's rifles fire short bursts and its cannons have a heavy recoil clank. The Compact's beams ring as they change pitch. The Choir's acid guns cough and spit. Each weapon report has several takes, made from waves and filtered noise. The mixer varies the pitch and volume a little on each shot.

To inspect the projectiles and hear the firing and impact sounds without building the rest of the pack, run

```sh
cargo run -p glasnost-freepack --example sheets -- target/weapon-art projectiles
cargo run -p glasnost-freepack --example sheets -- target/weapon-sounds weapons
cargo run -p glasnost-freepack --example sheets -- target/weapon-sounds impacts
```

The filenames use the weapon's `Report` name and a take number. For example, `SndHeavy-1.wav` is one discharge. The twin guns play a report for each round.

## Unit sounds

All 48 playable unit types have three selection replies, three movement replies and three attack replies. The 47 speaking types each have a distinct voice. The Hound growls and huffs. Engineers, harvesters, transports and construction vehicles also answer orders specific to their jobs. Guard clicks twice, Stop once and Scatter three times.

The [source recordings](../crates/freepack/voices/README.md) are local. Building the pack and playing the game need no fal account, key or network connection. The generator adds a radio click and mixes each side's signal. The Compact sounds clear, the Combine has a narrow-band radio and the Choir layers two quieter voices behind the lead.

Footsteps, engines and turning turrets follow their units. Their short loops end after the current pass, and only a few of each sound can play together. Unit replies and movement use the sound-effects volume. The three announcers use the voice volume and their own WAV files in `local.mix`.

To hear each take without building the rest of the pack, run

```sh
cargo run -p glasnost-freepack --example sheets -- target/unit-sounds units
```

## Soundtrack

Background music starts at 30% unless the player has a saved volume setting.

The menu's **Signal Corps** introduces a four-bar horn call. **Stand Down** slows it down for the results screen and **Spool Up** plays it on a sequencer during loading. In a skirmish, **Track Marks** opens with muted guitar and field drums. **Phase Relay**, **Graveyard Shift**, **Numbers Station**, **Overcrank** and **Copperhead** follow in the default play order.

The parts in `audio/music/score.rs` use sixteenths of a bar for timing. The pack synthesises the instruments, mixes the performances in stereo and writes the loops as IMA ADPCM in `thememd.mix`. To hear the nine tracks as named WAV files without generating the rest of the pack, run

```sh
cargo run -p glasnost-freepack --example sheets -- target/soundtrack music
```

## The three sides

- **Meridian Compact:** polished steel domes, pale trim and rings with cyan light. It hovers and shoots beams.
- **Kiln Combine:** riveted black iron, brick and furnace fire. It drives on tracks and throws shells and slag.
- **Verdant Choir:** patinated copper, brass pipes and glass vats of green acid. It walks on legs and spits.

A type's shape says what it does, and its side's materials say whose it is. A part of every type shows its owner's colour.

## Art direction

Campy Cold War retro-futurism meets military model kits and the film advertising of the 1990s. The machinery convinces, and is exaggerated on purpose.

**In the game** everything is a painted miniature seen from above: chunky shapes, oversized guns, muted industrial metal with hard highlights and dark recesses, one light from the left and a clear shadow. The owner's colour is the only saturated paint. Glow is for lamps, fire and acid. Ground stays duller than what stands on it. Fire and smoke are bodies of gas (`volume.rs`): white heat that breaks up into flame, blackens with soot and pales as it drifts off. Discharges burst the same way in cyan and green, acid is a liquid with drops and a pool, and shields can be seen through. Ore stands as square crystals in the rock that bore them. Nothing has an outline.

Each side carries its materials through all it owns. The Compact has pale domes, round pads and rings, and yellow jerrycans on its hulls. The Combine has brick deckhouses, glowing fireboxes, hazard stripes and square pads. The Choir has ribs, copper hoops, vats and eight-sided pads, and each of its walkers has a hull colour of its own, so that a herd does not melt into one. Walls, wrecks, explosions and leaks of a ruined building follow suit. A building is hollow: a hole in it shows dark rooms, floors and firelight behind a torn edge. Most town buildings have a recoloured twin, so that streets do not repeat.

On the water, a ship casts a narrow shadow at the waterline. Glints mark the bow and stern. A moving ship leaves a series of spreading ripples below the hull, so the wake never covers the deck. Amphibious carriers cast a smaller shadow from the supports under the body. They leave the same ripples while crossing water.

**The icons** show each subject at work. Recruits march past the Muster Shed, a tank rolls out of the Tank Foundry and an engine hangs over the open Repair Pit. The artist's view can differ from the battlefield angle, so the Skiff's fin, the Behemoth's claws and the Vigil's radar panel stand out even at sidebar size.

The pack reads 108 illustrations from twelve RGB sheets. Each picture is 60 × 40 pixels. [The sheet index](../crates/freepack/src/cameo/sheets.rs) identifies each picture by its rules ID. The generator adds one or two lines of six-pixel capitals and a bevel, then fits one palette to the [finished 60 × 48 icons](../crates/freepack/cameos/preview.png). The website's larger, uncaptioned posters still use the ray-traced models and portraits.

## The twenty new battlefields

For a new battlefield, choose **Skirmish → Choose map → Generate map**. **Tidal Loom** rotates flooded basins around a shared gem field. **Wild Bloom** threads winding paths through irregular wetlands. Type a seed to revisit a favourite layout or use **Reroll** to scout a fresh one. You can also [write your own Lua map generator](dev/lua-mapgen.md).

Choose **Skirmish → Choose map** and search by name. The player count is the number of starting positions. For a smaller match the first two positions are on opposite sides where possible. With an odd number of positions the spacing is most even with every slot filled.

Each player has the same amount of ore within 18 cells of home and a nearby lode that grows more. Purple gems run out. An engineer can capture an oil pump for income, an infirmary to heal infantry, or a workshop to repair vehicles.

| Players | Battlefield | Theater | Opening choice |
|---:|---|---|---|
| 2 | The Weir | Temperate | Take the workshop on the spillway or race across a side ford for gems. |
| 2 | Glassworks | New Urban | Garrison the factory strip between cooling canals or turn the corner to secure a pump. |
| 2 | Moth Wings | Snow | Rush the pump along the narrow spine or go around the meltwater wings to raid a mine. |
| 2 | Sun Dog | Desert | Split your force around the lake or hold one arc and use the dunes to reach a workshop. |
| 3 | Kite String | Lunar | Follow the triangle to an infirmary or slip behind an impact basin for a second ore field. |
| 3 | Heron Delta | Temperate | Take a pump on the inside bank or contest a crossing where two river channels meet. |
| 4 | Night Tram | New Urban | Patrol the outer tram line for ore or fight through the shop fronts to the inner gem beds. |
| 4 | Crab Pots | Temperate | Turn left or right around the lagoon to contest a fishing village. Watch the sea behind your base. |
| 4 | Paper Mountains | Snow | Send a miner beyond the ridge for gems or escort it down a switchback to renewable ore. |
| 4 | Tank Farm | Desert | Work through the grid of settling ponds for pumps or circle outside to hit a miner. |
| 5 | Evening Star | Lunar | Hold a tip of the flooded star or race down a spoke for the gems in its folds. |
| 5 | Silk Fans | Urban | Expand along the wide side of a curved canal or take the inner loop to the oil pump. |
| 6 | Honeycomb | Desert | Capture the nearer pump, then choose which neighboring salt pan to contest for ore. |
| 6 | Tuning Forks | Snow | Push down the strip between the twin inlets for gems or round the ends to secure ore. |
| 6 | Closing Time | Urban | Fight for gems at a canal crossing or get inside the clock face to hold the ore district. |
| 7 | Water Lilies | Temperate | Take gems between two pads or follow your own stem inward for ore and a pump. |
| 7 | Escapement | New Urban | Hold the outer ore circuit or move through the staggered canals toward a workshop. |
| 8 | Breakwater | Urban | Defend a shared wharf or take the customs ring and threaten another harbor. |
| 8 | Redshift | Lunar | Race along the orbital road for workshops or send miners into the spiral between craters. |
| 8 | Wind Rose | Snow | Capture an outer pump or race down a valley for the gem beds around the central infirmary. |

The eight earlier maps keep their original tile indices. A free pack generated with the original eight can be upgraded by replacing just its `multimd.mix` with the newly generated one.

## Checks

- `cargo test -p glasnost-freepack --test pack placement::` checks the finished artwork against the positions used in a match. It tests every frame of the ore stream on all three harvesters, infantry muzzle flashes and garrison openings, parachute cords, control links and rings. It also checks that infantry and their shadows fit their frames.
- `cargo test -p glasnost-freepack --test pack feedback::` plays the compressed sounds through the game mixer. It checks rapid orders, group movement, specialist commands, deployment and the three announcers. It also checks reply timing, volume and the joins in movement loops.
- `cargo test -p glasnost-freepack --test firing` imports the rules and art settings and exercises every weapon slot, including building occupants. It covers deliberate attacks, guard fire, crossing targets on land and in the air, slopes, splashes, the Cantor's shriek and the Burner's death. The full pack suite also fires the three strategic attacks using the animation lengths read from the archives.
- `cargo test -p glasnost-freepack` writes the pack and imports it for all six theaters without errors, warnings or missing pictures. It also opens a full skirmish lobby on every map and streams all nine tracks through the native music player. The twenty new layouts have checks for build space, overlapping objects, equal home ore, reachable resources and a three-cell-wide land route between starts. The suite checks that every named sound can be heard, every spoken word is in the dictionary, every label has a text, the sides share no name, weapon or voice, and each start of a map has as much ore.
- `cargo run --release -p glasnost-freepack --example sheets -- DIR [sounds]` writes contact sheets of the art, and with `sounds` every sound as a WAV file.
- `cargo run --release -p glasnost-freepack --example sheets -- DIR icons` writes `icons.png`. The tests check that every sidebar reference has a distinct picture above the caption and uses only opaque colours.
- `cargo run --release -p glasnost-freepack --example sheets -- DIR roster` writes `roster.png`. Read across a row to compare the same role in the Compact, Combine and Choir. Each cameo sits beside four views in different player colours. The tests check for visible player colour on each hull in 32 directions and each soldier in all eight ready poses.
- The local-only tools in [development.md](development.md) take the pack's folder as `GLASNOST_GAME_DIR`, so AI games and the side audit run on it.
