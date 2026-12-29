//! Write one original, editable mod ZIP for the Free Pack. No install
//! archives are copied into the package. See docs/game/mod-packages.md.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use glasnost_app::game::{
        client::{Done, Job, run_job},
        mod_package::ModPackage,
    };
    use glasnost_map::Theater;
    use glasnost_mapgen::{Pack, Palette, Recipe, generate};
    use std::{
        fs::File,
        io::{Cursor, Write},
        path::PathBuf,
    };
    use zip::{ZipWriter, write::SimpleFileOptions};

    let args = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let [base, out] = args.as_slice() else {
        return Err("expected FREE_PACK_FOLDER OUTPUT.zip".into());
    };
    let Done::Mounted(mount) = pollster::block_on(Box::pin(run_job(Job::Folder(base.clone()))))
    else {
        unreachable!()
    };
    let mut vfs = mount?;
    let recipe = Recipe {
        pack: Pack::Free,
        seed: 71,
        players: 4,
        size: 104,
        theater: Theater::Temperate,
    };
    let palette = pollster::block_on(Palette::load(&mut vfs, recipe.theater))?;
    let design = include_str!("content/crosscurrent.lua");
    let map = generate(recipe, design, &palette)?;

    let files: &[(&str, &[u8])] = &[
        ("mod.json", include_bytes!("content/mod.json")),
        (
            "rules/setup.jsonc",
            include_bytes!("../../../../data/synthetic/user-rules/setup.jsonc"),
        ),
        (
            "rules/lantern.jsonc",
            include_bytes!("content/rules/lantern.jsonc"),
        ),
        ("lookout.lua", include_bytes!("content/lookout.lua")),
        ("crosscurrent.lua", design.as_bytes()),
        ("maps/breakwater.map", &map),
        (
            "glasnost-art/pack.json",
            include_bytes!("content/glasnost-art/pack.json"),
        ),
        (
            "glasnost-art/beacon.obj",
            include_bytes!("content/glasnost-art/beacon.obj"),
        ),
        (
            "glasnost-art/beacon.mtl",
            include_bytes!("content/glasnost-art/beacon.mtl"),
        ),
    ];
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
        "Built {}. Choose Load mod in the Free Pack menu.",
        package.name()
    );
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}
