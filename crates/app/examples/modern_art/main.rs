//! An original example pack for the generated free pack. Run with
//! `cargo run -p glasnost-app --example modern_art -- FREE_PACK_FOLDER`.
//! The game itself needs only the finished files.

mod images;
mod models;

use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args_os()
        .nth(1)
        .ok_or("expected the free pack folder")?;
    let out = PathBuf::from(root).join("glasnost-art");
    // Never overwrite someone's pack. Only opt in after everything is ready.
    fs::create_dir(&out)?;
    models::write(&out)?;
    images::write(&out)?;
    fs::write(out.join("pack.json"), include_str!("pack.json"))?;
    println!("Created glasnost-art. Reload the folder and start a Verdant Choir match.");
    Ok(())
}
