//! `cargo xtask web`: builds the wasm demo into `dist/web` and optionally
//! serves it on 127.0.0.1 (see docs/web.md).

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::workspace;

pub const PACKAGE: &str = "glasnost-platform-web";
const WASM_NAME: &str = "glasnost_platform_web.wasm";
const BUILD_LOCK_NAME: &str = ".glasnost-web-build.lock";
pub const TARGET: &str = "wasm32-unknown-unknown";
/// Cargo profile used for release wasm builds (`Cargo.toml`).
pub const RELEASE_PROFILE: &str = "wasm-release";
/// What `wasm-bindgen` makes of [`WASM_NAME`].
pub const JS_NAME: &str = "glasnost_platform_web.js";
pub const BOUND_WASM_NAME: &str = "glasnost_platform_web_bg.wasm";

/// The `wasm-bindgen` version pinned in Cargo.lock.
fn locked_wasm_bindgen(root: &Path) -> Result<String, String> {
    let lock =
        std::fs::read_to_string(root.join("Cargo.lock")).map_err(|e| format!("Cargo.lock: {e}"))?;
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if line == "name = \"wasm-bindgen\""
            && let Some(v) = lines.next().and_then(|l| l.strip_prefix("version = \""))
        {
            return Ok(v.trim_end_matches('"').to_owned());
        }
    }
    Err("wasm-bindgen is not in Cargo.lock".into())
}

fn check_cli(version: &str) -> Result<(), String> {
    let install = format!("cargo install wasm-bindgen-cli --version {version} --locked");
    let out = Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .map_err(|_| format!("wasm-bindgen not found; install it with `{install}`"))?;
    let found = String::from_utf8_lossy(&out.stdout);
    let found = found.split_whitespace().nth(1).unwrap_or("?");
    if found != version {
        return Err(format!(
            "wasm-bindgen CLI is {found}, Cargo.lock has {version}; run `{install}`"
        ));
    }
    Ok(())
}

pub fn run_cmd(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?} failed with {status}"))
    }
}

/// Cargo's own target directory: `CARGO_TARGET_DIR` when set (relative to
/// the workspace root, or absolute), else `target`.
pub fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |d| root.join(d))
}

/// Arguments passed to `wasm-bindgen` for a debug or release build.
/// Release builds strip the debug `name` and telemetry `producers` custom
/// sections; debug builds keep them for stack traces.
fn wasm_bindgen_args(release: bool) -> Vec<&'static str> {
    let mut args = vec!["--target", "web", "--no-typescript"];
    if release {
        args.extend(["--remove-name-section", "--remove-producers-section"]);
    }
    args
}

/// Runs `wasm-opt -Os` on `wasm` when `wasm-opt` is installed on `PATH`.
/// Skips silently when `wasm-opt` is not installed so CI and local setups
/// without Binaryen still succeed.
fn maybe_wasm_opt(wasm: &Path) -> Result<(), String> {
    let opt = wasm.with_extension("wasm.opt");
    let _ = std::fs::remove_file(&opt);
    let mut cmd = Command::new("wasm-opt");
    cmd.args([
        "-Os",
        "--enable-bulk-memory",
        "--enable-mutable-globals",
        "--enable-nontrapping-float-to-int",
        "--enable-sign-ext",
        "--enable-reference-types",
        "--enable-multivalue",
    ])
    .arg(wasm)
    .arg("-o")
    .arg(&opt);
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{cmd:?}: {e}")),
    };
    if !status.success() {
        let _ = std::fs::remove_file(&opt);
        return Err(format!("{cmd:?} failed with {status}"));
    }
    std::fs::rename(&opt, wasm).map_err(|e| {
        let _ = std::fs::remove_file(&opt);
        format!("replace {}: {e}", wasm.display())
    })
}

/// Cargo feature selection arguments for the web client.
///
/// With `viewer == false` (the hosted site), disables default features and
/// enables only `start` so `egui`, `egui-wgpu` and the viewer's font stay out
/// of both the bundle and the licence inventory.
pub fn client_feature_args(viewer: bool) -> &'static [&'static str] {
    if viewer {
        &[]
    } else {
        &["--no-default-features", "--features", "start"]
    }
}

/// Shared Cargo arguments selecting the web client package, target, lockfile
/// enforcement and feature set. Used by both `cargo build` and `cargo tree`
/// so the built binary and generated `licenses.txt` cannot diverge.
pub fn client_cargo_args(viewer: bool) -> Vec<&'static str> {
    let mut args = vec!["--locked", "--package", PACKAGE, "--target", TARGET];
    args.extend_from_slice(client_feature_args(viewer));
    args
}

/// Exclusive advisory lock guarding `target/<target>/<profile>/glasnost_platform_web.wasm`
/// across `cargo build` and `wasm-bindgen` so concurrent viewer and hosted-site
/// builds cannot overwrite each other's intermediate `.wasm` binary.
struct ArtifactLock(File);

impl ArtifactLock {
    fn acquire(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        file.lock()
            .map_err(|e| format!("lock {}: {e}", path.display()))?;
        Ok(Self(file))
    }
}

