//! `cargo xtask web`: builds the wasm demo into `dist/web` and optionally
//! serves it on 127.0.0.1 (see docs/web.md).

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cargo_metadata::MetadataCommand;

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

static NEXT_UNIQUE_ID: AtomicU64 = AtomicU64::new(0);

fn next_unique_id() -> u64 {
    NEXT_UNIQUE_ID.fetch_add(1, Ordering::Relaxed)
}

fn target_dir_command(root: &Path) -> MetadataCommand {
    let mut cmd = MetadataCommand::new();
    if let Some(cargo) = std::env::var_os("CARGO") {
        cmd.cargo_path(cargo);
    }
    cmd.current_dir(root)
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .other_options(["--locked".to_owned()]);
    cmd
}

fn target_dir_from_cmd(cmd: &MetadataCommand) -> Result<PathBuf, String> {
    let md = cmd
        .exec()
        .map_err(|e| format!("cargo metadata failed: {e}"))?;
    Ok(md.target_directory.into_std_path_buf())
}

/// Cargo's effective target directory, resolved via `cargo metadata --no-deps
/// --locked` so `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` and configured
/// `build.target-dir` are all honoured identically to `cargo build`.
pub fn target_dir(root: &Path) -> Result<PathBuf, String> {
    target_dir_from_cmd(&target_dir_command(root))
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
    run_wasm_opt(wasm, Command::new("wasm-opt"))
}

fn run_wasm_opt(wasm: &Path, mut cmd: Command) -> Result<(), String> {
    let mut opt_name = OsString::from(".");
    opt_name.push(
        wasm.file_name()
            .unwrap_or_else(|| OsStr::new("module.wasm")),
    );
    opt_name.push(format!(".{}-{}.opt", std::process::id(), next_unique_id()));
    let opt = wasm.with_file_name(opt_name);
    let _ = std::fs::remove_file(&opt);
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
        Err(e) => {
            let _ = std::fs::remove_file(&opt);
            return Err(format!("{cmd:?}: {e}"));
        }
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

/// Exclusive advisory file lock serializing access to shared build outputs,
/// pack caches and final publication destinations across concurrent processes.
pub(crate) struct ArtifactLock(File);

impl ArtifactLock {
    /// Acquires an exclusive advisory lock on `path`, creating parent
    /// directories and the lock file as needed.
    pub(crate) fn acquire(path: &Path) -> Result<Self, String> {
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

fn destination_lock_path(dest: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(dest.file_name().expect("publication directory has a name"));
    name.push(".lock");
    dest.with_file_name(name)
}

/// Invocation-private staging directory created atomically inside a parent
/// directory and removed on drop unless published to its final destination.
pub(crate) struct StagingDir {
    path: PathBuf,
    keep: bool,
}

impl StagingDir {
    /// Creates a unique empty directory inside `parent` so it sits on the same
    /// filesystem as sibling destinations.
    pub(crate) fn new(parent: &Path, prefix: &str) -> Result<Self, String> {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let pid = std::process::id();
        for _ in 0..10_000 {
            let n = next_unique_id();
            let path = parent.join(format!(".{prefix}-{pid}-{n}"));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path, keep: false }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err(format!(
            "{}: could not allocate unique staging directory",
            parent.display()
        ))
    }

    /// The path of this staging directory.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Serializes replacement with other publishers and the built-in server.
    /// Between renames `dest` is absent. An interruption can leave the old
    /// build in its sibling backup directory.
    pub(crate) fn publish(self, dest: &Path) -> Result<(), String> {
        let _lock = ArtifactLock::acquire(&destination_lock_path(dest))?;
        self.publish_unlocked(dest)
    }

    /// Replaces `dest` with this staging directory. Callers must already hold
    /// an exclusive [`ArtifactLock`] guarding `dest`.
    pub(crate) fn publish_unlocked(mut self, dest: &Path) -> Result<(), String> {
        let parent = dest
            .parent()
            .ok_or_else(|| format!("{}: destination has no parent", dest.display()))?;
        let name = dest
            .file_name()
            .ok_or_else(|| format!("{}: invalid destination name", dest.display()))?;
        let pid = std::process::id();
        let mut backup = None;
        for _ in 0..10_000 {
            let mut backup_name = OsString::from(".");
            backup_name.push(name);
            backup_name.push(format!(".old-{pid}-{}", next_unique_id()));
            let candidate = parent.join(backup_name);
            match std::fs::symlink_metadata(&candidate) {
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    backup = Some(candidate);
                    break;
                }
                Err(e) => return Err(format!("{}: {e}", candidate.display())),
            }
        }
        let backup = backup
            .ok_or_else(|| format!("{}: could not allocate backup path", parent.display()))?;

        let had_backup = match std::fs::rename(dest, &backup) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                return Err(format!(
                    "stage backup {} -> {}: {e}",
                    dest.display(),
                    backup.display()
                ));
            }
        };
        if let Err(e) = std::fs::rename(&self.path, dest) {
            let error = format!("publish {} -> {}: {e}", self.path.display(), dest.display());
            if had_backup {
                std::fs::rename(&backup, dest).map_err(|rollback| {
                    format!(
                        "{error}, failed to restore backup {}: {rollback}",
                        backup.display()
                    )
                })?;
            }
            return Err(error);
        }
        self.keep = true;
        if had_backup {
            remove_path(&backup);
        }
        Ok(())
    }
}

