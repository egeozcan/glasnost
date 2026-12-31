# Glasnost

Glasnost is a free, open-source game engine that plays **Command & Conquer: Yuri's Revenge** with the game files you already own. It runs in your web browser or as a desktop program.

It comes with its own computer opponent that plays all three sides, multiplayer over the internet, optional fixes for units that get stuck, and touch and touchpad controls. Glasnost is still in development. The campaign is not playable yet, and some things are rough (see [What works and what doesn't yet](#what-works-and-what-doesnt-yet)).

## Choose your game files

The [Free Pack](docs/free-pack.md) has its own sides, units, sounds and maps. It's built into the browser game and you can generate it on desktop. The mod demos below use it. To play Yuri's Revenge, use your own installed copy. Glasnost includes none of that game's files.

You point Glasnost at your game folder, the one with the game's `.mix` archive files directly inside it. Glasnost reads those archives and nothing is uploaded anywhere. It never changes your game folder.

You can add an optional [local art pack](docs/art-packs.md) with glTF, GLB or OBJ vehicles and aircraft, or PNG, WebP and JPEG sprites and sidebar icons. The desktop and browser builds use the same folder layout. Existing installs work as they are.

## Play a mod

**Comic Boom** comes with the game and starts off. Choose **Mods → Comic Boom → Enable → Apply** to see a cartoon **BOOM!** over each visible vehicle loss. [Edit the animation](crates/app/examples/comic_boom/).

[Open the browser game](https://egeozcan.github.io/glasnost/play/) or [run this checkout locally](docs/game/mod-authoring.md#build-the-tools-and-the-demos). With the Free Pack ready, choose **Mods → Add ZIP**. Pick a download below and leave it zipped. Repeat **Add ZIP** to combine mods. Check the order, choose **Apply**, then open **Skirmish**.

**Try two together.** Add Frost and Ember and the [Second Wind Ability add-on](site/mods/Second-Wind-Ability.zip?raw=1). This gives you the Second Wind duel below. Switch the add-on off to play without the ability. **Mods → Turn all off → Apply** restores the base game and keeps the list for this session. [How load order works](docs/game/mod-packages.md#combine-mods).

| Download | First match | Editable source |
| --- | --- | --- |
| [Field Command ZIP](site/mods/Field-Command.zip?raw=1) | Earn 10 XP per enemy unit in a standard skirmish. Open **Upgrades** to buy faster tanks or cheaper infantry and armor. | [XP rewards and upgrades](crates/app/examples/field_command/) |
| [Frost and Ember ZIP](site/mods/Frost-and-Ember.zip?raw=1) | Choose **Frost** against **Ember** on **Mod Narrows**. Four vehicles each, different weapons, no bases. | [Two new armies and Charge AI](crates/app/examples/frost_and_ember/) |
| [Second Wind ZIP](site/mods/Second-Wind.zip?raw=1) | Play the same duel with a one-time repair and a temporary firepower boost when a vehicle survives a hit below half health. | [Gameplay Lua ability](crates/app/examples/second_wind/) |
| [Signal Reach ZIP](site/mods/Signal-Reach.zip?raw=1) | Start on **Mod Breakwater** with 14,500 credits and a twin-mast builder. Try **Choose map → Generate map** for **Mod Crosscurrent**. | [Base building, maps, graphics and AI](crates/app/examples/signal_reach/) |

**Try one change at a time.** Download [Opening Funds](site/mods/Opening-Funds.zip?raw=1) for 13,500 starting credits, [Lookout](site/mods/Lookout.zip?raw=1) for a Lua opponent, [Crosscurrent](site/mods/Crosscurrent.zip?raw=1) for a generator or [Breakwater](site/mods/Breakwater.zip?raw=1) for a fixed map. Each ZIP has just a manifest and one file.

**Play a mod together.** Only the host needs the ZIPs. Apply your selection, open **Multiplayer**, host a browser or relay room and choose to share your mods. Guests review the ordered list, sizes and Lua notices, then choose **Download and join**. The room uses these files temporarily. Everyone still needs the same build and compatible game data. [Sharing maps, scripts and files safely](docs/multiplayer.md#play-with-a-mod).

**Make your own.** [Edit your first mod](docs/game/mod-authoring.md#your-first-edit), [add a third country and army](docs/game/mod-authoring.md#add-a-third-country-and-army), [script an ability in Lua](docs/dev/lua-gameplay.md) or [build one component at a time](docs/game/mod-authoring.md#six-independent-recipes). The [package reference](docs/game/mod-packages.md) covers the manifest, limits and multiplayer.

**Using a coding agent?** Give it [the agent instructions](docs/game/mods-for-agents.md) for a copyable task, cross-platform build script, [manifest schema](data/schema/mod.schema.json) and automated skirmish checks. For a quick ZIP check from the repository root with Rust installed, run

```sh
cargo run --locked -q -p glasnost-app --example mod_tool -- check site/mods/Frost-and-Ember.zip
```

Use [`mod_tool pack`](docs/game/mod-authoring.md#pack-the-files) to build a ZIP from a folder. [Check several ZIPs](docs/game/mod-authoring.md#run-the-checker) in load order with `--mod`, set the match seed and duration, or [explain a rules field](docs/game/mod-authoring.md#explain-a-rules-field) to see which patch wins. Use **Mods → Replace ZIP** to try a rebuild in the same position.

## Play in your browser

Open **<https://egeozcan.github.io/glasnost/>** for the project landing page, Free Pack factions and battlefields reference, and documentation, then click **Play in Browser** (or go directly to `https://egeozcan.github.io/glasnost/play/`). It plays our own [free pack](docs/free-pack.md) right away, with nothing to install or pick. The first visit downloads about 55 MB, and later visits only what changed. To play with your own copy of the game there, click **Game folder** on the main menu.

You can also build the web version yourself and run it on your own computer. You need the same tools as for the desktop version: install Rust as described in [Play on your desktop](#play-on-your-desktop) and get the source code. Then, in the source folder:

```sh
cargo install wasm-bindgen-cli --version 0.2.129 --locked   # once
cargo xtask web --release --serve
```

When it says it is serving, open **http://127.0.0.1:8000/?mode=game** (the address without `?mode=game` shows a test pattern instead of the game).

1. Click **Game folder** on the main menu and pick your game folder. The browser reads the files where they are; nothing is copied off your computer.
2. Wait until **Skirmish** can be clicked, then start a game.

Sound starts with your first click or key press, since browsers only allow sound after you do something on the page. You pick the game folder again on each visit. To leave, close the tab: the browser version has no Quit button.

**Browsers.** You need a browser with WebGL2. Firefox and Chromium-based browsers are the ones we test. Safari is not tested for play.

## Play on your desktop

1. **Install Rust.** On Linux or macOS, run the installer from [rustup.rs](https://rustup.rs):

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

   On Windows, download and run `rustup-init.exe` from [rustup.rs](https://rustup.rs). The project picks its exact Rust version by itself the first time you build.

2. **Get the source code.**

   ```sh
   git clone https://github.com/egeozcan/glasnost.git
   cd glasnost
   ```

3. **On Linux, install the sound library's development package** (the game plays its sound through ALSA, which PipeWire and PulseAudio serve):

   ```sh
   sudo dnf install alsa-lib-devel      # Fedora
   sudo apt install libasound2-dev      # Debian and Ubuntu
   ```

   Windows and macOS need nothing extra.

4. **Start the game**, giving it your game folder in place of `GAME_FOLDER`:

   ```sh
   cargo run --release -p glasnost-platform-native -- --game --game-dir "GAME_FOLDER"
   ```

   The first build takes a while. After that, you can also start the built program directly: `target/release/glasnost --game --game-dir "GAME_FOLDER"`.

`--game-dir` is needed on the desktop. Without it, the **Game folder** button on the menu only tells you to start again with it.

**What is tested.** The desktop version is built and played on Linux, with sound and music on the system's default output device. Windows and macOS builds are untested. They should work, sound included, but nobody has tried them yet. If no sound device can be opened, the game runs silent, says why in its log, and, once a game has started, marks the volume rows in **Settings** "(no sound)". To build without sound, and without the sound library, add `--no-default-features` after `-p glasnost-platform-native`.

## Playing

**[Custom game rules](docs/game/rules-files.md).** Change a price, disable an attack, add a unit or replace all the gameplay rules. This works with your own Yuri's Revenge install and with the Free Pack. Add `--rules FILE.jsonc` to the desktop command or open the play page with `?rules=pick`. Use `--export-rules FILE.jsonc` on desktop to see the IDs and fields in your own game. Keep exports private.

**Skirmish.** From the main menu, **Skirmish** opens the setup screen:

- **Map:** any multiplayer map in your install with at least two start positions. **Choose map** (or a click on the preview) opens the map picker: type part of a name to search, filter by players, size, theater and preview, and sort by name, players or size. The picker shows each map's preview with its numbered start markers, and it remembers your search and filters.
- **Players:** each row is **You**, **AI** or **Closed**, with a country, colour, team and start position. You need at least two players, and no more than the map has start positions.
- **Credits**, starting **Units** and **Game speed**.
- **Options:** Short game, Superweapons, Crates, Build off ally and Redeploy.
- **Pathing and other fixes:** our own fixes for units that get stuck or give up, and a few visual glitches. It is on by default. Turn it off to play the original behaviour.

**Generate a map.** Choose **Skirmish → Choose map → Generate map**. Pick a design, size, theater and number of starts. Type a seed and choose **Preview**, or **Reroll** until you like the terrain. **Use map** keeps that layout for local play. Yuri's Revenge and the Free Pack each have a symmetric design and a chaotic one. All four run on desktop and in the browser. To make your own, see [Writing Lua map generators](docs/dev/lua-mapgen.md) and add `--lua-map my-map.lua` to your desktop game command.

**Deathmatch** is a local free-for-all under **Skirmish**. Choose connected land starts and turn **Deathmatch** on. Play against one or several computers or set every slot to AI to watch.

- Each player starts with 8,000 credits and a construction vehicle. Select it and press **D** to deploy. You have four game minutes under truce to build power, barracks and land factories and produce an army. There is no income. Map scripts are disabled. Stage units within ten cells of home and short of halfway to the nearest start.
- At **01:00** you see a one-time count of each opponent’s infantry and vehicles. Choose **Double infantry** or **Double vehicles** once. That line runs twice as fast for the rest of the minute at the same prices. Keep exits clear. The queue estimate assumes enough funds and room to deploy.
- At **00:00** all buildings, unused construction vehicles and unfinished queues disappear. The map opens up. Command your surviving units to eliminate the other armies. After five minutes of combat, overtime takes an increasing share of every unit’s maximum health every ten game seconds. The last army wins. If none survive, the match is a draw.

**The computer opponent** plays Allied, Soviet and Yuri with an installed game. It uses the same orders and visibility rules as a human player. In a regular skirmish, each AI row has a **Script** and a **Difficulty**. The starting choice is **Default** on **Normal**.

Choose **Lua** to play [Tide](crates/deterministic/ai/src/lua/tide.lua). It builds a base and scouts the starting spots shown on the map preview. To try your own strategy on desktop, copy Tide, edit the copy and start the game with `--game --lua-ai my-bot.lua`. Choose **Lua** for each AI that should run it. [Writing Lua opponents](docs/dev/lua-ai.md) covers the player view, orders, limits and a tournament you can run without game files.

For the [free pack](docs/free-pack.md), choose **[Raptor](docs/dev/ai-scripts.md#raptor)** under **Script**. It plays the Meridian Compact, Kiln Combine and Verdant Choir. With starting units it guards its miners, captures nearby oil pumps and attacks with infantry and artillery. With a lone construction vehicle it goes for an early infantry rush.

**Watch the computers play.** In **Skirmish**, change **You** to **AI**, leave at least two opposing computers in play and choose **Watch game**. This works in Deathmatch too. You start with the whole map revealed. Compare credits, units on the field, kills and losses in the sidebar. The coloured bars compare each army's unit count with the largest.

- Use the **wheel** over the map or **−** and **+** to zoom. Click the percentage to reset. Zooming out stops when the map fits, at 25%, or at the display's rendering limit. With touchpad scrolling enabled, a swipe still pans.
- Click a row or press **1**–**8** for a player's forces, power output and use, live points and production. **‹** and **›** cycle through active players. **0** returns to the overview at the current zoom.
- **Following** tracks where that computer is giving orders. Look for its marker on the map and radar. Pan, click the radar or inspect a unit to move freely. **Home** jumps to the player's base. **Follow** resumes tracking.
- **Player** shows the player's explored map. **Fog** dims explored ground outside current sight and hides enemies there. **All** reveals the whole map and keeps the profile open.
- **Tab** and **Shift+Tab** move between controls. **Space** activates one. Watching leaves every army under computer control.

**During a game,** **Escape** opens the options menu. There you can change the speed, open Settings, surrender or leave. A skirmish pauses while that menu is open or the game window is not in focus.

**The end screen** shows victory or defeat and, for each player, what they built, killed and lost, and a score.

**Settings** (from the main menu, or from the options menu outside network games) has sound effects, voices and music volume, scroll speed, captions for announcements, colour-blind house colours, name tips over units, touchpad scrolling, **Display scale** and **Interface size**, **Enhanced visuals**, **Sprite filter**, and the command keys. Settings are kept between sessions.

**Interface size** defaults to **Auto**. Menus and the sidebar grow with the window while the battlefield keeps its zoom. The setting shows the percentage in use. You can also pick a fixed size from 100% to 400%. If it gets too large for the window, the game uses the largest size that fits and restores your choice when there's room. **Display scale** adjusts the entire picture for your display's pixel density.

**Enhanced visuals** draws vehicles and aircraft with smoother shading, lights the battlefield in full colour and softens beams and flashes. **Sprite filter** smooths the edges of 2D art: **Sharp** at once, **xBRZ 2x** from the next game on. The filters need a **Display scale** of 2x or more to show. Both settings are off by default and change only the picture.

## Saves and replays

Open **Options → Save & replay** during a match. **Save game** writes a `.gsave` you can continue. **Export replay** writes a `.greplay` you can watch, including from the results screen. The browser requests a download. Check that you have the file before leaving.

Both actions offer **Include current mods**. Leave it off for a smaller file that references your ZIPs. Turn it on to share the complete enabled ZIPs, including scripts and unused files. Everyone still needs a compatible base game.

Choose **Saves & replays → Open file** on the main menu (**Files** on small screens). Review the map, players and mods. Use **Locate ZIP** to repair missing files. **Load game** starts paused. **Watch replay** opens either file at the start. Use **Space** to play, drag the timeline to jump and press **H** for shortcuts. Use **More** to navigate bookmarks or export an annotated copy.

For a multiplayer save, choose **Host from save**, invite players and assign the saved armies. You can leave a missing player's army idle. [Resuming a room](docs/multiplayer.md#resume-from-a-save) · [File compatibility and playback controls](docs/match-files.md)

## Controls

### Mouse

| Action | What it does |
|---|---|
| Left click | Select a unit or building. With units selected, give an order (move, attack, and so on). |
| Left drag | Select the units in a box |
| **Shift** + drag | Add to the selection |
| **Ctrl** + click | Force fire |
| **Alt** + click | Force move |
| Right click | Clear the selection, or cancel placing, selling, repairing or aiming |
| Right drag, or the pointer at the screen edge | Scroll the view |
| Wheel over the sidebar | Scroll the build icons |
| Left click on the radar | Jump the view there |

**Moving your base.** Select the MCV and click open ground to drive there. Click the selected MCV again or press **D** to deploy it. With **Redeploy** enabled, select the finished construction yard and click open ground once. The yard packs up and the MCV drives there, still selected.

**Aiming a superweapon.** Click its ready icon and point at the battlefield. Violet rings show the weapon's configured targeting range. Click to fire or right-click to cancel. A force shield needs a building belonging to you or an ally.

### Command bar

The bar below the battlefield follows your game's button list. Hover over a button to see its action, or use **Tab** to focus it and **Space** to activate it.

- Right-click a number or **Ctrl** + click it to assign the selection. Click to recall the group, **Shift** + click to add it, or **Alt** + click to centre on it.
- **Plan a route** starts planning. Click destinations on the map, then click the button again to send the route.
- **Attack-move**, when available, applies to the next battlefield click. You can also hold **Ctrl** + **Shift** while clicking.
- **Local beacon** marks a spot on your map and radar. Right-click the button to clear it. Other players cannot see this marker.

### Keys

You can change these on the settings screen (letters and digits only):

| Key | Action |
|---|---|
| S | Stop |
| X | Scatter |
| G | Guard |
| D | Deploy |
| C | Cheer |
| Z (hold) | Route mode: click to set a route, release to send it |
| T | Select units of the same type (tap again to reach further) |
| M, then P | Mark a moment, then save a pathing report (see [Reporting problems](#reporting-problems)) |
| N + digit | Make a control group in the browser, where Ctrl + digit may belong to the browser |

These are fixed:

| Key | Action |
|---|---|
| Escape | Options menu |
| Arrow keys | Scroll the view |
| Ctrl + digit | Make a control group |
| Digit | Select a control group; press it again quickly to centre the view on it |
| Shift + digit | Add a control group to the selection |
| Alt + digit | Select a control group and centre the view on it |
| Delete | Delete the selected route point |
| Enter | Chat (network games) |

Every menu and the sidebar also work from the keyboard alone (Tab, the arrows, Enter, Space and Page Up/Down). The settings screen lists those keys too. The details are in [Accessibility](docs/development.md#accessibility-m8-step-c3).

### Touch screens and touchpads

- **Touch:** drag one finger to move the view, or to scroll the build icons on the sidebar. Tap to click. Tap with two fingers to right-click.
- **Touchpad:** swipe with two fingers to move the view or scroll the build icons. This is on by default; turn it off with **Touchpad scrolling** in the settings.
- In the desktop version on Windows, and on Linux under X11, a touchpad swipe only scrolls the build icons. It does not move the view. Tablets have not been tried.

## Multiplayer

### Browser rooms

Open **Multiplayer → Host in browser**. If **Create room code** is available, share the eight characters privately with one friend. They choose **Join by invite**, enter the code and select **Join**. The code expires after three minutes.

You can always choose **Create invite** and send the link privately. Your friend opens it, chooses **Join by invite → Create reply**, and sends the reply back. Paste it and choose **Connect**. Once everyone is **Ready**, choose **Start game**. No server setup is needed.

Keep the host tab open and active. Leaving ends the room, and browser rooms have no reconnect. On different networks, both players can opt into STUN before making the invite and reply. Some networks need TURN or a relay. See [browser rooms](docs/multiplayer.md#browser-rooms) for additional players, privacy and optional short codes.

### Relay rooms

A relay supports desktop players and reconnects. One person runs a small server program, which needs no copy of the game.

1. **Everyone uses the same version.** Build from the same commit of the source, with no local changes. Use the same game files too. The lobby turns away a player whose version, rules or map differ, and tells you why.
2. **One person runs the relay:**

   ```sh
   cargo run --release -p glasnost-relay -- --listen 0.0.0.0:8787
   ```

   On its own, without `--listen`, the relay accepts only players on the same computer. For players outside your home network, open TCP port 8787 on your router and firewall.
3. **Point the game at the relay.** On the desktop, add `--relay ws://HOST:8787/` to the game's command line, or type the address into the **Relay** field of the Multiplayer screen. In the browser, add `&relay=ws://HOST:8787/` to the page address. `HOST` is the relay machine's address. A page served over `https://` needs a `wss://` relay.
4. **Host:** main menu, **Multiplayer**, type your name, click **Host**. Tell the others the eight-character room code. Pick the map, and set each row to **Open** (for a person), **AI** or **Closed**.
5. **Join:** **Multiplayer**, your name, the room code, **Join**. Set your own country, colour, team and start, then click **Ready**.
6. The host clicks **Start game**.

Press Enter to chat. Nobody can pause a network game, but any player can change its speed in the options menu. If your connection drops, you have 60 seconds of game time (by default) to click **Reconnect** on the Multiplayer screen, even after restarting the game. After that, your side surrenders.

The full guide covers putting the relay on the internet, browser players, direct connections between players, and what each message means: [docs/multiplayer.md](docs/multiplayer.md).

## Reporting problems

When you report a bug, say what you did and what you expected. Also give the **build id** shown at the foot of the Multiplayer screen, which names the exact version you run.

**A unit took a strange route or got stuck?** Press **M** as it happens, then **P** within 20 seconds. This saves a *pathing report* covering the last 20 seconds. The desktop version writes it to `path-reports/` in the folder you started the game from. The browser downloads it. Keep the file and say in your report that you have it. It holds a save of your game, so don't post it publicly or commit it.

**"Desync" in a network game?** Each player's game saves a report by itself, to `desync-reports/` (or as a download in the browser). Keep the files and say in your report that you have them; like pathing reports, they hold a save of your game. See [docs/multiplayer.md](docs/multiplayer.md#6-reports-desyncs).

## What works and what doesn't yet

**Works:**

- Skirmish against our computer opponent, or several of them, on the multiplayer maps of your install. All three sides are playable, with their units, buildings and superweapons. This includes air and naval units, garrisons, engineers and spies, tech buildings, crates, mind control and the rest of the Yuri side's specials.
- Network games with friends and computer players, chat, and reconnecting after a drop.
- Watching an all-computer game, making manual saves, resuming saved rooms and watching exported replays.
- Settings and accessibility options: captions, colour-blind colours, keyboard-only menus and sidebar.
- Sound, announcements and music, in the browser and on the desktop.
- The right size on high-resolution (2x) screens: the game is drawn at your display's scale and stays sharp, so a HiDPI laptop or a browser on a 2x screen shows the same area as an ordinary screen (**Display scale** in the settings: Auto, 1x, 2x or 3x).

**Not yet:**

- The campaign is not playable.
- Windows and macOS desktop builds are untested.
- The browser asks for your game folder on every visit.
- Zoom is limited to Watch mode and replays.
- Big late-game battles can stutter, especially in the browser.
- Some things look or play differently from the original. The sidebar has our own layout, and some fights don't yet end the way they do in the original. We are still working on these.
- On the desktop, the window does not respond for a few seconds while a map loads.

## FAQ

**Does Glasnost include any part of the game?** No. You need your own copy, and Glasnost reads it on your machine.

**Does it change my game folder?** No. Settings are kept in your user settings folder (on Linux `~/.config/glasnost/settings.txt`), or in the browser's storage. Reports are saved in the folder you started the game from.

**Can I play against people using the original game?** No. Glasnost's multiplayer only connects Glasnost players.

**Do mods work?** Desktop and web support [Glasnost mod packages](docs/game/mod-packages.md). Make one with a `mod.json` manifest at the root of a ZIP. Loose game data, replacement MIX archives and native extensions from other engines are outside this format.

**Is it on phones and tablets?** Touch controls work in the browser, but no tablet or phone has been tried.

**How is the engine written without the original game's code?** From written behaviour specs and measurements of the game, which a separate spec side prepares. See [How Glasnost is made (clean room)](#how-glasnost-is-made-clean-room).

## How Glasnost is made (clean room)

The engine is written without looking at the original game's program code. The project describes its method as a documented two-team process, and makes no claim to be a certified clean room. This is a summary; the full rules are in [PROVENANCE.md](PROVENANCE.md).

### Who does what

- **The spec side** studies the original game and writes behaviour specs: plain-language descriptions of what the game does, organised by game topic (combat, movement, production and so on). It works in a separate, private workspace that is never published.
- **The implementation side** writes the engine, working only from approved specs in [`spec/`](spec/README.md), measurement records in [`measurements/`](measurements/README.md) and this repository's own code.
- **The project lead** owns the specs, runs the measurements on the original game, and reviews and approves the work, but writes no engine code.

The spec writer, the scrub reviewer and the implementers are AI sessions, each bound by its role's reading rules. Future human contributors work under the implementation side's rules and state any earlier exposure to the sources that side may not read.

### What passes between the sides

- **Specs, after the scrub.** An automated check rejects hexadecimal numbers, code-like syntax and names taken from the original program or from the YRpp, Ares and Phobos projects named below. A fresh AI session with no access to the spec workspace then rewrites anything code-shaped into prose and rejects drafts that fail. Last, the lead reads and approves the spec. Only the draft text moves on; the spec side's raw notes stay in its workspace.
- **What a spec may say.** A spec describes what the game does, not how the original program is built: two different correct implementations must both satisfy it. Specs carry no stock rules values; they name a value by its role, such as "the weapon's reload time".
- **Measurement records** from the stock, unmodified game: win rates, times, tick counts, credits, unit counts, positions. Only these observations cross, never the scripts, configuration or notes that produced them. When a spec and a measurement disagree, the measurement wins and the spec goes back for revision.
- **Questions** go the other way only as written spec requests in [`spec/requests/`](spec/requests/README.md). An implementer who finds a spec missing, unclear or contradictory files a request and stops, rather than guessing or working from memory.

### What each side may read

- The spec side may study the stock game program and its decompilation, the YRpp, Ares and Phobos projects and their documentation, ModEnc, OpenRA, XCC and the lead's earlier modding repository.
- The implementation side never disassembles or decompiles the game, and never reads the spec workspace, the lead's earlier modding repository, YRpp, Ares, Phobos or ModEnc. It may read public file-format documentation, and OpenRA and XCC source code (GPL-3) for file formats and loaders. Code adapted from them keeps its copyright notice and names its origin.
- Neither side may use the Chrono Divide client or decompiled browser ports of the game.

The full table is in [PROVENANCE.md, section 1](PROVENANCE.md#1-roles).

### How the rules are checked

- **Citations.** Every behavioural constant, formula, ordering rule and quirk switch in the simulation code carries a comment naming the spec (`S-xxxx`) or measurement (`M-xxxx`) it comes from, and tests cite the same IDs. CI rejects uncited constants in the simulation crates and IDs that do not exist in `spec/` or `measurements/`. Instructions to implementers cite IDs too, and reviews judge code against tests and behaviour, not against memory of the original.
- **No game data.** Source, tests, fixtures, CI caches, release artifacts, screenshots and logs carry no EA data and no stock rules values. Tests use synthetic data the project makes itself. Tests that need a real install are opt-in, stay on the contributor's machine and never run in CI.
- **Sign-off.** Every commit carries a [DCO](https://developercertificate.org/) sign-off. AI-assisted commits keep the tool's attribution line, and the human who reviewed and accepted the change signs off.
- **Tool settings.** The implementer sessions' settings deny file access to the spec workspace, the scrub staging folders and the lead's modding repository, along with common disassembler commands and the documentation sites of those projects and ModEnc. File denies are the main guard. Command denies are best-effort, and a web deny cannot block a single GitHub repository, so implementers must also follow the written reading rules.
- **Incidents.** If forbidden material reaches the repository (an identifier or address from the program, decompiler output, code-shaped spec text, a stock rules value, game data, or a session that read a forbidden source), work that builds on it stops. The commits are reverted, and public history is rewritten to remove them where practical. A spec that carried the material goes back through the scrub, a fresh session that has not seen it rewrites the affected code, and the incident is logged in `spec/incidents/`. See [PROVENANCE.md, section 8](PROVENANCE.md#8-incidents).

### What the repository contains

It holds the engine's source code, the approved specs, the measurement records and synthetic test data. It holds no game files or pieces of them (archives, graphics, sounds, maps, string tables, rules files), no stock rules values and no install paths. When a measured value is itself a stock rules value, the record keeps the scenario, the method and the relation it confirms, and the value stays in a local-only file. Glasnost reads the game data from your own install, on your machine.

## For contributors

Glasnost has one unusual rule. Behaviour is implemented only from written behaviour specs in [`spec/`](spec/README.md) and measurement records in [`measurements/`](measurements/README.md), never from the original game's code. [How Glasnost is made](#how-glasnost-is-made-clean-room) explains the process, and [PROVENANCE.md](PROVENANCE.md) has the full rules, including what contributors may and may not read.

The code is GPL-3.0-or-later. Every commit needs a DCO sign-off (`git commit -s`). Start with [CONTRIBUTING.md](CONTRIBUTING.md), then [PLAN.md](PLAN.md) for the architecture and milestones, and [docs/development.md](docs/development.md) for the workspace, checks and CI.

```sh
cargo test --workspace   # tests
cargo xtask check        # repository checks: dependency rule, determinism, citations, no game data
```

## Disclaimer

This is an unofficial fan project. It is not affiliated with, endorsed by or supported by Electronic Arts Inc. Command & Conquer, Red Alert and Yuri's Revenge are trademarks of Electronic Arts Inc. They are used here only to describe compatibility.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
