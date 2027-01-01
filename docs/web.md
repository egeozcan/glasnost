# Web build

The web build is the same code as the native one: `glasnost-app` holds the winit event loop and wgpu setup, `glasnost-platform-native` wraps it in a binary, and `glasnost-platform-web` wraps it in a `wasm32-unknown-unknown` library bound with `wasm-bindgen`.

## Backends

The renderer's core path stays within the WebGL2 feature set (PLAN.md 4.1). On the web the app asks the browser for a working WebGPU adapter first and falls back to WebGL2. The page reports which backend it got. Add a query parameter to force one:

| URL | Backend |
|---|---|
| `/` | WebGPU where the browser offers a working adapter, else WebGL2 |
| `/?backend=webgl2` | WebGL2 only |
| `/?backend=webgpu` | WebGPU only (fails where unavailable) |

Natively, `glasnost --backend gl` uses the OpenGL backend, which is the closest stand-in for the WebGL2 path, and `--backend vulkan` uses the platform's primary API. The `WGPU_BACKEND` environment variable also works.

## Build and serve locally

One-time setup: the wasm target (installed by `rust-toolchain.toml`) and `wasm-bindgen-cli` at **exactly** the version in `Cargo.lock`:

```sh
cargo install wasm-bindgen-cli --version 0.2.129 --locked
```

`cargo xtask web` checks the version and prints the right install command if they differ.

Build and serve:

```sh
cargo xtask web --serve            # debug build, http://127.0.0.1:8000/
cargo xtask web --release --serve  # optimised build
cargo xtask web --serve --port 9000
```

The output goes to `dist/web/` (git-ignored): `index.html` from `web/`, plus the bound JavaScript and wasm. Any static file server works; the build needs no special headers, because v1 uses no threads and so no COOP/COEP.

The page shows a palette-indexed checkerboard: an R8 index texture resolved through a 256×N palette texture in the shader, with palette cycling. Space switches the palette row. The top-left label shows the backend in use.

## Asset viewer

`/?mode=viewer` opens the asset viewer instead of the demo. **Pick install folder…** opens the browser's folder dialog (`<input webkitdirectory>`). Only the MIX containers at the top of the folder are mounted, and they are read lazily with `File.slice`, so nothing is copied or uploaded. Natively: `cargo run -p glasnost-platform-native -- --viewer [--game-dir DIR]`.

The viewer lists archives (nested ones included) and their entries, previews sprites, tiles, images, palettes, string tables and a simple voxel view with a chosen palette and house-colour rows, and plays IDX samples and AUD sounds. Names come from text entries in the install, or type a file name under **Find file**. The remap range and the palette expansion are provisional settings (spec requests Q-0001 and Q-0003). Natively, sound previews go through a command-line player (`pw-play`, `paplay`, `aplay` or `afplay`). In-game sound goes through `glasnost-audio`'s mixer instead (docs/development.md, "Audio (M5b)").

## Game client

