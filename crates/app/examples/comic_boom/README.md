# Comic Boom

[ZIP](../../../../site/mods/Comic-Boom.zip?raw=1) · [Manifest](content/mod.json) · [Sprite sheet](content/boom.png) · [Drawing source](draw.mjs)

With the Free Pack loaded, choose **Mods → Comic Boom → Enable → Apply**. Comic Boom starts off and needs no download. To switch it off, click **On** on its row and choose **Apply**. The mod list lasts until you quit, reload the page or load another game folder.

Each visible vehicle destruction gets one **BOOM!** at its last position. The letters bounce, the eyes blink and the stars scatter over 20 frames. The animation lasts 960 ms on the game clock. It works alone or alongside an art pack. When two mods declare `vehicle_destroyed`, the last enabled one supplies the animation.

For a quick demonstration, also load [Frost and Ember](../frost_and_ember/). In **Skirmish** change **You** to **AI**, set both computers to **Lua** and pick Frost against Ember on **Mod Narrows**. Choose **Watch game**, then click the central crossing on the radar.

## Rebuild

The ZIP contains only `mod.json` and `boom.png`. Edit the artwork in `draw.mjs` or replace the PNG directly. The sheet has five columns and four rows of 176 × 144 pixels. The optional drawing step below uses Node and ImageMagick with librsvg. Run from the repository root.

```sh
mkdir -p target
node crates/app/examples/comic_boom/draw.mjs > target/boom.svg
magick -background none RSVG:target/boom.svg -resize 880x576 +dither -colors 228 -depth 8 -strip crates/app/examples/comic_boom/content/boom.png
```

With the [Free Pack generated](../../../../docs/game/mod-authoring.md#build-the-tools-and-the-demos), pack to a new filename and check the result.

```sh
cargo build --locked -p glasnost-app --example mod_tool
target/debug/examples/mod_tool pack crates/app/examples/comic_boom/content target/Comic-Boom.zip
target/debug/examples/mod_tool check target/Comic-Boom.zip
target/debug/examples/mod_tool check target/Comic-Boom.zip target/free-pack --ticks 300
target/debug/examples/mod_tool check site/mods/Frost-and-Ember.zip --mod target/Comic-Boom.zip target/free-pack Frost Ember --ticks 300
```

Use **Replace ZIP** on the Comic Boom row to try an edit. To update the embedded copy, replace `site/mods/Comic-Boom.zip` with the checked ZIP and rebuild the game. Run the package, manager and live battle tests with

```sh
GLASNOST_FREE_PACK="$PWD/target/free-pack" cargo test --locked -p glasnost-app --lib comic_boom -- --include-ignored
```
