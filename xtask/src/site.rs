//! `cargo xtask site`: the hosted game in `dist/site`, ready for a static
//! host such as GitHub Pages (docs/web.md, "Hosted site").
//!
//! The site is the release web client and our own free pack
//! (docs/free-pack.md) behind `site/index.html`. The pack is always one that
//! this command generated itself: it takes no folder, so that nobody's game
//! files can be published by mistake.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use cargo_metadata::MetadataCommand;
use sha2::{Digest, Sha256};

use crate::{web, workspace};

/// `cargo xtask site [--reuse-pack] [--serve] [--port N]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut reuse_pack = false;
    let mut serve_it = false;
    let mut port: u16 = 8000;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--reuse-pack" => reuse_pack = true,
            "--serve" => serve_it = true,
            "--port" => {
                port = it
                    .next()
                    .and_then(|p| p.parse().ok())
                    .ok_or("--port needs a number")?;
            }
            other => return Err(format!("site: unknown argument {other:?}")),
        }
    }
    let out = build(reuse_pack)?;
    if serve_it {
        web::serve(&out, port)?;
    }
    Ok(())
}

/// An archive of the pack as the site serves it.
struct Archive {
    /// The name the client expects.
    name: String,
    /// The served file, named after its contents.
    file: String,
    /// Its size, gzipped.
    packed: usize,
    /// The archive's own size.
    size: usize,
}

fn build(reuse_pack: bool) -> Result<PathBuf, String> {
    let root = workspace::root();
    let target_dir = web::target_dir(&root)?;
    let client_stage = web::StagingDir::new(&target_dir, "glasnost-site-client")?;
    web::build_client(&root, &target_dir, true, false, client_stage.path())?;

    let dist = root.join("dist");
    let site_stage = web::StagingDir::new(&dist, "site-stage")?;

    let js = read(&client_stage.path().join(web::JS_NAME))?;
    let wasm = read(&client_stage.path().join(web::BOUND_WASM_NAME))?;
    drop(client_stage);
    let client_version = client_version(&js, &wasm);
    let client_out = site_stage.path().join("client").join(&client_version);
    create(&client_out)?;
    write(&client_out.join(web::JS_NAME), &js)?;
    write(&client_out.join(web::BOUND_WASM_NAME), &wasm)?;

    let pack_lock = web::ArtifactLock::acquire(&target_dir.join(".free-pack.lock"))?;
    let pack = free_pack(&root, &target_dir, reuse_pack)?;
    create(&site_stage.path().join("pack"))?;
    let mut archives = Vec::new();
    for path in workspace::files_with_extension(&pack, "mix") {
        let bytes = read(&path)?;
        let packed = gzip(&bytes)?;
        let archive = Archive {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            file: format!("pack/{}.bin", short_hash(&[&packed])),
            packed: packed.len(),
            size: bytes.len(),
        };
        write(&site_stage.path().join(&archive.file), &packed)?;
        archives.push(archive);
    }
    drop(pack_lock);
    if archives.is_empty() {
        return Err(format!("{}: no archives", workspace::rel(&pack)));
    }

    let manifest = manifest(&commit(&root)?, &client_version, &archives);
    write(&site_stage.path().join("site.json"), manifest.as_bytes())?;
    write(
        &site_stage.path().join("licenses.txt"),
        licences(&root)?.as_bytes(),
    )?;
    write(
        &site_stage.path().join("index.html"),
        &read(&root.join("site/index.html"))?,
    )?;

    let out = dist.join("site");
    site_stage.publish(&out, &dist.join(".site.lock"))?;
    println!(
        "built {} (pack: {} MB to download)",
        workspace::rel(&out),
        archives.iter().map(|a| a.packed).sum::<usize>() / 1_000_000
    );
    Ok(out)
}

/// The free pack in the target directory, generated unless `reuse` finds an
/// earlier one. Callers must hold `target_dir/.free-pack.lock`.
fn free_pack(root: &Path, target_dir: &Path, reuse: bool) -> Result<PathBuf, String> {
    let dir = target_dir.join("free-pack");
    if reuse && dir.join("README.txt").exists() {
        println!("reusing {}", dir.display());
        return Ok(dir);
    }
    let stage = web::StagingDir::new(target_dir, "free-pack-stage")?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    web::run_cmd(
        Command::new(cargo)
            .current_dir(root)
            .args(["run", "--release", "--locked", "--target-dir"])
            .arg(target_dir)
            .args(["--package", "glasnost-freepack", "--"])
            .arg(stage.path()),
    )?;
    stage.publish_unlocked(&dir)?;
    Ok(dir)
}

fn create(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Gzipped by us: the host compresses only the types it knows. The same
/// bytes always give the same file, so an unchanged archive keeps its name.
fn gzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(bytes)
        .and_then(|()| z.finish())
        .map_err(|e| format!("gzip: {e}"))
}

