//! Writes the free pack into a folder:
//! `cargo run --release -p glasnost-freepack -- DIR`
//! or exports hosted website assets:
//! `cargo run --release -p glasnost-freepack -- --site-assets DIR`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--site-assets") {
        let Some(dir) = args.get(1) else {
            eprintln!("usage: glasnost-freepack --site-assets DIR");
            return ExitCode::from(2);
        };
        let dir = std::path::PathBuf::from(dir);
        let start = std::time::Instant::now();
        return match glasnost_freepack::site_assets::write(&dir) {
            Ok(summary) => {
                println!(
                    "site assets: {} posters, {} hero renders, {} gameplay scenes, {} maps, {} audio previews in {:.1} s",
                    summary.unit_posters,
                    summary.hero_posters,
                    summary.gameplay_scenes,
                    summary.map_previews,
                    summary.audio_previews,
                    start.elapsed().as_secs_f32()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{}: {e}", dir.display());
                ExitCode::from(1)
            }
        };
    }
    let Some(dir) = args.first().filter(|a| !a.starts_with('-')) else {
        eprintln!("usage: glasnost-freepack DIR   (writes an original game folder into DIR)");
        return ExitCode::from(2);
    };
    let dir = std::path::PathBuf::from(dir);
    // Never write over someone's game.
    if dir.join("ra2md.mix").exists() && !dir.join("README.txt").exists() {
        eprintln!(
            "{}: there is already a game here; choose another folder",
            dir.display()
        );
        return ExitCode::from(1);
    }
    let start = std::time::Instant::now();
    match glasnost_freepack::pack::write(&dir) {
        Ok(files) => {
            for (name, size) in &files {
                println!("{name:14} {:>8} KiB", size.div_ceil(1024));
            }
            println!("done in {:.1} s", start.elapsed().as_secs_f32());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}: {e}", dir.display());
            ExitCode::from(1)
        }
    }
}
