# Signal Reach

[Download ZIP](../../../../site/mods/Signal-Reach.zip?raw=1) · [Play](../../../../docs/game/mod-packages.md#play-signal-reach) · [Author guide](../../../../docs/game/mod-authoring.md#combine-the-components) · [Agent instructions](../../../../docs/game/mods-for-agents.md)

Use the Free Pack. Choose **Mods → Add ZIP → Apply → Skirmish** for **Mod Breakwater**, a Lua opponent, 14,500 credits and Crates off. Try **Choose map → Generate map** for **Mod Crosscurrent**.

![Signal Reach builder and escort](../../../../site/mods/breakwater.png)

Start with [mod.json](content/mod.json). [The builder](main.rs) lists all nine files in the download. Two of those files come from outside `content/`.

| Editable source | Role |
| --- | --- |
| [setup.jsonc](../../../../data/synthetic/user-rules/setup.jsonc) | First patch. The builder includes this as `rules/setup.jsonc`. |
| [lantern.jsonc](content/rules/lantern.jsonc) | Second patch. Adds the Lantern and its weapon and updates the initial credits. |
| [lookout.lua](content/lookout.lua) | Deploy the builder, develop a base and patrol |
| [crosscurrent.lua](content/crosscurrent.lua) | Generate new maps in the game. The builder also runs this design with four starts, size 104, temperate, seed 71 to write `maps/breakwater.map`. |
| [glasnost-art](content/glasnost-art/) | Model, materials and mappings for three builders and the new vehicle |

From the repository root with a [generated Free Pack](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), run

```sh
cargo run --locked -p glasnost-app --example signal_reach -- target/free-pack target/Signal-Reach.zip
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/Signal-Reach.zip target/free-pack
```

Choose a fresh output filename each time.

## Four two-file examples

Download [Opening Funds](../../../../site/mods/Opening-Funds.zip?raw=1), [Lookout](../../../../site/mods/Lookout.zip?raw=1), [Crosscurrent](../../../../site/mods/Crosscurrent.zip?raw=1) or [Breakwater](../../../../site/mods/Breakwater.zip?raw=1) separately. Each uses one [manifest](content/standalone/) and one file from the bundle. Opening Funds uses the first patch alone, so the default is 13,500 credits. Build all four into a new directory and check them together with

```sh
cargo run --locked -p glasnost-app --example signal_reach -- --standalone target/free-pack target/standalone
cargo run --locked -q -p glasnost-app --example mod_tool -- check target/standalone/Opening-Funds.zip --mod target/standalone/Lookout.zip --mod target/standalone/Crosscurrent.zip --mod target/standalone/Breakwater.zip target/free-pack
```

For custom combinations, follow [the separate recipes](../../../../docs/game/mod-authoring.md#six-independent-recipes). The standalone graphics example drops the Lantern entry because its target comes from a rules patch.
