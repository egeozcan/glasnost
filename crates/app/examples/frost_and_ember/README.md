# Frost and Ember

[Download ZIP](../../../../site/mods/Frost-and-Ember.zip?raw=1) · [Play](../../../../docs/game/mod-packages.md#play-frost-and-ember) · [Edit the armies](../../../../docs/game/mod-authoring.md#add-a-third-country-and-army) · [Agent instructions](../../../../docs/game/mods-for-agents.md)

Use the Free Pack. Choose **Mods → Add ZIP → Apply → Skirmish**, set your country to Frost and the Lua opponent to Ember, and start on **Mod Narrows**. Each country brings four vehicles with a distinct weapon. No bases.

![Rimes and Kilns meeting on the causeway](../../../../site/mods/narrows.png)

| Editable source | Role |
| --- | --- |
| [mod.json](content/mod.json) | Manifest with three content fields |
| [duel.jsonc](content/duel.jsonc) | Complete replacement rules for North and South. The Free Pack supplies terrain and vehicle art. |
| [charge.lua](content/charge.lua) | Head for the far start and engage visible enemies |
| [narrows.lua](narrows.lua) | Source for `narrows.map`. Two starts, size 80, temperate, seed 10. Only the finished layout ships. |

From the repository root with a [generated Free Pack](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), run

```sh
cargo run --locked -p glasnost-app --example frost_and_ember -- target/free-pack target/Frost-and-Ember.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/Frost-and-Ember.zip target/free-pack Frost Ember
```

Choose a new output filename for each build. [The builder](main.rs) supplies the map, so zipping `content/` alone will miss a required file.