Once the Free Pack or your own game folder is ready, open **Mods** and choose **Add ZIP** for each [mod package](game/mod-packages.md). The browser reads the ZIPs locally. Set their order and choose **Apply**. [Gameplay Lua](dev/lua-gameplay.md) runs automatically in regular local skirmishes, Watch and [rooms sharing the mods](multiplayer.md#play-with-a-mod). Only the host needs to select the files. Guests approve the whole list before downloading it over WebRTC or the relay. The browser keeps room files in memory. Try [Frost and Ember with Second Wind Ability](game/mod-packages.md#combine-mods). **Turn all off → Apply** restores the base game. Reloading clears the list.

Open `/?mode=game&rules=pick` for a local JSONC rules file. On the hosted play page, use `?rules=pick` and choose the Free Pack or your own game folder. See [custom game rules](game/rules-files.md) for examples and the desktop export tool.

**Mod catalog and shareable mod URLs:** Open **Mods → Catalog** to browse static JSON mod feeds, or link directly to a digest-pinned mod ZIP with `?mod=<https-url>&sha256=<64-hex>` and/or a catalog feed with `?catalog=<https-url>` (see [mod packages](game/mod-packages.md#share-a-mod-by-url)). On the standalone web build, providing `?mod=`, `?sha256=`, or `?catalog=` without `?mode=` automatically infers `mode=game` and hides the renderer demo overlays (combining them with `?mode=viewer`, `?bench=`, or `?rules=pick` is unsupported). Remote downloads require direct, non-redirecting `https://` URLs (`http://` is allowed only for `localhost`, `127.0.0.1`, and `[::1]`, and an `https://` page cannot load localhost URLs). Because the browser fetches remote catalogs and ZIPs with `mode: "cors"`, `credentials: "omit"`, and `redirect: "error"`, third-party static hosts must return `200 OK` directly (no `3xx` redirects) with an `Access-Control-Allow-Origin` header (for example `Access-Control-Allow-Origin: *`). Remote ZIPs are verified against their SHA-256 digest before unpacking and always open an explicit verification and consent screen rather than auto-enabling.

`/?mode=game` opens the game client (M5b): main menu, skirmish setup, a game against our AI, and the end screen (docs/development.md, "Game client (M5b)"). **Game folder** on the main menu opens the same folder dialog as the viewer. The install is mounted lazily as above, then the rules, maps and samples are read. **Skirmish** is offered once that is done. Sound starts on the first click or key press (browsers only allow audio after a gesture). Music (M8 C1) plays in a skirmish; each track read is kept in the browser's origin-private file system (the music share, folder `glasnost-music`) and read from there on later visits, with the picked file as the fallback when storage is refused, full or evicted (docs/development.md, "Music (M8 step C1 part 1)"). The battlefield is drawn on the GPU into a texture that the 2D batch shows. Everything stays within the WebGL2 core. There is no Quit button on the web.

**Browser rooms** work on a static host. Choose **Multiplayer → Host in browser** and exchange a link and reply or use a one-time code as described in [the browser room guide](multiplayer.md#browser-rooms). WebRTC uses an ordered, reliable data channel to the host. The Site workflow can include a public [room code service](../signaling/README.md#github-pages) using the `GLASNOST_SIGNAL_URL` repository variable. Use `?signal=wss://rooms.example.org/` to override it or `?signal=off` to hide codes. Manual invites need no service. Use `?direct=off` to hide browser rooms and disable direct links.

**Relay rooms** (M9 N3) reach a relay through the browser's WebSocket (docs/development.md, "The client (N3)"). `?relay=ws://HOST:PORT/` fills in the relay address; without it the address is `ws://127.0.0.1:8787/`. To try it locally, run `cargo run -p glasnost-relay` and `cargo xtask web --serve`, then open `/?mode=game&relay=ws://127.0.0.1:8787/` in two tabs. A page served over `https://` needs a `wss://` relay. Since M9 N7 a network game also tries direct links between the players through the browser's `RTCPeerConnection`, beside the relay (docs/development.md, "WebRTC (N7)"): `?direct=off` keeps the game on the relay alone, and `?ice=stun:HOST:PORT` (space-separated URLs, with `username=` and `credential=` words for a TURN server) names ICE servers, of which there are none by default. `node web-tests/rtc.mjs --browser chromium|firefox` checks the browser's direct link against a `cargo xtask web` build.

**Benchmark** (M8 C4): `/?mode=game&bench=default` (or a spec of `key=value` words, docs/development.md, "Performance (M8 C4)") runs the performance benchmark once the install is picked with **Game folder**, at the page's size, and offers `web.txt` and `web.csv` as downloads at the end. Use a release build (`cargo xtask web --release --serve`). `node web-tests/bench.mjs --install DIR --browser firefox --gpu --headed` does the same in a Playwright browser (headed: a headless Firefox may have no WebGL) and writes the outputs under `local-lane/m8/c4/web/`.

Natively:

```sh
cargo run --release -p glasnost-platform-native -- --game --game-dir DIR
```

## Hosted site

The hosted game is the release web client with our own [free pack](free-pack.md), so a visitor can play without choosing anything. `.github/workflows/site.yml` builds it, tests it and publishes it from `main` to GitHub Pages. Publishing needs Pages switched on once: repository **Settings → Pages → Source: GitHub Actions**, then a run of the workflow (**Actions → Site → Run workflow**, or the next push). Until then the workflow builds and tests only.

```sh
cargo xtask site --serve                # build dist/site and serve it on http://127.0.0.1:8000/
cargo xtask site --reuse-pack --serve   # the same, with the pack of the last run
```

The command always generates the pack itself and takes no folder, so that nobody's game files can be published by mistake.

| In `dist/site` | |
|---|---|
| `index.html` | the landing page, from `site/` |
| `play/index.html` | the browser game canvas and loader, from `site/play/` |
| `factions/index.html` | the Free Pack faction dossiers, visual tech trees, armor counters, and unit field manual, from `site/factions/` |
| `battlefields/index.html` | the 28-map battlefields atlas and playable original soundtrack previews, from `site/battlefields/` |
| `mods/index.html` | [mod downloads and author instructions](game/mod-authoring.md), in-game screenshots, reproducible Free Pack ZIPs, and the same-origin curated `mods/catalog.json` feed from `site/mods/` |
| `docs/index.html` | the player and technical documentation hub, from `site/docs/` |
| `404.html` | static fallback page with navigation back to overview, factions, battlefields, docs, and play |
| `assets/` | shared styles, scripts, `catalog.json`, ray-traced Free Pack posters, HD hero art, in-engine gameplay scenes, battlefield previews, and audio clips |
| `site.json` | the commit, the client's folder, the pack's archives and the optional signaling URL |
| `client/<hash>/` | the scripts and wasm of one build |
| `pack/<hash>.bin` | the pack's archives, gzipped, each named after its contents |
| `licenses.txt` | our licence and those of the crates compiled in |

The landing page links to `play/`, which downloads the archives, keeps them in the browser's cache (`glasnost-pack`) and hands them to the client through the same folder input that **Game folder** uses. A return visit downloads only archives that changed. The first visit takes about 55 MB, and GitHub Pages has a soft limit of 100 GB a month.

The hosted faction manual and battlefields showcase present only the original [free pack](free-pack.md), while the landing page and documentation also note local compatibility with your own installed Command & Conquer: Red Alert 2 – Yuri's Revenge game files (never uploaded, with clear non-affiliation and trademark notices). On `play/`, **Game folder** opens a notice first, which says which game's files the engine can read, that they stay on the computer, and that the project has no affiliation. The query parameters above work on `play/` too, except `mode`: `play/` is always the game (links to `/?mode=game`, `/?relay=`, `/?bench=`, `/?mod=`, `/?sha256=`, or `/?catalog=` on the site root forward to `play/` with their query string and hash intact, and `play/` defaults its curated catalog feed to the same-origin `mods/catalog.json`). Relay rooms on HTTPS need a `wss://` relay of your own (`?relay=`). Browser rooms work directly from `play/`, including under a project subpath.

`node web-tests/site.mjs` checks the hosted site in Chromium after `cargo xtask site`, including ZIP downloads with JavaScript disabled under a project subpath. The Site workflow rebuilds each demo from its source, compares the ZIP bytes, runs [the checker](game/mod-authoring.md#run-the-checker) and compares the opening game hashes of native and browser matches. Use [the same cross-platform checks](game/mod-packages.md#check-a-package) locally.

## Native demo

```sh
cargo run -p glasnost-platform-native                    # wgpu's default backend
cargo run -p glasnost-platform-native -- --backend gl    # OpenGL
cargo run -p glasnost-platform-native -- --frames 120    # close after 120 frames
```

## Browser lane (tests)

`web-tests/smoke.mjs` serves `dist/web`, opens it in a Playwright browser with a forced backend, waits for the app to report its first presented frame (`data-glasnost-status` on `<body>`), and checks the canvas pixels. Chromium uses SwiftShader, so no GPU is needed. Firefox needs `--headed`: a headless Playwright Firefox creates no WebGL context, while a headed one gets Mesa's software renderer (llvmpipe) when there is no GPU, so CI runs it under `xvfb-run -a`.

```sh
cargo xtask web
cd web-tests
npm ci
npx playwright install chromium firefox     # once; add --with-deps on Debian/Ubuntu
node smoke.mjs --browser chromium --backend webgl2
node smoke.mjs --browser firefox --backend webgl2 --headed   # under xvfb-run -a without a display
node smoke.mjs --browser chromium --backend webgpu   # optional lane: forced WebGPU
node smoke.mjs --browser chromium --backend auto --webgpu --expect WebGPU   # runtime choice
node smoke.mjs --browser chromium --backend webgl2 --viewer   # viewer: imports the synthetic MIX fixtures
node smoke.mjs --browser chromium --backend webgl2 --game     # game client: its main menu draws
node smoke.mjs --game --rules --install ../free-pack          # local file picker, errors and mount
```

For [mod packages](game/mod-packages.md#check-a-package), build Signal Reach and run `node mods.mjs --free-pack ../free-pack --mod ../signal-reach.zip` from `web-tests`. For gameplay scripts, use Node 22 or later and run `node mods.mjs --free-pack ../free-pack --gameplay --mod ../site/mods/Second-Wind.zip`. The test compares base-game hashes after rejecting invalid Lua and after removing the mod. Add `--browser firefox --headed` for Firefox or `--browser webkit` for WebKit. Use `--site` in place of `--free-pack ../free-pack` to test the hosted build.

`--viewer` loads `?mode=viewer`, gives the folder input the synthetic MIX fixtures with `setInputFiles` and waits for the viewer to report the mount on `<body>` (`data-glasnost-mount`).

`--webgpu` turns on Chromium's WebGPU flags; with `--backend auto` it checks that the app picks WebGPU when the browser offers it (and, without the flag, that it falls back to WebGL2).

Screenshots go to `web-tests/out/`. Browser and GPU recipes specific to your machine (a flagged Chromium for WebGPU, say) belong in `LOCAL.md`.
