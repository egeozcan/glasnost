//! Package, inspect and test local mods or generate one map.
//! See docs/game/mod-authoring.md for commands and coverage.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use serde_json::json;
    use std::process::ExitCode;

    let args = std::env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| "Use UTF-8 paths and arguments".to_owned())
        })
        .collect::<Result<Vec<_>, _>>();
    // Match the native loader's stack for debug map and install imports.
    let result = args.and_then(|a| {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || native::run(&a))
            .map_err(|_| "Cannot start the loader")?
            .join()
            .map_err(|_| "The loader stopped unexpectedly")?
    });
    match result {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", json!({"ok": false, "error": error}));
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod inspect;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use glasnost_app::game::{
        client::{Done, Job, run_job},
        install, load_lua_map,
        mod_package::pack,
        session::content_hash,
    };
    use glasnost_map::Theater;
    use glasnost_mapgen::{Pack, Palette, Recipe, generate_with_logs};
    use serde_json::{Value, json};
    use std::fs::File;
    use std::io::Write;
    use std::path::Path;

    pub(super) const USAGE: &str = concat!(
        "Use pack [--split-cosmetics] DIR NEW.zip, check MOD.zip [GAME_DIR [YOU CPU]] [--mod EXTRA.zip]... [--mod-dir DIR]... [--ticks N] [--seed N] [--missions-only], ",
        "explain FIELD MOD.zip GAME_DIR [--mod EXTRA.zip]... [--mod-dir DIR]... [--missions-only] or map GAME_DIR SCRIPT.lua NEW.map PLAYERS SIZE temperate|snow SEED. ",
        "For check and explain, the first input can use --mod or --mod-dir and the folder can use --game-dir. ",
        "Skirmishes default to --ticks 90 --seed 193."
    );

    pub fn run(args: &[String]) -> Result<Value, String> {
        match args {
            [cmd] if cmd == "--help" || cmd == "help" => Ok(json!({"ok":true, "usage":USAGE})),
            [cmd, dir, out] if cmd == "pack" => pack::pack(Path::new(dir), Path::new(out)),
            [cmd, flag, dir, out] if cmd == "pack" && flag == "--split-cosmetics" => {
                pack::pack_split_cosmetics(Path::new(dir), Path::new(out))
            }
            [cmd, dir, out, flag] if cmd == "pack" && flag == "--split-cosmetics" => {
                pack::pack_split_cosmetics(Path::new(dir), Path::new(out))
            }
            [cmd, args @ ..] if cmd == "check" => super::inspect::run(args, None),
            [cmd, query, args @ ..] if cmd == "explain" => super::inspect::run(args, Some(query)),
            [cmd, base, script, out, players, size, theater, seed] if cmd == "map" => {
                let source = load_lua_map(script)?;
                let Done::Mounted(Ok(mut vfs)) =
                    pollster::block_on(Box::pin(run_job(Job::Folder(base.into()))))
                else {
                    return Err("Cannot mount the game folder".into());
                };
                let install = pollster::block_on(Box::pin(install::prepare(&mut vfs)))
                    .map_err(|_| "Cannot prepare the game folder. Choose a working base game.")?;
                let recipe = Recipe {
                    pack: Pack::from_countries(&install.setup.countries),
                    players: players.parse().map_err(|_| "Use 2 to 8 players")?,
                    size: size.parse().map_err(|_| "Use size 80 or 104")?,
                    theater: match theater.as_str() {
                        "temperate" => Theater::Temperate,
                        "snow" => Theater::Snow,
                        _ => return Err("Use temperate or snow".into()),
                    },
                    seed: seed
                        .parse()
                        .map_err(|_| "Use a seed from 0 to 4294967295")?,
                };
                let palette = pollster::block_on(Palette::load(&mut vfs, recipe.theater))?;
                let (bytes, logs) = generate_with_logs(recipe, &source, &palette)?;
                File::create_new(out)
                    .map_err(|_| "Cannot create map. Choose a new filename in a writable folder.")?
                    .write_all(&bytes)
                    .map_err(|_| "Cannot write map. Check available disk space.")?;
                let mut report = json!({"ok":true, "scope":"map", "map":content_hash(&bytes), "bytes":bytes.len()});
                if !logs.is_empty() {
                    report["logs"] = json!(logs);
                }
                Ok(report)
            }
            _ => Err(USAGE.into()),
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
