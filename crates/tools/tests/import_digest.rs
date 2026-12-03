//! Local-only lane (never in CI): a digest of every import result on the
//! user's install, so a change to the converter that must not change its
//! output (the perf batch PC1, issues #568 to #578) can be checked against
//! the install. Skipped unless `GLASNOST_GAME_DIR` names an install folder.
//!
//! It writes one line per part, each a SHA-256 prefix and nothing else (no
//! names, no values), to the file `GLASNOST_DIGEST_OUT` names (default
//! `import-digest.txt` in the current directory):
//!
//! - the maps `find_maps` finds, in order, with their facts;
//! - the client's install read (`install::prepare`): the offered maps, their
//!   content hashes and picker facts, the rules hash and the summary;
//! - the rules import without a theater and with the temperate theater (the
//!   local lane's import);
//! - every map's `game::load`: the converted tree, its history, the coverage
//!   rows, the warnings in order, the errors, the art records, the turret
//!   tables, the layered outcome, the resolved rules hash, the decoded map
//!   and its warnings, the theater catalogue, the tile catalogue and the
//!   problems.
//!
//! Timings go to standard output. `GLASNOST_MAP_LIMIT=n` loads only the
//! first n maps.

use std::fmt::Write as _;
use std::time::Instant;

use glasnost_convert::Import;
use glasnost_rules::layers::Layers;
use glasnost_tools::local_lane::{self, GAME_DIR_VAR};
use sha2::{Digest, Sha256};

fn short(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn dbg(v: &impl std::fmt::Debug) -> String {
    short(format!("{v:?}").as_bytes())
}

/// The digest parts of one import.
fn import_parts(i: &Import) -> Vec<(&'static str, String)> {
    vec![
        (
            "tree",
            short(glasnost_rules::jsonc::write(&i.tree).as_bytes()),
        ),
        ("provenance", dbg(&i.provenance)),
        ("coverage", dbg(&i.coverage)),
        ("warnings", dbg(&i.warnings)),
        ("errors", dbg(&i.errors)),
        ("arts", dbg(&i.arts)),
        ("art_file", dbg(&i.art_file)),
        ("turrets", dbg(&i.turret_tables)),
        ("outcome", dbg(&i.outcome)),
    ]
}

fn line(out: &mut String, label: &str, parts: &[(&str, String)]) {
    let _ = write!(out, "{label}:");
    for (k, v) in parts {
        let _ = write!(out, " {k}={v}");
    }
    out.push('\n');
}

#[test]
fn import_digest() {
    let Some(dir) = std::env::var_os(GAME_DIR_VAR) else {
        eprintln!("skipped: {GAME_DIR_VAR} is not set (local-only lane)");
        return;
    };
    let limit: usize = std::env::var("GLASNOST_MAP_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let out_path =
        std::env::var("GLASNOST_DIGEST_OUT").unwrap_or_else(|_| "import-digest.txt".into());
    let mut out = String::new();
    pollster::block_on(async {
        let t = Instant::now();
        let mut vfs = local_lane::mount(std::path::Path::new(&dir))
            .await
            .expect("install folder readable");
        println!("mount ms: {}", t.elapsed().as_millis());

        let t = Instant::now();
        let maps = glasnost_convert::find::find_maps(&vfs).await;
        println!("find_maps ms: {}", t.elapsed().as_millis());
        let _ = writeln!(out, "maps found: {}", maps.len());
        line(&mut out, "find_maps", &[("listings", dbg(&maps))]);

        let t = Instant::now();
        match glasnost_app::game::install::prepare(&mut vfs).await {
            Ok(install) => line(
                &mut out,
                "prepare",
                &[
                    ("maps", dbg(&install.maps)),
                    ("hashes", dbg(&install.map_hashes)),
                    ("info", dbg(&install.map_info)),
                    ("rules", dbg(&install.rules_hash)),
                    ("summary", dbg(&install.summary)),
                ],
            ),
            Err(e) => line(&mut out, "prepare", &[("error", dbg(&e))]),
        }
        println!("prepare ms: {}", t.elapsed().as_millis());

        for (label, theater) in [
            ("import none", None),
            (
                "import temperate",
                Some(glasnost_vfs::theater::Theater::Temperate),
            ),
        ] {
            let mut vfs = local_lane::mount(std::path::Path::new(&dir))
                .await
                .expect("install folder readable");
            let options = glasnost_convert::ImportOptions {
                theater,
                ..Default::default()
            };
            let t = Instant::now();
            let import = glasnost_convert::import(&mut vfs, &options).await;
            println!("{label} ms: {}", t.elapsed().as_millis());
            line(&mut out, label, &import_parts(&import));
        }

        let mut load_ms = Vec::new();
        for (n, m) in maps.iter().enumerate().take(limit) {
            let Ok(bytes) = vfs.read(&m.file).await else {
                let _ = writeln!(out, "map {n}: unreadable");
                continue;
            };
            let t = Instant::now();
            let g =
                glasnost_convert::game::load(&mut vfs, bytes, m.archive.clone(), Layers::REFERENCE)
                    .await;
            load_ms.push(t.elapsed().as_millis());
            let mut parts = import_parts(&g.import);
            parts.extend([
                (
                    "resolved",
                    dbg(&g.resolved.as_ref().map(|r| r.sim_rules_hash.clone())),
                ),
                ("map", dbg(&g.map)),
                ("map_warnings", dbg(&g.map_warnings)),
                ("catalogue", dbg(&g.catalogue)),
                ("tiles", dbg(&g.tiles)),
                ("problems", dbg(&g.problems)),
            ]);
            line(&mut out, &format!("map {n}"), &parts);
        }
        let total: u128 = load_ms.iter().sum();
        load_ms.sort_unstable();
        println!(
            "game::load over {} maps: total ms {total}, median {}, max {}",
            load_ms.len(),
            load_ms.get(load_ms.len() / 2).copied().unwrap_or(0),
            load_ms.last().copied().unwrap_or(0)
        );
    });
    std::fs::write(&out_path, &out).expect("digest file written");
    println!("digest written to {out_path}");
}