fn remove_path(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Builds the wasm client (`glasnost-platform-web`) into an invocation-private
/// staging directory `out`, returning the Cargo profile name used
/// (`wasm-release` or `debug`).
///
/// `target_dir` must be the Cargo target directory resolved via [`target_dir`];
/// `cargo build` is invoked with `--target-dir` set to the same path so the
/// built binary, lock file and `wasm-bindgen` input cannot diverge. `out` must
/// be an invocation-private directory (such as a [`StagingDir`]).
///
/// With `viewer == false` (the hosted site), `glasnost-platform-web` is built
/// with `--no-default-features --features start` so `egui`, `egui-wgpu` and
/// the viewer's font stay out of the bundle.
pub fn build_client(
    root: &Path,
    target_dir: &Path,
    release: bool,
    viewer: bool,
    out: &Path,
) -> Result<&'static str, String> {
    let version = locked_wasm_bindgen(root)?;
    check_cli(&version)?;

    let profile = if release { RELEASE_PROFILE } else { "debug" };
    let profile_dir = target_dir.join(TARGET).join(profile);
    let artifact_lock = ArtifactLock::acquire(&profile_dir.join(BUILD_LOCK_NAME))?;

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(root)
        .arg("build")
        .arg("--target-dir")
        .arg(target_dir)
        .args(client_cargo_args(viewer));
    if release {
        build.args(["--profile", RELEASE_PROFILE]);
    }
    run_cmd(&mut build)?;

    let wasm = profile_dir.join(WASM_NAME);
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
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
    let target = target_dir(&root)?;
    let dist = root.join("dist");
    let stage = StagingDir::new(&dist, "web-stage")?;
    let profile = build_client(&root, &target, release, true, stage.path())?;
    for entry in std::fs::read_dir(root.join("web")).map_err(|e| format!("web/: {e}"))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_file() {
            std::fs::copy(&path, stage.path().join(path.file_name().unwrap()))
                .map_err(|e| e.to_string())?;
        }
    }
    let out = dist.join("web");
    stage.publish(&out)?;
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
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("wav") => "audio/wav",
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