impl Drop for ArtifactLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Builds the wasm client (`glasnost-platform-web`) into `out`, returning the
/// Cargo profile name used (`wasm-release` or `debug`).
///
/// With `viewer == false` (the hosted site), `glasnost-platform-web` is built
/// with `--no-default-features --features start` so `egui`, `egui-wgpu` and
/// the viewer's font stay out of the bundle.
pub fn build_client(release: bool, viewer: bool, out: &Path) -> Result<&'static str, String> {
    let root = workspace::root();
    let version = locked_wasm_bindgen(&root)?;
    check_cli(&version)?;

    let profile = if release { RELEASE_PROFILE } else { "debug" };
    let profile_dir = target_dir(&root).join(TARGET).join(profile);
    let artifact_lock = ArtifactLock::acquire(&profile_dir.join(BUILD_LOCK_NAME))?;

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(&root)
        .arg("build")
        .args(client_cargo_args(viewer));
    if release {
        build.args(["--profile", RELEASE_PROFILE]);
    }
    run_cmd(&mut build)?;

    let wasm = profile_dir.join(WASM_NAME);
    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    run_cmd(
        Command::new("wasm-bindgen")
            .args(wasm_bindgen_args(release))
            .arg("--out-dir")
            .arg(out)
            .arg(&wasm),
    )?;
    drop(artifact_lock);

    if release {
        maybe_wasm_opt(&out.join(BOUND_WASM_NAME))?;
    }
    Ok(profile)
}

/// Builds the demo and viewer into `dist/web`. Returns the output directory.
pub fn build(release: bool) -> Result<PathBuf, String> {
    let root = workspace::root();
    let out = root.join("dist/web");
    let profile = build_client(release, true, &out)?;
    for entry in std::fs::read_dir(root.join("web")).map_err(|e| format!("web/: {e}"))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_file() {
            std::fs::copy(&path, out.join(path.file_name().unwrap())).map_err(|e| e.to_string())?;
        }
    }
    println!("built {} ({profile})", workspace::rel(&out));
    Ok(out)
}

/// `cargo xtask web [--release] [--serve] [--port N]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let mut release = false;
    let mut serve_it = false;
    let mut port: u16 = 8000;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--release" => release = true,
            "--serve" => serve_it = true,
            "--port" => {
                port = it
                    .next()
                    .and_then(|p| p.parse().ok())
                    .ok_or("--port needs a number")?;
            }
            other => return Err(format!("web: unknown argument {other:?}")),
        }
    }
    let out = build(release)?;
    if serve_it {
        serve(&out, port)?;
    }
    Ok(())
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A minimal static file server for local testing: GET only, loopback only,
/// no caching.
pub fn serve(dir: &Path, port: u16) -> Result<(), String> {
    let listener =
        TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e}"))?;
    println!(
        "serving {} at http://127.0.0.1:{port}/ (Ctrl-C to stop)",
        workspace::rel(dir)
    );
    println!("force a backend with ?backend=webgl2 or ?backend=webgpu");
    for stream in listener.incoming().flatten() {
        if let Err(e) = respond(dir, stream) {
            eprintln!("request failed: {e}");
        }
    }
    Ok(())
}

fn respond(dir: &Path, mut stream: TcpStream) -> std::io::Result<()> {
    let mut request_line = String::new();
    let mut reader = BufReader::new(stream.try_clone()?);
    reader.read_line(&mut request_line)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header == "\r\n" || header == "\n" {
            break;
        }
    }
    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let rel = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let file = dir.join(rel);
    let safe = !rel.split('/').any(|seg| seg == ".." || seg.is_empty());
    let (status, body, ctype) = match (method, safe, std::fs::read(&file)) {
        ("GET" | "HEAD", true, Ok(body)) => ("200 OK", body, content_type(&file)),
        ("GET" | "HEAD", _, _) => ("404 Not Found", b"not found\n".to_vec(), "text/plain"),
        _ => (
            "405 Method Not Allowed",
            b"GET only\n".to_vec(),
            "text/plain",
        ),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if method != "HEAD" {
        stream.write_all(&body)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_strips_name_and_producers_sections_while_debug_keeps_them() {
        let release = wasm_bindgen_args(true);
        assert!(release.contains(&"--remove-name-section"));
        assert!(release.contains(&"--remove-producers-section"));

        let debug = wasm_bindgen_args(false);
        assert!(!debug.contains(&"--remove-name-section"));
        assert!(!debug.contains(&"--remove-producers-section"));
    }

    #[test]
    fn client_feature_and_cargo_args_match_variant() {
        assert!(client_feature_args(true).is_empty());
        assert_eq!(
            client_feature_args(false),
            &["--no-default-features", "--features", "start"]
        );

        let viewer_args = client_cargo_args(true);
        assert!(viewer_args.contains(&"--locked"));
        assert!(viewer_args.contains(&PACKAGE));
        assert!(viewer_args.contains(&TARGET));
        assert!(!viewer_args.contains(&"--no-default-features"));

        let site_args = client_cargo_args(false);
        assert!(site_args.contains(&"--locked"));
        assert!(site_args.contains(&PACKAGE));
        assert!(site_args.contains(&TARGET));
        assert!(site_args.ends_with(client_feature_args(false)));
    }

    #[test]
    fn artifact_lock_excludes_concurrent_handle_until_dropped() {
        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("glasnost-xtask-lock-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        let lock_path = dir.0.join("nested").join(BUILD_LOCK_NAME);

        let guard = ArtifactLock::acquire(&lock_path).expect("acquire lock");
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .expect("open lock file");
        assert!(
            matches!(contender.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "second handle should see WouldBlock while ArtifactLock is held"
        );
        drop(contender);
        drop(guard);

        let reacquired = ArtifactLock::acquire(&lock_path).expect("reacquire lock after drop");
        drop(reacquired);
    }
}
