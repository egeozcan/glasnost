//! Native desktop entry point (winit + wgpu: Vulkan, Metal, DX12 or GL).
//!
//! **Milestone M0**: runs the palette-quad demo. Later milestones add the
//! file-system importer and the game itself; the shell lives in `glasnost-app`
//! and is shared with the web build.
//!
//! Usage: `glasnost [--game [--dummy] [--mod FILE.zip]... [--mod-dir DIR]... [--lua-ai FILE] [--lua-map FILE] [--rules FILE]... [--check-rules] [--export-rules FILE] [--map NAME] | --viewer [--map NAME]] [--game-dir DIR] [--relay URL] [--relay-only] [--ice URL] [--backend auto|gl|vulkan] [--frames N]`.
//! `--dummy` starts the skirmish setup with our own *Dummy mode* on (#439,
//! a testing tool: no computer attacks the person, who has no shroud).
//! With `--game`, the game client (M5b: menu, skirmish setup, a game against
//! the AI, end screen), reading the install in `DIR`. With `--viewer`, the
//! asset viewer (optionally mounting `DIR` at start, and opening the map
//! viewer on the first map whose name contains `NAME`). Without either, the
//! M0 palette-quad demo. `--relay URL` fills the multiplayer screen's relay
//! address (default `ws://127.0.0.1:8787/`, the relay binary's own).
//! **M9 N7**: network games try direct links between the peers;
//! `--relay-only` keeps them on the relay, and `--ice URL` (repeatable)
//! names a STUN or TURN server (none by default).
//!
//! In a debug build only, `GLASNOST_PERTURB` makes the game client a test
//! client (M9 N4): it names another build, so it plays only with other
//! test clients, and with a value such as `credits:300:0:100` (house 0's
//! credits +100 before tick 300) or `health:300:5:-1` (object 5's health)
//! it changes its own game to force a desync; `none` changes nothing.
//!
//! **M8 step C4**: `--game --bench SPEC` runs the performance benchmark
//! (`glasnost_app::game::bench`) in the game window and closes when it is
//! done; with `--offscreen` it draws without a window. `SPEC` is `default`
//! or words such as `map=2,late=18000,frames=600`. The outputs go to
//! `local-lane/m8/c4/` under the working directory.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use glasnost_app::game::mod_package::ModInput;
    use glasnost_app::{DemoOptions, GameOptions, ViewerOptions};
    use std::process::ExitCode;

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn"),
    )
    .init();

    let mut options = DemoOptions::default();
    let mut viewer = false;
    let mut game = false;
    let mut game_dir = None;
    let mut open_map = None;
    let mut relay = None;
    let mut relay_only = false;
    let mut ice: Vec<String> = Vec::new();
    let mut bench = None;
    let mut offscreen = false;
    let mut dummy = false;
    let mut lua_ai = None;
    let mut lua_map = None;
    let mut mod_inputs = Vec::new();
    let mut mod_url = None;
    let mut mod_sha256 = None;
    let mut catalog_url = None;
    let mut rules = Vec::new();
    let mut check = false;
    let mut export = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        // A missing value must not swallow a following command such as
        // --check-rules and send a headless invocation into the window.
        let mut value = |name: &str| {
            let local_path = matches!(name, "--rules" | "--export-rules" | "--mod" | "--mod-dir");
            args.next()
                .filter(|v| !v.is_empty() && !v.starts_with("--") && v != "-h")
                .filter(|v| !local_path || !v.starts_with('-'))
                .ok_or_else(|| format!("{name} needs a value"))
        };
        let parsed = match arg.as_str() {
            "--backend" => value("--backend").and_then(|v| v.parse().map(|b| options.backend = b)),
            "--frames" => value("--frames").and_then(|v| {
                v.parse()
                    .map(|n| options.exit_after_frames = Some(n))
                    .map_err(|e| format!("--frames: {e}"))
            }),
            "--viewer" => {
                viewer = true;
                Ok(())
            }
            "--game" => {
                game = true;
                Ok(())
            }
            // design: #439 (the skirmish setup starts with dummy mode on)
            "--dummy" => {
                dummy = true;
                Ok(())
            }
            "--game-dir" => value("--game-dir").map(|v| game_dir = Some(v)),
            "--mod" => value("--mod").map(|v| mod_inputs.push(ModInput::Zip(v.into()))),
            "--mod-dir" => value("--mod-dir").map(|v| mod_inputs.push(ModInput::Dir(v.into()))),
            "--mod-url" => value("--mod-url").map(|v| mod_url = Some(v)),
            "--mod-sha256" => value("--mod-sha256").map(|v| mod_sha256 = Some(v)),
            "--catalog-url" => value("--catalog-url").map(|v| catalog_url = Some(v)),
            "--lua-map" => value("--lua-map").map(|v| lua_map = Some(v)),
            "--lua-ai" => value("--lua-ai").map(|v| lua_ai = Some(v)),
            "--check-rules" => {
                check = true;
                Ok(())
            }
            "--export-rules" if export.is_some() => {
                Err("choose one --export-rules destination".into())
            }
            "--rules" | "--export-rules" => value(&arg).map(|path| {
                if arg == "--rules" {
                    rules.push(path);
                } else {
                    export = Some(path);
                }
            }),
            "--map" => value("--map").map(|v| open_map = Some(v)),
            "--relay" => value("--relay").map(|v| relay = Some(v)),
            "--relay-only" => {
                relay_only = true;
                Ok(())
            }
            "--ice" => value("--ice").map(|v| ice.push(v)),
            "--bench" => value("--bench").and_then(|v| {
                glasnost_app::game::bench::BenchOptions::parse(&v).map(|b| bench = Some(b))
            }),
            "--offscreen" => {
                offscreen = true;
                Ok(())
            }
            "-h" | "--help" => {
                println!(
                    "usage: glasnost [--game [--dummy] [--mod FILE.zip]... [--mod-dir DIR]... [--mod-url URL --mod-sha256 HEX] [--catalog-url URL] [--lua-ai FILE] [--lua-map FILE] [--rules FILE]... [--check-rules] [--export-rules FILE] [--map NAME] [--bench SPEC [--offscreen]] | --viewer [--map NAME]] [--game-dir DIR] [--relay URL] [--relay-only] [--ice URL] [--backend auto|gl|vulkan] [--frames N]\n  --mod FILE.zip       Load a mod ZIP with --game --game-dir DIR. Repeat in load order.\n  --mod-dir DIR        Pack and load an unpacked mod folder in memory. Repeat in load order.\n  --mod-url URL        Review a digest-pinned remote mod ZIP (requires --mod-sha256 HEX).\n  --mod-sha256 HEX     Expected 64-character hex SHA-256 digest for --mod-url.\n  --catalog-url URL    Open the Mod Manager Catalog tab on a remote JSON catalog feed.\n  --rules FILE         Apply a local JSONC file in argument order.\n  --check-rules        Check a skirmish without a window.\n  --export-rules FILE  Check and write a new, private replacement file.\n  Both commands need --game --game-dir DIR. Use --map NAME to select a map."
                );
                return ExitCode::SUCCESS;
            }
            other => Err(format!("unknown argument {other:?}")),
        };
        if let Err(e) = parsed {
            eprintln!("glasnost: {e}");
            return ExitCode::from(2);
        }
    }

    // A test client, in a debug build only (M9 N4; our own netcode).
    #[cfg(debug_assertions)]
    let test = match std::env::var("GLASNOST_PERTURB") {
        Ok(v) if v.trim() == "none" => Some(None),
        Ok(v) => match glasnost_app::Perturb::parse(&v) {
            Ok(p) => Some(Some(p)),
            Err(e) => {
                eprintln!("glasnost: GLASNOST_PERTURB: {e}");
                return ExitCode::from(2);
            }
        },
        Err(_) => None,
    };
    #[cfg(not(debug_assertions))]
    let test = None;

    let mod_package = if !mod_inputs.is_empty() {
        if !game || game_dir.is_none() || viewer || bench.is_some() || offscreen {
            eprintln!(
                "glasnost: --mod/--mod-dir requires --game --game-dir DIR without --viewer, --bench or --offscreen"
            );
            return ExitCode::from(2);
        }
        if check || export.is_some() || !rules.is_empty() || lua_ai.is_some() || open_map.is_some()
        {
            eprintln!(
                "glasnost: use --mod/--mod-dir on its own without --rules, --lua-ai, --check-rules, --export-rules or --map"
            );
            return ExitCode::from(2);
        }
        match glasnost_app::game::mod_package::ModLibrary::read_inputs(&mod_inputs) {
            Ok(m) => {
                if lua_map.is_some() && !m.all_local_cosmetic_only() {
                    eprintln!(
                        "glasnost: --lua-map only allows client-only cosmetic --mod/--mod-dir packages (no gameplay rules, AI, maps or scripts)"
                    );
                    return ExitCode::from(2);
                }
                Some(m)
            }
            Err(e) => {
                eprintln!("glasnost: --mod/--mod-dir: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let has_remote_mod = mod_url.is_some() || mod_sha256.is_some() || catalog_url.is_some();
    if has_remote_mod {
        if !game || game_dir.is_none() || viewer || bench.is_some() || offscreen {
            eprintln!(
                "glasnost: --mod-url, --mod-sha256 and --catalog-url require --game --game-dir DIR without --viewer, --bench or --offscreen"
            );
            return ExitCode::from(2);
        }
        if check
            || export.is_some()
            || !rules.is_empty()
            || lua_ai.is_some()
            || lua_map.is_some()
            || open_map.is_some()
            || !mod_inputs.is_empty()
        {
            eprintln!(
                "glasnost: use --mod-url/--mod-sha256/--catalog-url without --mod, --mod-dir, --rules, --lua-ai, --lua-map, --check-rules, --export-rules or --map"
            );
            return ExitCode::from(2);
        }
    }
    let startup_mod_link = match (mod_url, mod_sha256) {
        (Some(url), Some(sha)) => {
            match glasnost_app::game::mod_url::ModLink::parse(&url, &sha, None) {
                Ok(link) => Some(Ok(link)),
                Err(e) => {
                    eprintln!("glasnost: --mod-url/--mod-sha256: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        (Some(_), None) => {
            eprintln!("glasnost: --mod-url requires --mod-sha256 HEX");
            return ExitCode::from(2);
        }
        (None, Some(_)) => {
            eprintln!("glasnost: --mod-sha256 requires --mod-url URL");
            return ExitCode::from(2);
        }
        (None, None) => None,
    };
    let startup_catalog_url = match catalog_url {
        Some(url) => match glasnost_app::game::mod_url::ValidatedUrl::parse(&url) {
            Ok(valid) => Some(Ok(valid)),
            Err(e) => {
                eprintln!("glasnost: --catalog-url: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };

    if game && viewer {
        eprintln!("glasnost: --game and --viewer exclude each other");
        return ExitCode::from(2);
    }
    if (bench.is_some() || offscreen || dummy) && !game {
        eprintln!("glasnost: --bench, --offscreen and --dummy go with --game");
        return ExitCode::from(2);
    }
    if lua_map.is_some() && (!game || bench.is_some()) {
        eprintln!("glasnost: --lua-map FILE requires --game without --bench");
        return ExitCode::from(2);
    }
    if lua_ai.is_some() && (!game || bench.is_some()) {
        eprintln!("glasnost: --lua-ai FILE requires --game without --bench");
        return ExitCode::from(2);
    }
    let headless = check || export.is_some();
    if (headless || !rules.is_empty())
        && (!game || bench.is_some() || offscreen || game_dir.is_none())
    {
        eprintln!(
            "glasnost: rules options require --game --game-dir DIR without --bench or --offscreen"
        );
        return ExitCode::from(2);
    }
    if headless
        && (dummy || lua_ai.is_some() || lua_map.is_some() || options.exit_after_frames.is_some())
    {
        eprintln!(
            "glasnost: --dummy, --lua-ai, --lua-map and --frames do not apply to a rules check or export"
        );
        return ExitCode::from(2);
    }
    if !headless && !rules.is_empty() && open_map.is_some() {
        eprintln!("glasnost: --map with --rules requires --check-rules or --export-rules");
        return ExitCode::from(2);
    }
    let rule_files = match glasnost_app::game::rules_tool::read(&rules) {
        Ok(files) => files,
        Err(e) => {
            eprintln!("glasnost: --rules: {e}");
            return ExitCode::from(2);
        }
    };
    if headless {
        return match glasnost_app::game::rules_tool::check(
            game_dir.as_deref().expect("checked above"),
            &rule_files,
            open_map.as_deref(),
            export.as_deref(),
        ) {
            Ok(summary) => {
                println!("{summary}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("glasnost: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let lua_map = lua_map.as_deref().map(glasnost_app::game::load_lua_map);
    let lua_ai = match lua_ai
        .as_deref()
        .map(glasnost_app::game::load_lua_ai)
        .transpose()
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("glasnost: --lua-ai: {e}");
            return ExitCode::from(2);
        }
    };
    if offscreen {
        let (Some(b), Some(dir)) = (bench, game_dir) else {
            eprintln!("glasnost: --offscreen needs --bench SPEC and --game-dir DIR");
            return ExitCode::from(2);
        };
        return match glasnost_app::game::bench::run_offscreen(b, &dir, options.backend) {
            Ok(summary) => {
                println!("{summary}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("glasnost: benchmark: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let result = if game {
        // The game plays sound on the system's default output device (a
        // build with the default feature `audio`); without it, or without a
        // device, it runs silent and logs why.
        glasnost_audio::output::allow_device();
        glasnost_app::run_game(GameOptions {
            backend: options.backend,
            game_dir,
            exit_after_frames: options.exit_after_frames,
            relay,
            connect: None,
            browser_rooms: None,
            direct: None,
            relay_only,
            ice: Some(ice.join(" ")).filter(|i| !i.is_empty()),
            report: None,
            test,
            bench,
            probe: false,
            dummy,
            rule_files,
            lua_ai,
            lua_map,
            mod_package,
            default_catalog_url: None,
            startup_mod_link,
            startup_catalog_url,
        })
    } else if viewer {
        glasnost_app::run_viewer(ViewerOptions {
            backend: options.backend,
            game_dir,
            exit_after_frames: options.exit_after_frames,
            open_map,
        })
    } else {
        glasnost_app::run_demo(options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("glasnost: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}

// The default feature `audio` is what builds the device output into the
// desktop game (checked when this crate compiles); `--no-default-features`
// leaves it out.
#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
const _: () = assert!(glasnost_audio::output::DEVICE_BUILT);

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    /// Whatever the features, nothing opens a device before the game calls
    /// `allow_device`.
    #[test]
    fn no_device_opens_before_the_game_allows_it() {
        assert!(glasnost_audio::output::known_silent().is_some());
    }
}
