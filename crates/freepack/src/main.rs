//! Writes the free pack into a folder:
//! `cargo run --release -p glasnost-freepack -- DIR`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(dir) = std::env::args().nth(1).filter(|a| !a.starts_with('-')) else {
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
