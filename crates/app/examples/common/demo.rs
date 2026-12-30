//! Shared Free Pack demo writer. The member list is explicit so a private
//! file next to the example never makes its way into a download.

use glasnost_app::game::{
    client::{Done, Job, run_job},
    mod_package::ModPackage,
};
use glasnost_map::Theater;
use glasnost_mapgen::{Pack, Palette, Recipe, generate};
use std::fs::File;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use zip::{ZipWriter, write::SimpleFileOptions};

pub fn layout(
    script: &str,
    seed: u32,
    players: u8,
    size: i32,
) -> Result<(PathBuf, Vec<u8>), String> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [base, out] = args.as_slice() else {
        return Err("expected FREE_PACK_FOLDER OUTPUT.zip".into());
    };
    Ok((
        out.clone(),
        generate_layout(base.clone(), script, seed, players, size)?,
    ))
}

/// Use the same Free Pack palette for bundled and standalone maps.
pub fn generate_layout(
    base: PathBuf,
    script: &str,
    seed: u32,
    players: u8,
    size: i32,
) -> Result<Vec<u8>, String> {
    let Done::Mounted(mount) = pollster::block_on(Box::pin(run_job(Job::Folder(base)))) else {
        unreachable!()
    };
    let mut vfs = mount?;
    let recipe = Recipe {
        pack: Pack::Free,
        seed,
        players,
        size,
        theater: Theater::Temperate,
    };
    let palette = pollster::block_on(Palette::load(&mut vfs, recipe.theater))?;
    generate(recipe, script, &palette)
}

pub fn write(out: PathBuf, files: &[(&str, &[u8])]) -> Result<(), Box<dyn std::error::Error>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(path, bytes) in files {
        zip.start_file(
            path,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(bytes)?;
    }
    let bytes = zip.finish()?.into_inner();
    let package = ModPackage::parse(&bytes)?;
    File::create_new(out)?.write_all(&bytes)?;
    println!(
        "Built {}. Choose Mods, Add ZIP and Apply in the Free Pack menu.",
        package.name()
    );
    Ok(())
}