/// The first 16 hexadecimal digits of the SHA-256 of `parts`.
fn short_hash(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize()[..8].iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The folder name of the client: one for the script and its wasm, so that
/// a cached script never meets another build's wasm.
fn client_version(js: &[u8], wasm: &[u8]) -> String {
    short_hash(&[js, wasm])
}

/// The commit the site is built from, for its link to the source.
fn commit(root: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err("git rev-parse HEAD failed; the site links to its source by commit".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// `site.json`. Every string in it is a hash or one of the pack's own file
/// names, so none needs escaping.
fn manifest(commit: &str, client: &str, archives: &[Archive]) -> String {
    let pack: Vec<String> = archives
        .iter()
        .map(|a| {
            format!(
                "    {{\"name\": \"{}\", \"file\": \"{}\", \"packed\": {}, \"size\": {}}}",
                a.name, a.file, a.packed, a.size
            )
        })
        .collect();
    format!(
        "{{\n  \"commit\": \"{commit}\",\n  \"client\": \"{client}\",\n  \"pack\": [\n{}\n  ]\n}}\n",
        pack.join(",\n")
    )
}

/// The licences of everything in the hosted site client: ours and those of
/// the crates compiled into `glasnost-platform-web --no-default-features
/// --features start` (omitting the viewer's `egui` crates and bundled font).
/// Texts that several crates share are printed once.
fn licences(root: &Path) -> Result<String, String> {
    let rule = "=".repeat(78);
    let mut out = format!(
        "Glasnost and its free pack are licensed under GPL-3.0-or-later; the text\n\
         is the first below. The source code is at https://github.com/egeozcan/glasnost\n\
         The parts below by other authors keep their own licences. The Rust standard\n\
         library, also compiled in, is under MIT OR Apache-2.0:\n\
         https://github.com/rust-lang/rust\n\n{rule}\nGlasnost\n{rule}\n\n{}\n",
        text(&root.join("LICENSE"))?
    );
    let mut by_text: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (crate_name, dir) in compiled_in(root)? {
        let mut files = licence_files(&dir)?;
        if files.is_empty() {
            files.push(
                "(The crate carries no licence file; the full licence texts appear in the other sections of this file.)"
                    .into(),
            );
        }
        for f in files {
            by_text.entry(f).or_default().insert(crate_name.clone());
        }
    }
    let mut sections: Vec<_> = by_text.into_iter().map(|(t, names)| (names, t)).collect();
    sections.sort();
    for (names, text) in sections {
        let names: Vec<_> = names.into_iter().collect();
        let _ = write!(out, "{rule}\n{}\n{rule}\n\n{text}\n", names.join("\n"));
    }
    Ok(out)
}

/// Parses `(name, version)` pairs from `cargo tree --prefix none --format "{p}"`.
fn parse_tree_packages(stdout: &str) -> Result<BTreeSet<(String, String)>, String> {
    let mut pkgs = BTreeSet::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let Some(version) = parts.next().and_then(|v| v.strip_prefix('v')) else {
            return Err(format!("unexpected cargo tree line: {line:?}"));
        };
        pkgs.insert((name.to_owned(), version.to_owned()));
    }
    Ok(pkgs)
}

/// The other authors' crates the hosted site client is built from, as
/// `name version (licence)`, with their folders.
///
/// Uses `cargo tree` on `glasnost-platform-web` with the site's exact target
/// and feature flags (`web::client_cargo_args(false)`) so feature unification
/// from other workspace members cannot pull unused crates (such as `egui` or
/// native-only features) into `licenses.txt`, and excludes host-only
/// proc-macro dependencies (`--edges normal,no-proc-macro`).
fn compiled_in(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let tree = Command::new(&cargo)
        .current_dir(root)
        .arg("tree")
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .args(web::client_cargo_args(false))
        .args([
            "--edges",
            "normal,no-proc-macro",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .output()
        .map_err(|e| format!("cargo tree failed: {e}"))?;
    if !tree.status.success() {
        return Err(format!(
            "cargo tree failed ({}): {}",
            tree.status,
            String::from_utf8_lossy(&tree.stderr).trim()
        ));
    }
    let tree_pkgs = parse_tree_packages(&String::from_utf8_lossy(&tree.stdout))?;
    let mut md_cmd = MetadataCommand::new();
    md_cmd
        .cargo_path(cargo)
        .current_dir(root)
        .manifest_path(root.join("Cargo.toml"))
        .other_options([
            "--filter-platform".to_owned(),
            web::TARGET.to_owned(),
            "--locked".to_owned(),
        ]);
    let md = md_cmd
        .exec()
        .map_err(|e| format!("cargo metadata failed: {e}"))?;
    let by_key: BTreeMap<_, _> = md
        .packages
        .iter()
        .map(|p| ((p.name.as_str(), p.version.to_string()), p))
        .collect();
    let mut out = Vec::new();
    for (name, version) in &tree_pkgs {
        let pkg = by_key
            .get(&(name.as_str(), version.clone()))
            .ok_or_else(|| {
                format!("cargo metadata is missing {name} {version} reported by cargo tree")
            })?;
        if pkg.source.is_none() {
            continue;
        }
        let licence = pkg.license.as_deref().unwrap_or("see its licence file");
        let dir = pkg.manifest_path.parent().expect("manifest has a parent");
        out.push((
            format!("{} {} ({licence})", pkg.name, pkg.version),
            dir.as_std_path().to_path_buf(),
        ));
    }
    Ok(out)
}

/// Whether a file at the top of a crate holds licence terms or notices.
fn is_licence(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "COPYRIGHT",
        "NOTICE",
        "UNLICENSE",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

fn licence_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_licence(&p.file_name().unwrap().to_string_lossy()))
        .collect();
    paths.sort();
    paths.iter().map(|p| text(p)).collect()
}

/// A text file with plain line ends and one at its end.
fn text(path: &Path) -> Result<String, String> {
    let bytes = read(path)?;
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    Ok(format!("{}\n", text.trim_matches('\n')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_names_each_archive_and_its_served_file() {
        let a = Archive {
            name: "one.mix".into(),
            file: "pack/00ff.bin".into(),
            packed: 3,
            size: 9,
        };
        assert_eq!(
            manifest("c0", "c1", &[a]),
            "{\n  \"commit\": \"c0\",\n  \"client\": \"c1\",\n  \"pack\": [\n    \
             {\"name\": \"one.mix\", \"file\": \"pack/00ff.bin\", \"packed\": 3, \"size\": 9}\n  ]\n}\n"
        );
    }

    /// An unchanged archive keeps its served name, so that a return visit
    /// finds it in the browser's cache.
    #[test]
    fn the_same_bytes_give_the_same_served_file() {
        let (a, b) = (gzip(b"pack").unwrap(), gzip(b"pack").unwrap());
        assert_eq!(a, b);
        assert_eq!(short_hash(&[&a]).len(), 16);
        assert_ne!(short_hash(&[&a]), short_hash(&[&gzip(b"other").unwrap()]));
    }

    #[test]
    fn licence_texts_are_found_by_name() {
        assert!(is_licence("LICENSE-MIT"));
        assert!(is_licence("license.txt"));
        assert!(is_licence("COPYING"));
        assert!(!is_licence("README.md"));
    }

    #[test]
    fn tree_output_parses_package_names_and_versions() {
        let sample = "\
glasnost-platform-web v0.0.0 (/repo/crates/platform-web)
wasm-bindgen v0.2.129
wasm-bindgen-macro v0.2.129 (proc-macro)
proc-macro2 v1.0.107 (*)
";
        let got = parse_tree_packages(sample).unwrap();
        assert!(got.contains(&("glasnost-platform-web".into(), "0.0.0".into())));
        assert!(got.contains(&("wasm-bindgen".into(), "0.2.129".into())));
        assert!(got.contains(&("wasm-bindgen-macro".into(), "0.2.129".into())));
        assert!(got.contains(&("proc-macro2".into(), "1.0.107".into())));
        assert!(parse_tree_packages("malformed-line").is_err());
    }

    /// The hosted site's compiled-in crate list and licence notice exclude the
    /// viewer's `egui` stack, bundled Droid Sans font and host-only proc-macro
    /// crates while keeping core web dependencies.
    #[test]
    fn site_licences_omit_viewer_crates_and_font() {
        let root = workspace::root();
        let crates = compiled_in(&root).expect("compiled_in resolves");
        let names: Vec<&str> = crates
            .iter()
            .map(|(n, _)| n.split_whitespace().next().unwrap())
            .collect();
        assert!(names.contains(&"wasm-bindgen"));
        assert!(names.contains(&"wgpu"));
        assert!(names.contains(&"winit"));
        for excluded in [
            "egui",
            "egui-wgpu",
            "epaint",
            "emath",
            "ecolor",
            "syn",
            "quote",
            "proc-macro2",
            "wasm-bindgen-macro",
        ] {
            assert!(
                !names.contains(&excluded),
                "{excluded} should not be in site client dependencies"
            );
        }
        let notice = licences(&root).expect("licences text builds");
        assert!(!notice.contains("Droid Sans"));
        assert!(!notice.contains("with the font above"));
        assert!(!notice.contains("egui "));
        assert!(!notice.contains("wasm-bindgen-macro "));
    }
}
