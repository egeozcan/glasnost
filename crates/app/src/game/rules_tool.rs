//! Native entry points for the explicitly selected, local-only rules files.
//! Neither game data nor an incoming lobby can ask to open a path here.

use std::io::{Read, Write};
use std::path::Path;

use glasnost_convert::game::{LoadOptions, load_with_rules};
use glasnost_ui::setup::{Setup, game_setup};

use super::{RuleFiles, install};
use crate::mapview::{build::GameMode, live};

/// Snapshot files in command-line order, with a combined byte limit.
pub fn read(paths: &[String]) -> Result<RuleFiles, String> {
    let mut files = RuleFiles::default();
    for path in paths {
        let path = Path::new(path);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("rules file");
        let io = |e| format!("cannot read {name}: {e}");
        let info = std::fs::metadata(path).map_err(io)?;
        if !info.is_file() {
            return Err(format!("{name}: expected a regular file"));
        }
        let mut text = String::new();
        std::fs::File::open(path)
            .map_err(io)?
            .take(files.remaining() as u64 + 1)
            .read_to_string(&mut text)
            .map_err(io)?;
        files.push(name, text)?;
    }
    Ok(files)
}

/// Check a menu and the default skirmish on the first matching map without
/// opening a window. Only an explicit export creates a file.
pub fn check(
    dir: &str,
    files: &RuleFiles,
    map: Option<&str>,
    export: Option<&str>,
) -> Result<String, String> {
    pollster::block_on(async {
        let picked = crate::files::native_files(Path::new(dir))?;
        let (mut vfs, _) = crate::files::mount(picked).await?;
        let (mut summary, text) = check_game(&mut vfs, files, map, export.is_some()).await?;
        if let (Some(path), Some(text)) = (export, text) {
            // A snapshot becomes its own menu rules, even if a map
            // supplied a registration or changed the setup defaults.
            // Verify that exact path before writing the player's file.
            let mut snapshot = RuleFiles::default();
            snapshot.push("export", text.clone())?;
            check_game(&mut vfs, &snapshot, map, false)
                .await
                .map_err(|why| format!("cannot reload the export on this map: {why}"))?;
            write_new(Path::new(path), &text)?;
            summary.push_str(" Wrote a local replacement. Keep imported data private.");
        }
        Ok(summary)
    })
}

async fn check_game(
    vfs: &mut glasnost_vfs::Vfs,
    files: &RuleFiles,
    map: Option<&str>,
    export: bool,
) -> Result<(String, Option<String>), String> {
    let install = install::prepare_with_rules(vfs, files).await?;
    let want = map.unwrap_or_default().to_lowercase();
    let index = install
        .maps
        .iter()
        .position(|(m, _)| m.name.to_lowercase().contains(&want))
        .ok_or("no offered multiplayer map matches --map")?;
    let maps: Vec<_> = install.maps.iter().map(|(_, m)| m.clone()).collect();
    let mut setup = Setup::new(&install.setup);
    setup.choose_map(index, &maps);
    let lobby = setup
        .lobby(&install.setup, &maps)
        .map_err(|e| e.to_string())?;
    let bytes = vfs
        .read(&install.maps[index].0.file)
        .await
        .map_err(|e| format!("cannot read the selected map: {e}"))?;
    let inputs = load_with_rules(
        vfs,
        bytes,
        install.map_hashes[index].clone(),
        lobby.layers,
        LoadOptions {
            diagnostics: false,
            retain_tile_files: false,
        },
        files,
    )
    .await
    .inputs;
    let resolved = inputs.resolved?;
    let tiles = inputs
        .tiles
        .ok_or("no tile catalogue for the selected map")?;
    // spec: S-0412 claims 6 and 7 (the same resolution of lobby choices
    // as a real start). Use a fixed test seed for reproducibility.
    let make = |rules: &glasnost_sim::rules::SimRules| {
        game_setup(&lobby, rules, &install.setup.countries, 1, 1).map_err(|e| e.to_string())
    };
    let (world, ..) = live::start_with(
        &inputs.map,
        &resolved,
        tiles,
        GameMode::Skirmish,
        Some(&make),
    )?;
    // Standalone rule files have no Gameplay Lua programs. Check the
    // selected map's active definitions before reporting success or exporting.
    glasnost_ai::game::check_action_listener(glasnost_sim::mod_actions::definitions(&world), false)
        .map_err(|why| files.diagnostic_text(&why.to_string()))?;
    drop(world);
    let summary = format!(
        "Rules OK for map #{} of {}. Simulation hash {}.",
        index + 1,
        maps.len(),
        resolved.sim_rules_hash,
    );
    Ok((
        summary,
        export.then(|| inputs.import.export_rules(&resolved)),
    ))
}

fn write_new(path: &Path, text: &str) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options
        .open(path)
        .map_err(|e| format!("cannot create a new export: {e}"))?;
    out.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write the export: {e}"))
}
