# Field Command

[Download Field Command](../../../../site/mods/Field-Command.zip?raw=1) and keep it zipped. Use a build of Glasnost with skirmish upgrade support and the [Free Pack](../../../../docs/free-pack.md). Choose **Mods → Add ZIP → Apply → Skirmish**. Pick any of the three factions and leave Deathmatch off. For a quicker first purchase, start both armies with 10 units.

To launch directly from the repository with a [generated Free Pack](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), run

```sh
cargo run --locked --release -p glasnost-platform-native -- --game --game-dir target/free-pack --mod site/mods/Field-Command.zip
```

## Earn and spend XP

Each enemy unit you destroy earns **10 XP** for your army. Click or tap **Upgrades** in the lower left. When you can afford something, the button lights up. Choose a row to buy it. With a keyboard, use **Tab** to focus the button or an available row and **Space** to activate it. The battle continues while the panel is open. If space is tight, close the radar or hide the build drawer.

| Upgrade | Price | Effect |
| --- | ---: | --- |
| Tank speed | 20 XP | +5% movement for current and future tanks |
| Infantry cost | 20 XP | −10% on new infantry production |
| Tank cost | 40 XP | −8% on new tank production |

Buy each upgrade once, in any order. Benefits last for the match and follow the current owner. The computer spends its own XP on the first affordable upgrade it lacks, in table order. Saves retain the balance and purchases. Replays reproduce them. Every new skirmish starts at zero.

**Which kills count?** Enemy infantry, vehicles, ships and aircraft count, including kills by your defenses. Combat credit decides who gets the XP. Friendly fire, neutral units, buildings, sales, captures and uncredited removals pay nothing. A sinking or crashing unit can pay only once. XP is separate from individual unit veterancy.

**Which tanks count?** Both tank upgrades apply to the following light and heavy armor, including the Choir’s walkers.

| Faction | Light | Heavy |
| --- | --- | --- |
| Meridian Compact | Skiff (`MESKIFF`) | Halo Tank (`MEHALO`) |
| Kiln Combine | Rivet Trike (`KIRIVET`) | Anvil (`KIANVIL`) |
| Verdant Choir | Beetle (`VCBEETLE`) | Behemoth (`VCBEHEM`) |

Movement keeps fractional bonuses between steps. Discounts apply after the usual price adjustments, rounded down to whole credits with a minimum of one for a positive price. An item already in production keeps its original price. On a discounted line, cancelling returns what you paid. Queued items get the new price when work starts.

To go back to an ordinary game, use **Mods → Turn all off → Apply**. To play together, the host can [share this ZIP](../../../../docs/multiplayer.md#play-with-a-mod). All players and the relay need the updated protocol.

## Edit, package and check

[mod.json](content/mod.json) loads [upgrades.jsonc](content/upgrades.jsonc) as a rules patch. Adjust `xp_per_kill`, the vehicle IDs, or the costs, percentages and order of the offers. See the [rules fields and limits](../../../../docs/game/rules-files.md#skirmish-upgrades). The patch depends on the named Free Pack vehicles. A rules replacement that removes them needs its own vehicle list.

From the repository root, with the [tools and Free Pack built](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), use a fresh output path.

```sh
target/debug/examples/mod_tool pack crates/app/examples/field_command/content target/Field-Command.zip
target/debug/examples/mod_tool check target/Field-Command.zip
target/debug/examples/mod_tool check target/Field-Command.zip target/free-pack Averne Dravik --seed 193 --ticks 300
target/debug/examples/mod_tool check target/Field-Command.zip target/free-pack Dravik Averne --seed 193 --ticks 300
```

The packaged download also has an integration test. It plays through combat, spends XP through the HUD, checks a computer purchase and compares the resumed game with its replay.

```sh
GLASNOST_FREE_PACK="$PWD/target/free-pack" cargo test --locked -p glasnost-app --lib mod_tests::free_pack::field_command -- --ignored
```
