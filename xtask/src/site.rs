//! `cargo xtask site`: the hosted landing page, faction guide, docs and web
//! game in `dist/site`, ready for a static host such as GitHub Pages
//! (docs/web.md, "Hosted site").
//!
//! The site combines the static pages in `site/`, the release web client, our
//! own free pack (docs/free-pack.md) and showcase assets generated directly
//! from `glasnost-freepack`. The pack is always one that this command
//! generated itself: it takes no folder, so that nobody's game files can be
//! published by mistake.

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

    // Keep every module imported by the wasm glue alongside it. A change
    // to any one of them must give Pages a fresh client directory.
    let mut client = vec![
        (web::JS_NAME, read(&client_stage.path().join(web::JS_NAME))?),
        (
            web::BOUND_WASM_NAME,
            read(&client_stage.path().join(web::BOUND_WASM_NAME))?,
        ),
    ];
    drop(client_stage);
    for name in [
        "browser-room.js",
        "browser-peer.js",
        "browser-invite.js",
        "browser-signal.js",
        "mod-store.js",
        "mod-fetch.js",
    ] {
        client.push((name, read(&root.join("web").join(name))?));
    }
    let parts: Vec<_> = client
        .iter()
        .map(|(_, contents)| contents.as_slice())
        .collect();
    let client_version = short_hash(&parts);
    let client_out = site_stage.path().join("client").join(&client_version);
    create(&client_out)?;
    for (name, contents) in client {
        write(&client_out.join(name), &contents)?;
    }

    let pack_lock = web::ArtifactLock::acquire(&target_dir.join(".free-pack.lock"))?;
    let pack = free_pack(&root, &target_dir, reuse_pack)?;
    let site_assets = free_pack_site_assets(&root, &target_dir, reuse_pack)?;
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
    copy_dir_compressed(&site_assets, &site_stage.path().join("assets"))?;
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
    copy_dir_plain(&root.join("site"), site_stage.path())?;

    let out = dist.join("site");
    site_stage.publish(&out)?;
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
    if reuse && dir.join("README.txt").exists() && dir.join("glasnost-hd.mix").exists() {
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

/// Generated site showcase assets (`catalog.json`, ray-traced unit/hero
/// posters and battlefield previews). Callers must hold
/// `target_dir/.free-pack.lock`.
fn free_pack_site_assets(root: &Path, target_dir: &Path, reuse: bool) -> Result<PathBuf, String> {
    let dir = target_dir.join("free-pack-site");
    if reuse && dir.join("catalog.json").exists() {
        println!("reusing {}", dir.display());
        return Ok(dir);
    }
    let stage = web::StagingDir::new(target_dir, "free-pack-site-stage")?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    web::run_cmd(
        Command::new(cargo)
            .current_dir(root)
            .args(["run", "--release", "--locked", "--target-dir"])
            .arg(target_dir)
            .args(["--package", "glasnost-freepack", "--", "--site-assets"])
            .arg(stage.path()),
    )?;
    stage.publish_unlocked(&dir)?;
    Ok(dir)
}

/// Recursively copies `src` into `dst`.
fn copy_dir_plain(src: &Path, dst: &Path) -> Result<(), String> {
    copy_dir(src, dst, false)
}

/// Recursively copies `src` into `dst`, zlib-compressing stored PNG images.
fn copy_dir_compressed(src: &Path, dst: &Path) -> Result<(), String> {
    copy_dir(src, dst, true)
}

fn copy_dir(src: &Path, dst: &Path, compress_png: bool) -> Result<(), String> {
    create(dst)?;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(src)
        .map_err(|e| format!("{}: {e}", src.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", src.display()))?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().ok_or("missing file name")?;
        let target = dst.join(name);
        if path.is_dir() {
            copy_dir(&path, &target, compress_png)?;
        } else if path.is_file() {
            let bytes = read(&path)?;
            if compress_png && path.extension().and_then(|e| e.to_str()) == Some("png") {
                write(&target, &recompress_rgb_png(&bytes)?)?;
            } else {
                write(&target, &bytes)?;
            }
        }
    }
    Ok(())
}

/// Re-encodes a stored 8-bit RGB PNG (as produced by `freepack::sprite::png`)
/// with PNG Sub scanline filtering and best zlib compression so site images
/// stay compact. Falls back to the original bytes if the input is not a simple
/// uncompressed 8-bit RGB PNG.
fn recompress_rgb_png(png: &[u8]) -> Result<Vec<u8>, String> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 8 || &png[..8] != SIG {
        return Ok(png.to_vec());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();
    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &png[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            return Ok(png.to_vec());
        };
        if data_end + 4 > png.len() {
            return Ok(png.to_vec());
        }
        let data = &png[data_start..data_end];
        match kind {
            b"IHDR" if data.len() == 13 => {
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                // Only handle 8-bit RGB, non-interlaced.
                if data[8..13] != [8, 2, 0, 0, 0] {
                    return Ok(png.to_vec());
                }
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }
    if width == 0 || height == 0 || idat.is_empty() {
        return Ok(png.to_vec());
    }
    let mut raw = Vec::new();
    {
        use std::io::Read as _;
        let mut decoder = flate2::read::ZlibDecoder::new(idat.as_slice());
        if decoder.read_to_end(&mut raw).is_err() {
            return Ok(png.to_vec());
        }
    }
    let stride = width as usize * 3;
    if raw.len() != height as usize * (stride + 1) {
        return Ok(png.to_vec());
    }
    let mut filtered = Vec::with_capacity(raw.len());
    for row in raw.chunks_exact(stride + 1) {
        if row[0] != 0 {
            return Ok(png.to_vec());
        }
        let pixels = &row[1..];
        filtered.push(1); // Sub filter
        for (i, &px) in pixels.iter().enumerate() {
            let left = if i >= 3 { pixels[i - 3] } else { 0 };
            filtered.push(px.wrapping_sub(left));
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&filtered)
        .and_then(|()| z.finish())
        .map_err(|e| format!("png zlib: {e}"))
        .map(|compressed| {
            let mut out = SIG.to_vec();
            let mut chunk = |kind: &[u8; 4], data: &[u8]| {
                out.extend((data.len() as u32).to_be_bytes());
                let mut body = kind.to_vec();
                body.extend_from_slice(data);
                out.extend_from_slice(&body);
                out.extend(glasnost_fmt::mix::crc32(&body).to_be_bytes());
            };
            let mut head = Vec::with_capacity(13);
            head.extend(width.to_be_bytes());
            head.extend(height.to_be_bytes());
            head.extend([8, 2, 0, 0, 0]);
            chunk(b"IHDR", &head);
            chunk(b"IDAT", &compressed);
            chunk(b"IEND", &[]);
            out
        })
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

    #[test]
    fn rgb_png_recompression_shrinks_and_preserves_valid_chunks() {
        let (w, h) = (32u32, 24u32);
        let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
        for y in 0..h {
            raw.push(0);
            for x in 0..w {
                raw.extend_from_slice(&[(x * 4) as u8, (y * 6) as u8, 80]);
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        z.write_all(&raw).unwrap();
        let stored_idat = z.finish().unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut push_chunk = |kind: &[u8; 4], data: &[u8]| {
            png.extend((data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            png.extend_from_slice(&body);
            png.extend(glasnost_fmt::mix::crc32(&body).to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 2, 0, 0, 0]);
        push_chunk(b"IHDR", &ihdr);
        push_chunk(b"IDAT", &stored_idat);
        push_chunk(b"IEND", &[]);

        let smaller = recompress_rgb_png(&png).unwrap();
        assert!(smaller.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(smaller.len() < png.len());
    }
}
