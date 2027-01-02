# Saving a game and watching a replay

Open **Options → Save & replay** in the game. A skirmish pauses. An online match continues behind the panel, including while you choose a file. Check the tick in the confirmation. The match includes orders the simulation has accepted, even if they are due on the next step. Online orders still in transit have to be given again.

| I want to… | Choose |
| --- | --- |
| Continue later | **Save game** for a `.gsave` |
| Share play so far | **Export replay** for a `.greplay` |
| Keep the whole game, including its final score | **Export replay** on the results screen |
| Open either file | Main menu → **Saves & replays** (**Files** on small screens) → **Open file** |
| Replace a local game | **Options → Save & replay → Load file**. Choose **Save first** to keep the current game. |
| Play a multiplayer save | [Host from save](multiplayer.md#resume-from-a-save) and invite players to a new room |
| Watch without controlling an army | **Watch replay** on either file |

On desktop, choose a destination in the system dialog. On the web, the game requests a download. Check your downloads before closing the tab or choosing **Continue**. Browsers cannot tell the game whether you kept a download.

A local **Load game** opens paused. Choose **Resume** to play. The game restores the orders, units, production, computer opponents, clock and speed. It keeps the view centre, selection and control groups where possible, using today's screen and interface settings. Watch games stay in Watch mode. You can save again or export a replay back to the original opening.

## Take mods with you

**Include current mods** applies to both file types. Each new prompt, including **Save first** and unsaved bookmarks, starts with references only. A reference records the name, size, script declarations and fingerprint of each enabled mod in order. With the box checked, the file also contains the complete ZIPs used by that match. That includes extra files, scripts and overridden content. This works even when the mods came from a room you joined.

Only share files you have permission to distribute. Match files reveal the full battlefield, player names and orders. A local save can also include your camera, selection and groups. Replay exports and new rooms omit these private controls. Keep them private during competitive play. A finished generated layout travels with the game. An installed map needs the matching game folder. A packaged map comes from its mod. The game never bundles the base install, disabled packages, standalone rules or AI source, room code, reconnect ticket or chat.

Read the list and the Lua notices before continuing. Opening a match uses a temporary selection. When you return to the menu your own mod list, order and enabled flags are unchanged.

**[Mod options](game/mod-packages.md#choose-mod-options) travel with both file types**, even with references only. The game uses the recorded choices on load, replay, seek and multiplayer resume. Your local preferences stay unchanged. A private room keeps options off when resumed, even if its rules came from a mod with options.

Keep the ZIP that declared each setting, including a generator whose finished map is already in the file. Even **Try load**, **Try replay** and **Try host** need matching option owners, keys and types, and every recorded value must still be legal. A new default cannot fill a gap. If a replacement adds an option, removes a choice you used or changes the step so your value is unreachable, locate the original ZIP.

| What the review shows | What to do |
| --- | --- |
| **Local** | The exact ZIP is already in your library. It can be disabled or in another position. |
| **In use** | Your open game already has this exact ZIP. A new load can reuse it without installing it. |
| **Included** | The ZIP is in the file. Only allow scripts from sources you trust. |
| **Missing** or **Changed** | Use **Locate ZIP** for each missing item. A wrong pick leaves the previously matched items in place. |
| An included ZIP cannot be opened | The game skips that ZIP and asks you to review the list again. Use **Locate ZIP**, select a compatible local version or try without it. **Retry included** restores skipped inclusions without replacements, for example after freeing space. |
| A local replacement is incompatible | **Skip changed ZIP** omits that version. With several changes, use **Choose versions** to select each one. You can often skip a map generator when the finished layout is included. |
| A manually chosen version takes up the last free slot | Skip that version, then choose **Forget skipped** to release unused picks and try another ZIP. This keeps the other selections and leaves installed mods alone. |
| The original ZIP is unavailable | **Try load**, **Try replay** or **Try host** with the files shown. For a renamed package, choose **Add mod ZIP → Place added ZIP** and pick the original position. A repack or cosmetic change may work if the actual map, simulation rules and programs still agree. |
| No mod list | For older files, **Use enabled mods** to preview your current selection, or choose **Add mod ZIP** for each package. Check their order before opening. |
| Missing map | Use **Add mod ZIP** for a package containing the map. **Undo add** removes the last extra package. For an installed map, choose the original game folder and reopen the file. |
| Different rules or AI | Use the original mod versions or supply the listed local `--rules` or `--lua-ai` files when starting the game. |
| Corrupt file or cancelled load | The current game stays open. Use another copy if the order history itself is damaged. |

Added ZIPs load last by default. To preserve the order of overrides, place each renamed ZIP before adding the next one. Pick a missing or skipped position and review the **Using instead** line. **Move to end** returns the last addition to the end of the list. **Undo add** removes it. Locating the original or choosing its local version again removes its replacement.

## Watching

Playback starts paused. Click **Play**, drag or tap the timeline, or open **More**. The timeline previews the time under the pointer. Releasing commits one jump. In the file preview, **Played** shows the active play clock that a save restores. **Replay time** uses the opening pace for the entire recording, so a ten-second jump always covers the same number of ticks. The tick label gives the exact position. Changing playback speed leaves recorded commands alone. **Unverified** and **Recovered copy** stay visible while you play, seek or add bookmarks. **State verified** only appears at a matching final frame.

| Key | Action |
| --- | --- |
| **Space** | Play, pause or play again at the end |
| **S**, **F** | Slow down or speed up, from ¼× through 8× |
| **A**, **D** | Step back or ahead one simulation tick |
| **J**, **L** | Jump back or ahead ten seconds |
| **Page Up**, **Page Down** | First or final frame |
| **B** | Set or remove a bookmark at the playhead |
| **N**, **M** | Previous or next bookmark |
| **1** to **8**, **0** | Inspect a player or return to the overview |
| **Arrows** | Pan the camera |
| **Tab**, **Shift+Tab**, **Enter** | Navigate and activate Watch sidebar controls |
| **H**, **Esc** | Show help, go back, cancel a seek or open Options |

On a short screen the player **List** can leave room only for play or pause and the current status. Choose **Hide** to bring back the full controls.

You can also pan by holding the right mouse button and dragging, or by moving the pointer to a screen edge. Camera controls work while paused. Zoom with the wheel or sidebar. **Follow** tracks activity. **Home** in the sidebar returns to the selected base. **All** shows the map, **Player** shows the selected player's exploration and **Fog** limits current vision. You can inspect units and compare production and resources. A seek rebuilds the simulation and refreshes the map. Cosmetic trails and earlier sound effects are skipped.

A recording of the opening alone shows its verification result immediately. You can inspect and export it. The viewer stays on the final frame of a longer recording. **Again** plays from the opening. Use **More → Export** to keep up to 128 bookmarks in a new copy of the full recording. The preview warns if a file has more bookmarks than this reader can keep. The first 128 distinct positions in time order are retained.

**Exit replay** and a normal desktop window close warn about unexported bookmarks. You can export, discard changes or go back to the replay. On the web, export changes before closing or reloading the browser tab.

## Which files will open?

- Glasnost checks file capabilities separately from the writer's build. A compatible save can load even when the build label differs. A current snapshot with an exact state match resumes without replaying the opening.
- If the snapshot is missing, damaged or from an older layout, the client tries to rebuild from the initial setup and ordered inputs. This takes longer. You can cancel it. A matching full game hash allows exact continuation.
- A different binary layout can change the full hash. A match on the portable checks alone offers a **recovered local copy**. Some details, including hidden AI memory, cannot be confirmed. Re-saving keeps that distinction. Only an exact multiplayer save can start a room. Everyone in the new room must use the same current build.
- When the state cannot be verified, try **Watch replay** or use the originating build. If this build rejects a recorded order or reaches the outcome too soon, playback stops and the recording stays **Unverified**, even if you jump to another point or export a copy. Unknown required features or incompatible rules and scripts need a compatible reader or the original inputs.
- The previous headless `.replay` format (228) works for compatible setups on a resolvable installed map. Check the map name before continuing. An old `install map N` points into the complete original listing, including maps hidden in the skirmish picker. Re-exported copies find the map by its fingerprint, even outside the lobby list. These recordings lack a final state hash and remain unverified on re-export. For a custom Lua tournament opponent, supply its original `--lua-ai` on desktop or add a mod with the matching program. The viewer checks the built-in strategy first. Synthetic tool scenarios still need the headless tools.
- Diagnostic reports (`.gpath` and `.gdsync`) and other games' files have their own formats. This is the first player-facing Glasnost match file format.

## Maintenance notes

Both extensions use the same envelope. An eight-byte `GLASMCH\0` magic and a little-endian 32-bit JSON length precede a 32-byte SHA-256 of that JSON, the JSON itself and the listed binary parts in order. Parts have their own sizes and SHA-256 digests. These checks detect damage. They do not authenticate the author.

The manifest carries the writer format, minimum reader, required features, core and parts. The v2 writer declares `journal-v1`. Its contract includes named setup and order fields, the opening seed, map identity, layers, ordered input identifiers, completed ticks, order sequence, speed and verification evidence. Keep those names stable across engine changes. When evolving a required field, add an explicit migration or require a new reader. Add a frozen fixture independently of the current writer. The v1 draft fixture exercises the old `recording` and `setup.speed` names and missing optional fields. Additive metadata and unknown optional parts can be skipped. The preview lists each distinct warning, including unrecognized fields in the manifest, core and saved view. Saving a new copy drops those fields.

A snapshot is a complete engine save. A checkpoint omits the growing order history and records a tick and exact order prefix length. Restoring it attaches that prefix to the single checked journal. This handles pending orders and additional orders accepted at the same tick after a load. An end-of-game tick can freeze the world clock one tick short of the count of completed steps. The score calculation runs once. Each compressed binary frame is a little-endian 32-bit plain length followed by a single zlib stream. Uncompressed frames remain readable. Mod ZIPs travel unchanged.

If the manifest is close to its size limit, the writer drops optional seek points to make room for the order history. The viewer fills gaps in the seek index while playing or jumping ahead. Re-exporting an older replay saves the new points. The optional `checkpoint_formats` field identifies their binary layout independently of the original `formats` field. A missing field means the seek points use the snapshot layout. An unknown or unreadable seek point format produces a warning and the viewer builds new points from the journal. The original verification evidence stays unchanged.

The optional receipt v1 hashes an explicitly ordered projection of tick counts, game speed, RNG draw count, player economy, outcomes, pending orders, object identity, state, production, projectile count and the slot and tick of each gameplay script fault. The full hash covers more, including AI state. An equal receipt can only offer recovery after a representation change.

| Resource | Reader limit |
| --- | --- |
| File and JSON manifest | 184 MiB overall, 16 MiB manifest |
| Match | 100 million ticks, 250,000 accepted orders, also subject to the manifest limit |
| Snapshot | 64 MiB uncompressed |
| Sparse seek index | 128 positions, 32 MiB retained, each expanded frame at most 32 MiB |
| Recent playback positions | 16 positions, 12 MiB, plus a separate opening |
| Shared inputs | Up to eight ZIPs totalling 64 MiB, plus a finished layout up to 4 MiB |

Missing mods and skipped local versions leave slots free when you add replacements. The match selection and the ZIPs you pick manually must each fit the library limits. A manually picked ZIP still uses memory while switched off so you can select it again.

A saved-room offer on protocol 22 binds the frozen setup, seed, original names, speed, absolute tick, state hash and files. Only the checked save, ZIPs and layout travel. The new connection begins at frame zero. An idle seat stays a human army in the simulation but contributes no lockstep input (idle seats are forbidden in co-op campaign saves). Rejoin checks use the saved tick plus the new room's relative frame count. A large snapshot also needs room for reconnect history.

### Mod option compatibility

* A `GLASMCH` manifest requires `mod-options-v1` exactly when the journal has nonempty `mod_options` or the multiplayer roster records an `option_source`. Older readers reject that required feature. An absent field in an older journal means no choices. Never infer them from today's mods.
* `Shared` requires the same nonempty [canonical values](dev/multiplayer.md#mod-options) in the roster setup and journal, even without gameplay scripts. With this source, `option_layout_selected` must agree with the presence of the finished generated layout. `LocalRulesOnly` records a private match using option-capable ZIPs with empty choices and shared scripts off. A network roster without a source cannot acquire option-bearing mods on restore. Local and raw replays check the journal directly against the resolved mods.
* In postcard, bit 28 (`OPTIONS_BIT`) of the serialized `Replay` version signals a mandatory nonempty list after `ticks`. The enclosing AI game header marks the same extension independently with bit 28. Both are separate from `World` save bit 28 (`MOD_HUD_BIT`), which lives only on the simulation world header. A mismatch fails decoding. Named JSON journals omit the binary marker. Games without options keep the six-field binary replay, replay identity and state hashes unchanged.
* Nonempty values contribute to replay identity and game state hashes from the opening, independently of script activation. Snapshots and checkpoints must agree with the journal. Recovery from the journal still requires matching inputs, even when the portable receipt agrees. Multiplayer resume requires an exact save.

### Campaign match files, raw mission replays, and compact checkpoints

* **Required feature and header bit 27 (`MISSION_BIT`):** A `GLASMCH` manifest declares required feature `"campaign-v1"` (composing with `"journal-v1"` and `"mod-options-v1"`) if and only if the match is bound to a scripted campaign mission (`MissionKey`). In binary postcard encoding, bit 27 (`MISSION_BIT = 1 << 27`) on the `Replay` version header signals the mandatory `MissionKey` suffix after any `#629` option suffix, and bit 27 on the enclosing AI `Game` header (`GAME_FORMAT_VERSION = 212`) is required iff `Replay::mission` is present (no `World` format bit is added). Named JSON journals encode `mission` as an optional field, omitted when absent. Non-campaign byte layouts and hashes are unchanged.
* **`Origin::Disputed`:** A diagnostic replay exported from a disputed or unconfirmed co-op campaign run carries explicit `Origin::Disputed` provenance. `Origin::Disputed` is ordered strictly above `Origin::Unverified` so verification (`Core::verify`, `Playback::failed`, and manifest reads) can never downgrade it or upgrade it to `Exact` or `Recovered`. Disputed files are rejected for `Kind::Save` and for non-campaign matches, remain strictly read-only (no `Load game`, no `Host from save`, no campaign progression), and still require exact verified inputs.
* **Raw mission replay staging:** A raw binary `.replay` file carrying bit 27 (`MissionKey`) enters an explicit read-only path selected strictly by a decoder-owned `raw_source` marker (never user metadata). In Dependencies review, the client stages an ordered local list of shared-eligible ZIPs (pre-suggested from the active shared projection or located manually) and requires exact `owner_zip_sha256`, `shared_inputs_digest`, direct owner map resolution, fixed campaign layers, options, and reconstructed `GameSetup`/replay identity before execution. `Try available`, alternate map/hash lookup, loose `--rules`/`--lua-ai`, private scripts-off mode, live resume, hosting, raw-to-framed re-export, and campaign progression are all disallowed; raw mission replays stay `Origin::Unverified` for view and seek only.
* **Compact mission checkpoints (`GMCP`):** Mission-bound seek checkpoints use a private versioned binary envelope (`b"GMCP"`, version `1`, fixed 49-byte header carrying 8-byte LE journal prefix count, 32-byte expected mission state hash, and 4-byte length-delimited private body without a standalone `SavedGame` header or journal vector). Full-save decoders (including `restore_snapshot`) reject `GMCP` data even at zero orders. Only `Game::restore_checkpoint` on a mission-bound game consumes `GMCP`: it verifies exact prefix count, validated replay identity, ordered journal prefix (including same-tick splits), derived human-surrender mask/digest, and resulting state hash before returning a `Game`. `capture::Ring::bundle` materializes a validated full campaign save via `Snapshot::restore` and `Game::save` even at prefix zero.

### Reproduce the timing probe

With the Rust and browser tools from the development guide installed, run the following from the workspace root. The optional artifacts are synthetic Free Pack matches. The test validates hashes and work counts without gating on wall-clock time.

```sh
cargo xtask site
mkdir -p target/match-probe
export GLASNOST_FREE_PACK="$PWD/target/free-pack"
export GLASNOST_MATCH_SCREENS="$PWD/target/match-probe"
cargo test --locked --release -p glasnost-app --lib indexed_seeking_across -- --ignored --nocapture
cargo test --locked --release -p glasnost-app --lib prepare_a_large_saved_room -- --ignored --nocapture
node web-tests/records.mjs --long "$GLASNOST_MATCH_SCREENS"
node web-tests/browser-rooms.mjs --mods --resume
```

The native probe uses seed 193, Signal Reach and an additional defensive Lua AI. It saves after 6,000 ticks, loads in a fresh client, continues to 12,000 ticks and exports. It checks the original state before the save and at the end, compares indexed seeks with rebuilding from tick zero and reports process high-water memory on Linux. The browser test reads the native files, samples animation-frame gaps and reports WebAssembly linear memory and JavaScript heap separately. Browser timings include input dispatch and waiting for the displayed frame. File dialog latency is measured separately.

The saved-room probe adds 200,000 synthetic orders to a scripted multiplayer match and checks the final state and tick in the share offer. It reports the time spent restoring and preparing the files on the desktop loader separately from processing the results on the main thread. It excludes network latency. In the browser, preparation yields between capture, encoding and checksum work. Each capture or compression pass can still take a frame or more.

### One sample run

These are observations from Linux x86-64 using Rust 1.99 release builds and headless Chromium 153 with software WebGL2. The match had two small ZIPs, a defensive AI and one repeated command every ten ticks after tick 100. Heavy battles, larger maps, slower disks and large mod collections can take longer. The 6,000-tick save was 448 KiB with nine checkpoints. The 12,000-tick replay was 806 KiB with 19 checkpoints and 1,190 orders. The longest gap was 625 ticks.

| Native operation | Time |
| --- | ---: |
| Capture and encode a save | 4.8 ms |
| Capture and encode a replay | 5.7 ms |
| Read and check each file already in memory | 0.6 ms |
| Restore and verify a snapshot with the map ready | 23 ms |
| Load from the review screen in a fresh client, including mod and map preparation | 213 ms |
| Open the replay from the review screen | 184 ms |
| Rebuild the final frame from the opening | 530 ms |
| First jump to the end, simulating 375 ticks | 48 ms |
| Jump back past the save to tick 4,813, simulating 438 ticks | 44 ms |
| Two jumps between cached positions, zero simulated ticks | 33 ms |
| One step forward and one back | 17 ms |

Capture, in-memory read, snapshot restore and cached operations are medians of five runs. The other timings are single measurements with a fresh client or a previously unvisited destination. Native times exclude file dialogs and disk operations. The benchmark process peaked at 219 MiB resident.

In Chromium, choosing a file took 67–82 ms before the automated selection. Reading the save took 175 ms and loading it took another 1.52 s, close to the 1.43 s needed to start a new map. Downloading a new copy took 145 ms. Reading the replay took 126 ms and opening it took another 1.42 s. The first jump to the end took 255 ms and scrubbing back past the save took 126 ms. Repeated jumps took 63–139 ms. These timings include browser and test harness overhead.

The largest sampled frame gaps were 16 ms at idle, 43 ms saving, 157 ms loading and 62 ms jumping. Mod and map preparation and individual checkpoint restores can still delay frames on the web. The long replay used up to 149 MiB of WebAssembly linear memory in the sample. This excludes browser graphics and other process memory.
