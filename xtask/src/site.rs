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

use cargo_metadata::{DependencyKind, Metadata, MetadataCommand};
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
    let client = web::build(true)?;
    let pack = free_pack(&root, reuse_pack)?;

    let out = root.join("dist/site");
    let _ = std::fs::remove_dir_all(&out);
    let client_version = client_version(&client)?;
    let client_out = out.join("client").join(&client_version);
    create(&client_out)?;
    for name in [web::JS_NAME, web::BOUND_WASM_NAME] {
        write(&client_out.join(name), &read(&client.join(name))?)?;
    }

    create(&out.join("pack"))?;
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
        write(&out.join(&archive.file), &packed)?;
        archives.push(archive);
    }
    if archives.is_empty() {
        return Err(format!("{}: no archives", workspace::rel(&pack)));
    }

    let manifest = manifest(&commit(&root)?, &client_version, &archives);
    write(&out.join("site.json"), manifest.as_bytes())?;
    write(&out.join("licenses.txt"), licences(&root)?.as_bytes())?;
    write(
        &out.join("index.html"),
        &read(&root.join("site/index.html"))?,
    )?;
    println!(
        "built {} (pack: {} MB to download)",
        workspace::rel(&out),
        archives.iter().map(|a| a.packed).sum::<usize>() / 1_000_000
    );
    Ok(out)
}

/// The free pack in the target directory, generated unless `reuse` finds an
/// earlier one.
fn free_pack(root: &Path, reuse: bool) -> Result<PathBuf, String> {
    let dir = web::target_dir(root).join("free-pack");
    if reuse && dir.join("README.txt").exists() {
        println!("reusing {}", dir.display());
        return Ok(dir);
    }
    let _ = std::fs::remove_dir_all(&dir);
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    web::run_cmd(
        Command::new(cargo)
            .current_dir(root)
            .args(["run", "--release", "--package", "glasnost-freepack", "--"])
            .arg(&dir),
    )?;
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
fn client_version(client: &Path) -> Result<String, String> {
    Ok(short_hash(&[
        &read(&client.join(web::JS_NAME))?,
        &read(&client.join(web::BOUND_WASM_NAME))?,
    ]))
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

/// The licences of everything in the client: ours, the bundled font's and
/// those of the crates compiled in, which ask for their notices to go with
/// the program. Texts that several crates share are printed once.
fn licences(root: &Path) -> Result<String, String> {
    let md = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .other_options(["--filter-platform".to_owned(), web::TARGET.to_owned()])
        .exec()
        .map_err(|e| format!("cargo metadata failed: {e}"))?;
    let rule = "=".repeat(78);
    let mut out = format!(
        "Glasnost and its free pack are licensed under GPL-3.0-or-later; the text\n\
         is the first below. The source code is at https://github.com/egeozcan/glasnost\n\
         The parts below by other authors keep their own licences. The Rust standard\n\
         library, also compiled in, is under MIT OR Apache-2.0:\n\
         https://github.com/rust-lang/rust\n\n{rule}\nGlasnost\n{rule}\n\n{}\n",
        text(&root.join("LICENSE"))?
    );
    let font = root.join("crates/app/assets/fonts/NOTICE-DroidSans.txt");
    let _ = write!(
        out,
        "{rule}\nThe font Droid Sans\n{rule}\n\n{}\n",
        text(&font)?
    );
    let mut by_text: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (crate_name, dir) in compiled_in(&md)? {
        let mut files = licence_files(&dir)?;
        if files.is_empty() {
            files.push("(The crate carries no licence file; the text of Apache-2.0 is with the font above.)".into());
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

/// The other authors' crates the client is built from, as
/// `name version (licence)`, with their folders.
fn compiled_in(md: &Metadata) -> Result<Vec<(String, PathBuf)>, String> {
    let resolve = md.resolve.as_ref().ok_or("cargo metadata has no resolve")?;
    let nodes: BTreeMap<_, _> = resolve.nodes.iter().map(|n| (&n.id, n)).collect();
    let start = md
        .packages
        .iter()
        .find(|p| p.name == web::PACKAGE)
        .ok_or("the web client is not in the workspace")?;
    let mut seen = BTreeSet::from([&start.id]);
    let mut queue = vec![&start.id];
    while let Some(id) = queue.pop() {
        for dep in &nodes[id].deps {
            let normal = dep
                .dep_kinds
                .iter()
                .any(|k| k.kind == DependencyKind::Normal);
            if normal && seen.insert(&dep.pkg) {
                queue.push(&dep.pkg);
            }
        }
    }
    Ok(md
        .packages
        .iter()
        .filter(|p| p.source.is_some() && seen.contains(&p.id))
        .map(|p| {
            let licence = p.license.as_deref().unwrap_or("see its licence file");
            let dir = p.manifest_path.parent().expect("manifest has a parent");
            (
                format!("{} {} ({licence})", p.name, p.version),
                dir.as_std_path().to_path_buf(),
            )
        })
        .collect())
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
}