fn read_published(dir: &Path, file: &Path) -> std::io::Result<Vec<u8>> {
    let lock = File::open(destination_lock_path(dir))?;
    lock.lock_shared()?;
    std::fs::read(file)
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
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (
            p.split('#').next().unwrap_or(p),
            Some(q.split('#').next().unwrap_or(q)),
        ),
        None => (target.split('#').next().unwrap_or(target), None),
    };
    let trimmed = path.trim_start_matches('/');
    let rel = if trimmed.is_empty() {
        "index.html".to_owned()
    } else if trimmed.ends_with('/') {
        format!("{trimmed}index.html")
    } else {
        trimmed.to_owned()
    };
    let safe = !rel.split('/').any(|seg| seg == ".." || seg.is_empty());
    let file = dir.join(&rel);
    if safe && matches!(method, "GET" | "HEAD") && !path.ends_with('/') && file.is_dir() {
        let loc = match query {
            Some(q) => format!("{path}/?{q}"),
            None => format!("{path}/"),
        };
        write!(
            stream,
            "HTTP/1.1 301 Moved Permanently\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return stream.flush();
    }
    let (status, body, ctype) = match method {
        "GET" | "HEAD" => match safe.then(|| read_published(dir, &file)) {
            Some(Ok(body)) => ("200 OK", body, content_type(&file)),
            _ => ("404 Not Found", b"not found\n".to_vec(), "text/plain"),
        },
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
    fn missing_optimizer_leaves_input_unchanged() {
        let root = StagingDir::new(&std::env::temp_dir(), "glasnost-opt-test").unwrap();
        let wasm = root.path().join("module.wasm");
        std::fs::write(&wasm, b"original").unwrap();
        run_wasm_opt(&wasm, Command::new(root.path().join("missing"))).unwrap();
        assert_eq!(std::fs::read(wasm).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn optimizer_replaces_input_only_with_successful_output_and_cleans_up() {
        let root = StagingDir::new(&std::env::temp_dir(), "glasnost-opt-test").unwrap();
        let wasm = root.path().join("module.wasm");
        for (script, success) in [
            (r#"printf optimized > "$out""#, true),
            (r#"printf partial > "$out"; exit 1"#, false),
            ("exit 0", false),
        ] {
            std::fs::write(&wasm, "original").unwrap();
            let mut cmd = Command::new("sh");
            // wasm-opt receives the output path as its final argument.
            cmd.arg("-c")
                .arg(format!("for out do :; done; {script}"))
                .arg("wasm-opt");
            assert_eq!(run_wasm_opt(&wasm, cmd).is_ok(), success, "{script}");
            assert_eq!(
                std::fs::read_to_string(&wasm).unwrap(),
                if success { "optimized" } else { "original" }
            );
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn server_read_waits_for_replacement_between_renames() {
        let root = StagingDir::new(&std::env::temp_dir(), "glasnost-read-test").unwrap();
        let dest = root.path().join("site");
        let stage = StagingDir::new(root.path(), "site-stage").unwrap();
        std::fs::write(stage.path().join("index.html"), b"new").unwrap();
        std::fs::create_dir(&dest).unwrap();
        let held = ArtifactLock::acquire(&root.path().join(".site.lock")).unwrap();
        std::fs::rename(&dest, root.path().join("backup")).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let dir = dest.clone();
        let reader = std::thread::spawn(move || {
            tx.send(read_published(&dir, &dir.join("index.html")))
                .unwrap();
        });
        assert!(matches!(
            rx.recv_timeout(std::time::Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        std::fs::rename(stage.path(), &dest).unwrap();
        drop(held);
        let body = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(body, b"new");
        reader.join().unwrap();
    }

    #[test]
    fn artifact_lock_excludes_concurrent_handle_until_dropped() {
        let dir = StagingDir::new(&std::env::temp_dir(), "glasnost-xtask-lock-test")
            .expect("create lock test root");
        let lock_path = dir.path().join("nested").join(BUILD_LOCK_NAME);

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

    #[test]
    fn target_dir_honours_cargo_build_target_dir_and_config() {
        let root = workspace::root();
        let resolved = target_dir(&root).expect("resolve workspace target_dir");
        assert!(resolved.is_absolute());

        let custom = std::env::temp_dir().join(format!(
            "glasnost-xtask-build-target-{}-{}",
            std::process::id(),
            next_unique_id()
        ));
        let mut cmd = target_dir_command(&root);
        cmd.env_remove("CARGO_TARGET_DIR")
            .env("CARGO_BUILD_TARGET_DIR", &custom);
        let got = target_dir_from_cmd(&cmd).expect("resolve CARGO_BUILD_TARGET_DIR");
        assert_eq!(got, custom);

        let temp = StagingDir::new(&std::env::temp_dir(), "glasnost-xtask-config-target")
            .expect("create synthetic workspace");
        std::fs::create_dir_all(temp.path().join("src")).expect("create src");
        std::fs::create_dir_all(temp.path().join(".cargo")).expect("create .cargo");
        std::fs::write(
            temp.path().join("Cargo.toml"),
            "[package]\nname = \"dummy\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
        )
        .expect("write Cargo.toml");
        std::fs::write(temp.path().join("src/lib.rs"), "").expect("write lib.rs");
        std::fs::write(
            temp.path().join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"dummy\"\nversion = \"0.0.0\"\n",
        )
        .expect("write Cargo.lock");
        std::fs::write(
            temp.path().join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"configured-target\"\n",
        )
        .expect("write .cargo/config.toml");

        let mut cfg_cmd = target_dir_command(temp.path());
        cfg_cmd
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR");
        let cfg_got = target_dir_from_cmd(&cfg_cmd).expect("resolve build.target-dir");
        let expected = std::fs::canonicalize(temp.path())
            .expect("canonicalize temp workspace")
            .join("configured-target");
        assert_eq!(cfg_got, expected);
    }

    #[test]
    fn staging_dir_is_unique_cleans_up_on_drop_and_serializes_replacement() {
        let root = StagingDir::new(&std::env::temp_dir(), "glasnost-xtask-stage-test")
            .expect("create test root");

        let a = StagingDir::new(root.path(), "web-stage").expect("stage a");
        let b = StagingDir::new(root.path(), "web-stage").expect("stage b");
        assert_ne!(a.path(), b.path());
        assert!(a.path().is_dir());
        assert!(b.path().is_dir());

        let a_path = a.path().to_path_buf();
        drop(a);
        assert!(
            !a_path.exists(),
            "unpublished StagingDir should clean up on drop"
        );

        let lock = root.path().join(".web.lock");
        let dest = root.path().join("web");
        let b_path = b.path().to_path_buf();
        std::fs::write(b_path.join("old.txt"), b"v1").expect("write v1");
        b.publish(&dest).expect("publish first build");
        assert!(!b_path.exists(), "staging dir should be moved into dest");
        assert_eq!(std::fs::read(dest.join("old.txt")).unwrap(), b"v1");

        let c = StagingDir::new(root.path(), "web-stage").expect("stage c");
        let c_path = c.path().to_path_buf();
        std::fs::write(c_path.join("new.txt"), b"v2").expect("write v2");
        c.publish(&dest).expect("replace existing dest");
        assert!(!c_path.exists());
        assert!(
            !dest.join("old.txt").exists(),
            "old files should be replaced"
        );
        assert_eq!(std::fs::read(dest.join("new.txt")).unwrap(), b"v2");
        let leftovers: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().contains(".old-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "backup dir should be cleaned up: {leftovers:?}"
        );

        // Publish failure cleans up the staging dir and leaves an existing dest untouched.
        let not_a_dir = root.path().join("blocker");
        std::fs::write(&not_a_dir, b"file").expect("write blocker file");
        let d = StagingDir::new(root.path(), "web-stage").expect("stage d");
        let d_path = d.path().to_path_buf();
        std::fs::write(d_path.join("broken.txt"), b"nope").expect("write broken");
        assert!(d.publish(&not_a_dir.join("child")).is_err());
        assert!(!d_path.exists(), "failed publish should remove staging dir");

        // Rollback preserves dest if moving the new staging directory into place fails.
        let e = StagingDir::new(root.path(), "web-stage").expect("stage e");
        std::fs::remove_dir_all(e.path()).expect("simulate missing stage");
        assert!(e.publish(&dest).is_err());
        assert_eq!(
            std::fs::read(dest.join("new.txt")).unwrap(),
            b"v2",
            "existing dest must be restored when publish rename fails"
        );

        // Publication blocks while another holder owns the destination lock.
        let held = ArtifactLock::acquire(&lock).expect("hold destination lock");
        let f = StagingDir::new(root.path(), "web-stage").expect("stage f");
        std::fs::write(f.path().join("latest.txt"), b"v3").expect("write v3");
        let (tx, rx) = std::sync::mpsc::channel();
        let dest_clone = dest.clone();
        let publisher = std::thread::spawn(move || {
            let res = f.publish(&dest_clone);
            let _ = tx.send(res);
        });
        assert!(
            matches!(
                rx.recv_timeout(std::time::Duration::from_millis(50)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ),
            "publish should wait while destination lock is held"
        );
        drop(held);
        let published = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("publish should complete after lock release");
        published.expect("publish succeeds once lock is released");
        publisher.join().expect("publisher thread joins cleanly");
        assert_eq!(std::fs::read(dest.join("latest.txt")).unwrap(), b"v3");
    }
}
