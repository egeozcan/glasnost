# Second Wind

[Download ZIP](../../../../site/mods/Second-Wind.zip?raw=1) · [Play](../../../../docs/game/mod-packages.md#play-second-wind) · [Gameplay Lua API](../../../../docs/dev/lua-gameplay.md)

The first time a vehicle survives a hit below half health, it repairs a quarter of its maximum HP and gains 50% firepower. The boost lasts 90 to 104 simulation ticks. Both squads get the ability.

Use the Free Pack and **Mods → Add ZIP → Apply → Skirmish**. Choose Frost against Ember on **Mod Narrows**. Keep the computer on **Lua** for the Charge opponent. To see the ability without giving orders, change **You** to **AI**, choose **Lua** for both rows and select **Watch game**. Look for the activation notice during the fight.

To play with two mods, enable [Frost and Ember](../frost_and_ember/) together with [Second Wind Ability](../../../../site/mods/Second-Wind-Ability.zip?raw=1). This add-on includes only [its manifest](content/ability.json) and the script. Switch it off to play the same duel without the boost. Leave standalone Second Wind off when using the pair.

Edit [wind.lua](content/wind.lua) for the ability and [mod.json](content/mod.json) for the subscriptions. The [builder](main.rs) reuses the [Frost and Ember sources](../frost_and_ember/) for the two squads, opponent and layout. The ZIP contains `mod.json`, `wind.lua`, `duel.jsonc`, `charge.lua` and `narrows.map` at the root.

From the repository root with a [generated Free Pack](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), choose a new output filename and run

```sh
cargo run --locked -p glasnost-app --example second_wind -- target/free-pack target/Second-Wind.zip
cargo run --locked -p glasnost-app --example second_wind -- --ability-only target/Second-Wind-Ability.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/Second-Wind.zip target/free-pack Frost Ember --ticks 300
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Frost-and-Ember.zip --mod target/Second-Wind-Ability.zip target/free-pack Frost Ember --ticks 300
```

Expect the same `matches` in both reports, with `scripts: 1` and `lua: true`. The `script_activations` array counts successful batches, including the opening message and timer pulses. The native [Free Pack lane](../../src/game/client_mod_lane.rs) plays the checked-in download through combat and verifies the repair, bonus and expiry.
