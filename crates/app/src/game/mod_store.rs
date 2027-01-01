//! Persistent storage for the local mod library and load-order profiles.
//!
//! Desktop builds keep `<config>/glasnost/mods.json` alongside cached archives
//! `<config>/glasnost/mods/<sha256>.zip` using atomic write-and-rename and
//! SHA-256 verification. Browser builds hydrate and persist asynchronously
//! through IndexedDB (`web/mod-store.js`). Tests use [`MemoryModStore`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use glasnost_net::lobby::content::{FileInfo, valid_label};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::mod_package::{LOCAL_MAX_MODS, MAX_BYTES, MAX_PROFILES, ModLibrary, ModProfile, Work};

/// Current JSON schema version for persisted mod library state.
pub const SCHEMA: u32 = 1;

/// Maximum JSON size accepted for `mods.json` (256 KiB).
pub const MAX_STATE_BYTES: usize = 256 * 1024;

/// Returns whether `s` is a strictly valid 64-character lowercase hex SHA-256 digest.
///
/// Rejects path separators, uppercase hex, whitespace and any other character so
/// validated digests can never traverse directories when used as filenames.
pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_sha256_hex(s: &str) -> Option<[u8; 32]> {
    if !valid_sha256(s) {
        return None;
    }
    let hex_val = |b: u8| match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        _ => unreachable!("validated by valid_sha256"),
    };
    let mut out = [0u8; 32];
    let bytes = s.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (hex_val(bytes[2 * i]) << 4) | hex_val(bytes[2 * i + 1]);
    }
    Some(out)
}

/// Computes the lowercase 64-character hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    glasnost_net::sim::hex(&digest)
}

/// One installed mod entry persisted in [`PersistedState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedEntry {
    /// Lowercase 64-character hex SHA-256 of the mod ZIP archive.
    pub sha256: String,
    /// Display name of the mod at the time it was persisted.
    pub name: String,
    /// Whether the mod is enabled in the active load order.
    pub enabled: bool,
}

/// Serialized local mod library metadata and saved load-order profiles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedState {
    /// Schema version (must equal [`SCHEMA`]).
    pub schema: u32,
    /// Installed mods in load order (at most [`LOCAL_MAX_MODS`]).
    #[serde(default)]
    pub entries: Vec<PersistedEntry>,
    /// Saved load-order profiles (at most [`MAX_PROFILES`]).
    #[serde(default)]
    pub profiles: Vec<ModProfile>,
    /// Name of the currently active profile, if any.
    #[serde(default)]
    pub active_profile: Option<String>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            entries: Vec::new(),
            profiles: Vec::new(),
            active_profile: None,
        }
    }
}

impl PersistedState {
    /// Build a [`PersistedState`] snapshot from a [`ModLibrary`].
    pub fn from_library(library: &ModLibrary) -> Self {
        let entries = library
            .entries
            .iter()
            .map(|e| PersistedEntry {
                sha256: e.package.sha256_hex(),
                name: e.package.name().to_owned(),
                enabled: e.enabled,
            })
            .collect();
        Self {
            schema: SCHEMA,
            entries,
            profiles: library.profiles.clone(),
            active_profile: library.active_profile.clone(),
        }
    }

    /// Parse and strictly validate a JSON string into [`PersistedState`].
    pub fn parse_json(text: &str) -> Result<Self, String> {
        if text.len() > MAX_STATE_BYTES {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        if !text.trim_start().starts_with('{') {
            return Err("persisted mod metadata must be a JSON object".into());
        }
        let state: Self =
            serde_json::from_str(text).map_err(|e| format!("invalid persisted mod JSON: {e}"))?;
        state.validate()?;
        Ok(state)
    }

    /// Serialize this state to JSON after validating it.
    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| format!("serialize mod state: {e}"))
    }

    /// Strictly validate schema version, digests, labels, caps and uniqueness.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!("unsupported persisted mod schema {}", self.schema));
        }
        if self.entries.len() > LOCAL_MAX_MODS {
            return Err(format!(
                "persisted library has {} entries (max {LOCAL_MAX_MODS})",
                self.entries.len()
            ));
        }
        let mut seen_digests = BTreeSet::new();
        let mut seen_names = BTreeSet::new();
        for entry in &self.entries {
            if !valid_sha256(&entry.sha256) {
                return Err("persisted entry has invalid sha256 digest".into());
            }
            if !valid_label(&entry.name, 32) {
                return Err("persisted entry has invalid mod name".into());
            }
            if !seen_digests.insert(entry.sha256.as_str()) {
                return Err("duplicate sha256 in persisted entries".into());
            }
            if !seen_names.insert(entry.name.to_ascii_lowercase()) {
                return Err("duplicate mod name in persisted entries".into());
            }
        }
        if self.profiles.len() > MAX_PROFILES {
            return Err(format!(
                "persisted library has {} profiles (max {MAX_PROFILES})",
                self.profiles.len()
            ));
        }
        let mut seen_profiles = BTreeSet::new();
        for profile in &self.profiles {
            if !valid_label(&profile.name, 24) {
                return Err("persisted profile has invalid name".into());
            }
            if !seen_profiles.insert(profile.name.to_ascii_lowercase()) {
                return Err("duplicate persisted profile name".into());
            }
            if profile.entries.len() > LOCAL_MAX_MODS {
                return Err("persisted profile exceeds local mod limit".into());
            }
            let mut profile_digests = BTreeSet::new();
            for pe in &profile.entries {
                if !valid_sha256(&pe.sha256) {
                    return Err("persisted profile entry has invalid sha256 digest".into());
                }
                if !profile_digests.insert(pe.sha256.as_str()) {
                    return Err("duplicate sha256 in persisted profile".into());
                }
            }
        }
        if let Some(active) = &self.active_profile {
            if !valid_label(active, 24) {
                return Err("persisted active_profile has invalid name".into());
            }
            if !seen_profiles.contains(&active.to_ascii_lowercase()) {
                return Err("persisted active_profile does not match any saved profile".into());
            }
        }
        Ok(())
    }

    /// All SHA-256 digests referenced by currently installed entries.
    ///
    /// Profiles only reorder and toggle installed entries (uninstalled digests
    /// are ignored on apply), so removed archives are never pinned by old profiles.
    pub fn referenced_digests(&self) -> BTreeSet<String> {
        self.entries.iter().map(|e| e.sha256.clone()).collect()
    }
}

/// Outcome of loading one cached mod ZIP from persistent storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZipLoad {
    /// Verified archive bytes loaded cleanly.
    Present(Bytes),
    /// Archive file is absent.
    Missing,
    /// Stored entry failed integrity, file-type, or size checks.
    Corrupt(String),
    /// Transient filesystem or storage I/O failure.
    IoError(String),
}

/// Outcome of hydrating a persisted mod library at startup.
pub(in crate::game) enum HydrateOutcome {
    /// No saved mod library exists yet.
    Empty,
    /// Saved mod library loaded (possibly with warnings or transient archive I/O errors).
    Loaded(Hydrated),
    /// Saved metadata could not be read or parsed; storage must stay read-only.
    Failed(String),
}

/// Persistent storage backend for the local mod library and load-order profiles.
pub trait ModStore {
    /// Reads the persisted metadata, or `Ok(None)` when nothing has been saved yet.
    fn load_state(&self) -> Result<Option<PersistedState>, String>;

    /// Reads and checksum-verifies the raw ZIP bytes for a validated SHA-256 digest.
    fn load_zip(&self, sha256: &str) -> ZipLoad;

    /// Persists the library metadata and any new archives, garbage-collecting
    /// unreferenced archives.
    fn save(&self, state: &PersistedState, zips: &[(String, Bytes)]) -> Result<(), String>;
}

/// Result of hydrating a [`ModLibrary`] from persisted metadata and archives.
pub(in crate::game) struct Hydrated {
    pub library: ModLibrary,
    pub warnings: Vec<String>,
    pub had_io_error: bool,
}

/// Async hydration shared by desktop and web: validates each archive's SHA-256
/// once and imports valid entries while skipping missing/corrupt ones gracefully.
///
/// When `preverified` is true, the caller (`ModStore::load_zip`) already verified
/// each archive's SHA-256 digest against `entry.sha256`.
pub(in crate::game) async fn hydrate_library(
    state: PersistedState,
    zips: BTreeMap<String, ZipLoad>,
    preverified: bool,
    work: &mut Work,
) -> Hydrated {
    let mut library = ModLibrary::default();
    let mut warnings = Vec::new();
    let mut had_io_error = false;
    for entry in &state.entries {
        let bytes = match zips.get(&entry.sha256) {
            Some(ZipLoad::Present(bytes)) => bytes.clone(),
            Some(ZipLoad::Missing) | None => {
                warnings.push(format!("Skipped missing mod '{}'.", entry.name));
                continue;
            }
            Some(ZipLoad::Corrupt(why)) => {
                warnings.push(format!("Skipped corrupt mod '{}': {why}.", entry.name));
                continue;
            }
            Some(ZipLoad::IoError(why)) => {
                had_io_error = true;
                warnings.push(format!("Could not read mod '{}': {why}.", entry.name));
                continue;
            }
        };
        if bytes.len() > MAX_BYTES {
            warnings.push(format!("Skipped oversized mod '{}'.", entry.name));
            continue;
        }
        let file_info = if preverified {
            let Some(digest) = parse_sha256_hex(&entry.sha256) else {
                warnings.push(format!("Skipped mod '{}' (invalid digest).", entry.name));
                continue;
            };
            FileInfo {
                len: bytes.len() as u32,
                digest,
            }
        } else {
            let info = match work.file_info(&bytes).await {
                Ok(info) => info,
                Err(why) => {
                    warnings.push(format!("Skipped mod '{}': {why}", entry.name));
                    continue;
                }
            };
            if glasnost_net::sim::hex(&info.digest) != entry.sha256 {
                warnings.push(format!("Skipped mod '{}' (checksum mismatch).", entry.name));
                continue;
            }
            info
        };
        match library.import_hashed(bytes, file_info, work).await {
            Ok(()) => {
                if let Some(last) = library.entries.last_mut() {
                    last.enabled = entry.enabled;
                }
            }
            Err(why) => {
                warnings.push(format!("Skipped mod '{}': {why}", entry.name));
            }
        }
    }
    library.profiles = state.profiles;
    library.active_profile = state.active_profile;
    Hydrated {
        library,
        warnings,
        had_io_error,
    }
}

/// Synchronously load and hydrate a [`ModLibrary`] from a [`ModStore`] (desktop & tests).
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::game) fn hydrate_from_store(store: &dyn ModStore) -> HydrateOutcome {
    let state = match store.load_state() {
        Ok(Some(state)) => state,
        Ok(None) => return HydrateOutcome::Empty,
        Err(why) => {
            log::warn!("could not read persisted mod state: {why}");
            return HydrateOutcome::Failed(why);
        }
    };
    let mut zips = BTreeMap::new();
    for entry in &state.entries {
        if !zips.contains_key(&entry.sha256) {
            zips.insert(entry.sha256.clone(), store.load_zip(&entry.sha256));
        }
    }
    HydrateOutcome::Loaded(pollster::block_on(Box::pin(hydrate_library(
        state,
        zips,
        true,
        &mut Work::default(),
    ))))
}

/// Collect unique `(sha256, Bytes)` archive pairs from a [`ModLibrary`] for saving.
pub(in crate::game) fn collect_library_zips(library: &ModLibrary) -> Vec<(String, Bytes)> {
    let mut seen = BTreeSet::new();
    let mut zips = Vec::with_capacity(library.entries.len());
    for entry in &library.entries {
        let sha = entry.package.sha256_hex();
        if seen.insert(sha.clone()) {
            zips.push((sha, entry.package.archive.clone()));
        }
    }
    zips
}

#[cfg(not(target_arch = "wasm32"))]
struct StoreLock(std::fs::File);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Desktop filesystem implementation backed by `<dir>/mods.json` and `<dir>/mods/<sha256>.zip`.
#[cfg(not(target_arch = "wasm32"))]
pub struct FileModStore {
    dir: std::path::PathBuf,
    base_state: Mutex<Option<Option<String>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileModStore {
    /// Creates a store rooted at `dir` (typically `<config>/glasnost`).
    pub fn new(dir: std::path::PathBuf) -> Self {
        Self {
            dir,
            base_state: Mutex::new(None),
        }
    }

    fn state_path(&self) -> std::path::PathBuf {
        self.dir.join("mods.json")
    }

    fn lock_path(&self) -> std::path::PathBuf {
        self.dir.join("mods.lock")
    }

    fn zips_dir(&self) -> std::path::PathBuf {
        self.dir.join("mods")
    }

    fn acquire_lock(&self) -> Result<StoreLock, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())
            .map_err(|e| e.to_string())?;
        file.lock().map_err(|e| e.to_string())?;
        Ok(StoreLock(file))
    }

    fn read_raw_state(&self) -> Result<Option<String>, String> {
        use std::io::Read;

        let path = self.state_path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if !meta.file_type().is_file() {
            return Err("stored mod state is not a regular file".into());
        }
        if meta.len() > MAX_STATE_BYTES as u64 {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let file_meta = file.metadata().map_err(|e| e.to_string())?;
        if !file_meta.is_file() {
            return Err("stored mod state is not a regular file".into());
        }
        if file_meta.len() > MAX_STATE_BYTES as u64 {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        let mut bytes = Vec::with_capacity(file_meta.len() as usize);
        file.take(MAX_STATE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| "persisted mod metadata is not valid UTF-8".to_owned())?;
        Ok(Some(text))
    }

    fn zip_path(&self, sha256: &str) -> Result<std::path::PathBuf, String> {
        if !valid_sha256(sha256) {
            return Err("invalid sha256 digest".into());
        }
        Ok(self.zips_dir().join(format!("{sha256}.zip")))
    }

    fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};

        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let base = path
            .file_name()
            .ok_or_else(|| "invalid target filename".to_owned())?;
        let pid = std::process::id();
        let (tmp, mut file) = loop {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut tmp_name = base.to_os_string();
            tmp_name.push(format!(".tmp.{pid}.{seq}"));
            let tmp = path.with_file_name(tmp_name);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
            {
                Ok(file) => break (tmp, file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        };
        if let Err(e) = file.write_all(bytes).and_then(|()| file.flush()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        drop(file);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }

    fn file_matches_sha256(path: &std::path::Path, expected_len: u64, expected_sha: &str) -> bool {
        use std::io::Read;

        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if !meta.file_type().is_file() || meta.len() != expected_len {
            return false;
        }
        let Ok(mut file) = std::fs::File::open(path) else {
            return false;
        };
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    total = total.saturating_add(n as u64);
                    if total > expected_len {
                        return false;
                    }
                    hasher.update(&buf[..n]);
                }
                Err(_) => return false,
            }
        }
        if total != expected_len {
            return false;
        }
        let digest: [u8; 32] = hasher.finalize().into();
        glasnost_net::sim::hex(&digest) == expected_sha
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ModStore for FileModStore {
    fn load_state(&self) -> Result<Option<PersistedState>, String> {
        let _lock = self.acquire_lock()?;
        match self.read_raw_state()? {
            None => {
                *self.base_state.lock().expect("file mod store lock") = Some(None);
                Ok(None)
            }
            Some(text) => {
                let parsed = PersistedState::parse_json(&text)?;
                *self.base_state.lock().expect("file mod store lock") = Some(Some(text));
                Ok(Some(parsed))
            }
        }
    }

    fn load_zip(&self, sha256: &str) -> ZipLoad {
        use std::io::Read;

        let path = match self.zip_path(sha256) {
            Ok(p) => p,
            Err(why) => return ZipLoad::Corrupt(why),
        };
        let link_meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ZipLoad::Missing,
            Err(e) => return ZipLoad::IoError(e.to_string()),
        };
        if !link_meta.file_type().is_file() {
            return ZipLoad::Corrupt("stored mod entry is not a regular file".into());
        }
        if link_meta.len() > MAX_BYTES as u64 {
            return ZipLoad::Corrupt("stored mod ZIP exceeds 64 MiB limit".into());
        }
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ZipLoad::Missing,
            Err(e) => return ZipLoad::IoError(e.to_string()),
        };
        let meta = match file.metadata() {
            Ok(m) => m,
            Err(e) => return ZipLoad::IoError(e.to_string()),
        };
        if !meta.is_file() {
            return ZipLoad::Corrupt("stored mod entry is not a regular file".into());
        }
        if meta.len() > MAX_BYTES as u64 {
            return ZipLoad::Corrupt("stored mod ZIP exceeds 64 MiB limit".into());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        if let Err(e) = file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes) {
            return ZipLoad::IoError(e.to_string());
        }
        if bytes.len() > MAX_BYTES {
            return ZipLoad::Corrupt("stored mod ZIP exceeds 64 MiB limit".into());
        }
        if sha256_hex(&bytes) != sha256 {
            return ZipLoad::Corrupt("stored mod ZIP checksum mismatch".into());
        }
        ZipLoad::Present(Bytes::from(bytes))
    }

    fn save(&self, state: &PersistedState, zips: &[(String, Bytes)]) -> Result<(), String> {
        let json = state.to_json()?;
        let _lock = self.acquire_lock()?;
        let expected_raw = self
            .base_state
            .lock()
            .expect("file mod store lock")
            .clone()
            .ok_or_else(|| {
                "Saved mod list changed in another session. Restart to sync before saving."
                    .to_owned()
            })?;
        let current_raw = self.read_raw_state()?;
        if current_raw != expected_raw {
            return Err(
                "Saved mod list changed in another session. Restart to sync before saving.".into(),
            );
        }
        // Write any missing or corrupted archives before atomically updating mods.json.
        for (sha, bytes) in zips {
            let path = self.zip_path(sha)?;
            if !Self::file_matches_sha256(&path, bytes.len() as u64, sha) {
                Self::atomic_write(&path, bytes)?;
            }
        }
        Self::atomic_write(&self.state_path(), json.as_bytes())?;
        // Garbage-collect unreferenced 64-hex `.zip` files only.
        let referenced = state.referenced_digests();
        if let Ok(entries) = std::fs::read_dir(self.zips_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !entry.file_type().ok().is_some_and(|t| t.is_file()) {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(stem) = name.strip_suffix(".zip") else {
                    continue;
                };
                if valid_sha256(stem) && !referenced.contains(stem) {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        *self.base_state.lock().expect("file mod store lock") = Some(Some(json));
        Ok(())
    }
}

/// Platform mod store on desktop (`<config>/glasnost`); `None` when no config directory exists.
#[cfg(not(target_arch = "wasm32"))]
pub fn platform_mod_store() -> Option<Box<dyn ModStore>> {
    let dir = crate::settings::config_dir()?;
    Some(Box::new(FileModStore::new(dir)))
}

#[derive(Default)]
struct MemoryInner {
    state: Option<String>,
    zips: BTreeMap<String, Bytes>,
    load_state_error: Option<String>,
    zip_io_errors: BTreeMap<String, String>,
    save_error: Option<String>,
}

/// In-memory [`ModStore`] for unit and integration tests (never touches disk).
#[derive(Clone, Default)]
pub struct MemoryModStore {
    inner: Arc<Mutex<MemoryInner>>,
}

impl MemoryModStore {
    /// Creates an empty in-memory mod store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the currently stored [`PersistedState`], if any.
    pub fn state(&self) -> Option<PersistedState> {
        let guard = self.inner.lock().expect("memory mod store lock");
        guard
            .state
            .as_deref()
            .and_then(|s| PersistedState::parse_json(s).ok())
    }

    /// Returns all ZIP SHA-256 keys currently retained in memory.
    pub fn zip_keys(&self) -> Vec<String> {
        let guard = self.inner.lock().expect("memory mod store lock");
        guard.zips.keys().cloned().collect()
    }

    /// Overwrites a stored ZIP with arbitrary bytes (for corruption resilience tests).
    pub fn corrupt_zip(&self, sha256: &str, bytes: Bytes) {
        let mut guard = self.inner.lock().expect("memory mod store lock");
        guard.zips.insert(sha256.to_owned(), bytes);
    }

    /// Deletes a stored ZIP (for missing-file resilience tests).
    pub fn remove_zip(&self, sha256: &str) {
        let mut guard = self.inner.lock().expect("memory mod store lock");
        guard.zips.remove(sha256);
    }

    /// Forces `load_state` to return `Err(err)` when `Some` (for read-only guard tests).
    pub fn set_load_state_error(&self, err: Option<String>) {
        let mut guard = self.inner.lock().expect("memory mod store lock");
        guard.load_state_error = err;
    }

    /// Forces `load_zip(sha256)` to return [`ZipLoad::IoError`] when `Some` (for transient I/O tests).
    pub fn set_zip_io_error(&self, sha256: &str, err: Option<String>) {
        let mut guard = self.inner.lock().expect("memory mod store lock");
        match err {
            Some(why) => {
                guard.zip_io_errors.insert(sha256.to_owned(), why);
            }
            None => {
                guard.zip_io_errors.remove(sha256);
            }
        }
    }

    /// Forces `save` to return `Err(err)` when `Some` (for write-failure notice tests).
    pub fn set_save_error(&self, err: Option<String>) {
        let mut guard = self.inner.lock().expect("memory mod store lock");
        guard.save_error = err;
    }
}

impl ModStore for MemoryModStore {
    fn load_state(&self) -> Result<Option<PersistedState>, String> {
        let guard = self.inner.lock().expect("memory mod store lock");
        if let Some(err) = &guard.load_state_error {
            return Err(err.clone());
        }
        match &guard.state {
            Some(text) => PersistedState::parse_json(text).map(Some),
            None => Ok(None),
        }
    }

    fn load_zip(&self, sha256: &str) -> ZipLoad {
        if !valid_sha256(sha256) {
            return ZipLoad::Corrupt("invalid sha256 digest".into());
        }
        let guard = self.inner.lock().expect("memory mod store lock");
        if let Some(err) = guard.zip_io_errors.get(sha256) {
            return ZipLoad::IoError(err.clone());
        }
        let Some(bytes) = guard.zips.get(sha256).cloned() else {
            return ZipLoad::Missing;
        };
        if sha256_hex(&bytes) != sha256 {
            return ZipLoad::Corrupt("stored mod ZIP checksum mismatch".into());
        }
        ZipLoad::Present(bytes)
    }

    fn save(&self, state: &PersistedState, zips: &[(String, Bytes)]) -> Result<(), String> {
        let json = state.to_json()?;
        for (sha, _) in zips {
            if !valid_sha256(sha) {
                return Err("invalid sha256 digest".into());
            }
        }
        let mut guard = self.inner.lock().expect("memory mod store lock");
        if let Some(err) = &guard.save_error {
            return Err(err.clone());
        }
        for (sha, bytes) in zips {
            guard.zips.insert(sha.clone(), bytes.clone());
        }
        guard.state = Some(json);
        let referenced = state.referenced_digests();
        guard.zips.retain(|k, _| referenced.contains(k));
        Ok(())
    }
}

/// Immutable byte buffer for persisted mod ZIP archives.
#[cfg(target_arch = "wasm32")]
pub type ArchiveBytes = Bytes;

/// Callback invoked once after hydration with digests that passed verification and import.
#[cfg(target_arch = "wasm32")]
pub type VerifiedCallback = Box<dyn FnOnce(&[String])>;

/// Raw metadata JSON and ZIP blobs loaded from browser IndexedDB.
#[cfg(target_arch = "wasm32")]
pub struct RawPersisted {
    /// Raw JSON metadata string from IndexedDB.
    pub state_json: String,
    /// Loaded ZIP payloads keyed by lowercase SHA-256 hex.
    pub zips: Vec<(String, ArchiveBytes)>,
    /// Invoked once after hydration with digests that passed SHA-256 verification and import.
    pub on_verified: Option<VerifiedCallback>,
}

/// Queued asynchronous save payload for browser IndexedDB.
#[cfg(target_arch = "wasm32")]
pub(in crate::game) struct PendingSave {
    pub state_json: String,
    pub zips: Vec<(String, Bytes)>,
    pub keep: Vec<String>,
}

/// Boxed future returning loaded browser mod persistence data.
#[cfg(target_arch = "wasm32")]
pub type WebLoadFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<RawPersisted>, String>>>>;

/// Boxed future completing an asynchronous browser mod persistence write.
#[cfg(target_arch = "wasm32")]
pub type WebSaveFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>>>>;

/// Function pointer type for loading persisted browser mod library data.
#[cfg(target_arch = "wasm32")]
pub type WebLoadFn = fn() -> WebLoadFuture;

/// Function pointer type for saving persisted browser mod library data.
#[cfg(target_arch = "wasm32")]
pub type WebSaveFn = fn(String, Vec<(String, ArchiveBytes)>, Vec<String>) -> WebSaveFuture;

/// Async IndexedDB persistence hooks supplied by the web platform shell.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
pub struct WebModStore {
    /// Asynchronously reads persisted state JSON and ZIP blobs from IndexedDB.
    pub load: WebLoadFn,
    /// Asynchronously writes state JSON and ZIP blobs to IndexedDB and prunes unreferenced ZIPs.
    pub save: WebSaveFn,
}

#[cfg(target_arch = "wasm32")]
impl std::fmt::Debug for WebModStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebModStore").finish_non_exhaustive()
    }
}

/// Hydrate a [`ModLibrary`] asynchronously from raw IndexedDB records.
#[cfg(target_arch = "wasm32")]
pub(in crate::game) async fn hydrate_raw(
    raw: Result<Option<RawPersisted>, String>,
    work: &mut Work,
) -> HydrateOutcome {
    let raw = match raw {
        Ok(Some(raw)) => raw,
        Ok(None) => return HydrateOutcome::Empty,
        Err(why) => {
            log::warn!("web mod store load failed: {why}");
            return HydrateOutcome::Failed(why);
        }
    };
    let state = match PersistedState::parse_json(&raw.state_json) {
        Ok(s) => s,
        Err(why) => {
            log::warn!("invalid web persisted mod state: {why}");
            return HydrateOutcome::Failed(why);
        }
    };
    let mut map = BTreeMap::new();
    for (sha, bytes) in raw.zips {
        if valid_sha256(&sha) {
            map.insert(sha, ZipLoad::Present(bytes));
        }
    }
    let hydrated = hydrate_library(state, map, false, work).await;
    if let Some(on_verified) = raw.on_verified {
        let verified: Vec<String> = hydrated
            .library
            .entries
            .iter()
            .map(|e| e.package.sha256_hex())
            .collect();
        on_verified(&verified);
    }
    HydrateOutcome::Loaded(hydrated)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::game::mod_package::{ModPackage, ProfileEntry, tests::zip};
    use serde_json::json;

    fn sample_zip(name: &str, credits: u32) -> (Bytes, String) {
        let manifest = json!({"schema": 1, "name": name, "rules": ["r.jsonc"]});
        let rule = json!({"schema": 1, "mode": "patch", "sim": {"general": {"economy": {
            "min_money": 2000, "max_money": 26000, "money": credits, "money_increment": 500, "crates": false
        }}}});
        let bytes = Bytes::from(zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("r.jsonc", rule.to_string().as_bytes()),
        ]));
        let sha = sha256_hex(&bytes);
        (bytes, sha)
    }

    #[test]
    fn persisted_state_validation_rejects_traversal_bad_hex_overflow_and_duplicates() {
        let good_sha = "a".repeat(64);
        let good_sha2 = "b".repeat(64);
        assert!(valid_sha256(&good_sha));

        // Reject path traversal, uppercase, wrong length, NUL bytes.
        for bad in [
            "../etc/passwd",
            &format!("{}/{}", "a".repeat(31), "a".repeat(32)),
            &"A".repeat(64),
            &"a".repeat(63),
            &"a".repeat(65),
            &format!("{}g", "a".repeat(63)),
            &format!("{}\0", "a".repeat(63)),
        ] {
            assert!(!valid_sha256(bad), "bad={bad:?}");
            let payload = json!({
                "schema": 1,
                "entries": [{"sha256": bad, "name": "Test", "enabled": true}],
                "profiles": [],
                "active_profile": null
            });
            assert!(
                PersistedState::parse_json(&payload.to_string()).is_err(),
                "expected rejection for sha={bad:?}"
            );
        }

        // Reject unsupported schema.
        let bad_schema = json!({"schema": 2, "entries": [], "profiles": []});
        assert!(PersistedState::parse_json(&bad_schema.to_string()).is_err());

        // Reject unknown fields.
        let unknown = json!({"schema": 1, "entries": [], "profiles": [], "extra": 1});
        assert!(PersistedState::parse_json(&unknown.to_string()).is_err());

        // Reject > 32 entries.
        let too_many_entries: Vec<_> = (0..=LOCAL_MAX_MODS)
            .map(|i| {
                json!({
                    "sha256": format!("{i:064x}"),
                    "name": format!("Mod {i}"),
                    "enabled": false
                })
            })
            .collect();
        let over_entries = json!({"schema": 1, "entries": too_many_entries, "profiles": []});
        assert!(PersistedState::parse_json(&over_entries.to_string()).is_err());

        // Reject > 16 profiles.
        let too_many_profiles: Vec<_> = (0..=MAX_PROFILES)
            .map(|i| json!({"name": format!("Profile {i}"), "entries": []}))
            .collect();
        let over_profiles = json!({"schema": 1, "entries": [], "profiles": too_many_profiles});
        assert!(PersistedState::parse_json(&over_profiles.to_string()).is_err());

        // Reject duplicate entry digests and names.
        let dup_digest = json!({
            "schema": 1,
            "entries": [
                {"sha256": good_sha, "name": "One", "enabled": true},
                {"sha256": good_sha, "name": "Two", "enabled": false}
            ],
            "profiles": []
        });
        assert!(PersistedState::parse_json(&dup_digest.to_string()).is_err());

        let dup_name = json!({
            "schema": 1,
            "entries": [
                {"sha256": good_sha, "name": "Alpha", "enabled": true},
                {"sha256": good_sha2, "name": "alpha", "enabled": false}
            ],
            "profiles": []
        });
        assert!(PersistedState::parse_json(&dup_name.to_string()).is_err());

        // Reject bad profile name, duplicate profile name, dangling active_profile.
        let bad_profile = json!({
            "schema": 1,
            "entries": [],
            "profiles": [{"name": "bad/name", "entries": []}]
        });
        assert!(PersistedState::parse_json(&bad_profile.to_string()).is_err());

        let dup_profile = json!({
            "schema": 1,
            "entries": [],
            "profiles": [
                {"name": "Main", "entries": []},
                {"name": "main", "entries": []}
            ]
        });
        assert!(PersistedState::parse_json(&dup_profile.to_string()).is_err());

        let dangling_active = json!({
            "schema": 1,
            "entries": [],
            "profiles": [{"name": "Main", "entries": []}],
            "active_profile": "Ghost"
        });
        assert!(PersistedState::parse_json(&dangling_active.to_string()).is_err());

        // Valid state with entries, profiles and active_profile parses cleanly.
        let valid = json!({
            "schema": 1,
            "entries": [
                {"sha256": good_sha, "name": "Alpha", "enabled": true},
                {"sha256": good_sha2, "name": "Beta", "enabled": false}
            ],
            "profiles": [
                {
                    "name": "Profile 1",
                    "entries": [
                        {"sha256": good_sha2, "enabled": true},
                        {"sha256": good_sha, "enabled": false}
                    ]
                }
            ],
            "active_profile": "Profile 1"
        });
        let parsed = PersistedState::parse_json(&valid.to_string()).unwrap();
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.profiles.len(), 1);
        assert_eq!(parsed.active_profile.as_deref(), Some("Profile 1"));
    }

    #[test]
    fn file_mod_store_round_trips_garbage_collects_and_handles_corrupt_or_missing_zips() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileModStore::new(dir.path().to_path_buf());
        assert!(store.load_state().unwrap().is_none());

        let (zip_a, sha_a) = sample_zip("Alpha", 12000);
        let (zip_b, sha_b) = sample_zip("Beta", 15000);
        let (zip_c, sha_c) = sample_zip("Gamma", 18000);

        let mut lib = ModLibrary::default();
        lib.add(Arc::new(ModPackage::parse(&zip_a).unwrap()))
            .unwrap();
        lib.add(Arc::new(ModPackage::parse(&zip_b).unwrap()))
            .unwrap();
        lib.entries[1].enabled = false;
        lib.save_profile(Some("Skirmish")).unwrap();

        let state = PersistedState::from_library(&lib);
        let zips = collect_library_zips(&lib);
        store.save(&state, &zips).unwrap();

        // Atomic writes leave no stray `.tmp` files.
        assert!(!dir.path().join("mods.json.tmp").exists());
        assert!(dir.path().join("mods.json").exists());
        assert!(
            dir.path()
                .join("mods")
                .join(format!("{sha_a}.zip"))
                .exists()
        );
        assert!(
            dir.path()
                .join("mods")
                .join(format!("{sha_b}.zip"))
                .exists()
        );

        // Plant an unrelated user note and an unreferenced valid-hex `.zip`.
        let note = dir.path().join("mods").join("readme.txt");
        let orphan_zip = dir.path().join("mods").join(format!("{sha_c}.zip"));
        std::fs::write(&note, b"keep me").unwrap();
        std::fs::write(&orphan_zip, &zip_c).unwrap();

        // Save again with only Alpha in entries, while Beta is still referenced by the profile!
        let state2 = PersistedState {
            schema: SCHEMA,
            entries: vec![PersistedEntry {
                sha256: sha_a.clone(),
                name: "Alpha".into(),
                enabled: true,
            }],
            profiles: vec![ModProfile {
                name: "Skirmish".into(),
                entries: vec![
                    ProfileEntry {
                        sha256: sha_a.clone(),
                        enabled: true,
                    },
                    ProfileEntry {
                        sha256: sha_b.clone(),
                        enabled: false,
                    },
                ],
            }],
            active_profile: Some("Skirmish".into()),
        };
        store
            .save(&state2, &[(sha_a.clone(), zip_a.clone())])
            .unwrap();

        // Orphan valid-hex zip AND removed Beta (even though referenced by an old profile) are
        // garbage-collected, while non-hex readme stays!
        assert!(!orphan_zip.exists());
        assert!(
            !dir.path()
                .join("mods")
                .join(format!("{sha_b}.zip"))
                .exists()
        );
        assert!(note.exists());

        // Full hydration round-trip with both Alpha and Beta present.
        store.save(&state, &zips).unwrap();
        let HydrateOutcome::Loaded(hydrated) = hydrate_from_store(&store) else {
            panic!("expected hydrated library");
        };
        assert!(hydrated.warnings.is_empty(), "{:?}", hydrated.warnings);
        assert!(!hydrated.had_io_error);
        assert_eq!(hydrated.library.entries.len(), 2);
        assert_eq!(hydrated.library.entries[0].package.name(), "Alpha");
        assert!(hydrated.library.entries[0].enabled);
        assert_eq!(hydrated.library.entries[1].package.name(), "Beta");
        assert!(!hydrated.library.entries[1].enabled);
        assert_eq!(hydrated.library.profiles().len(), 1);
        assert_eq!(hydrated.library.active_profile(), Some("Skirmish"));

        // Corrupt Beta's ZIP on disk and remove Alpha's ZIP -> graceful non-fatal warnings!
        std::fs::write(
            dir.path().join("mods").join(format!("{sha_b}.zip")),
            b"corrupt",
        )
        .unwrap();
        std::fs::remove_file(dir.path().join("mods").join(format!("{sha_a}.zip"))).unwrap();
        assert_eq!(store.load_zip(&sha_a), ZipLoad::Missing);
        assert!(matches!(store.load_zip(&sha_b), ZipLoad::Corrupt(_)));

        let HydrateOutcome::Loaded(degraded) = hydrate_from_store(&store) else {
            panic!("expected degraded hydrated library");
        };
        assert!(!degraded.had_io_error);
        assert!(degraded.library.entries.is_empty());
        assert_eq!(degraded.warnings.len(), 2);
        assert!(degraded.warnings[0].contains("Alpha"));
        assert!(degraded.warnings[1].contains("Beta"));
        // Profiles survive even when archives are missing.
        assert_eq!(degraded.library.profiles().len(), 1);
    }

    #[test]
    fn file_mod_store_rejects_oversized_state_and_repairs_corrupt_same_length_zip() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileModStore::new(dir.path().to_path_buf());

        // Oversized mods.json (> MAX_STATE_BYTES) is rejected before full allocation,
        // and save refuses to overwrite after the failed metadata read.
        let oversized = vec![b' '; MAX_STATE_BYTES + 1];
        std::fs::write(dir.path().join("mods.json"), &oversized).unwrap();
        let err = store.load_state().unwrap_err();
        assert!(err.contains("size limit"), "{err}");

        let (zip_a, sha_a) = sample_zip("Alpha", 12000);
        let mut lib = ModLibrary::default();
        lib.add(Arc::new(ModPackage::parse(&zip_a).unwrap()))
            .unwrap();
        let state = PersistedState::from_library(&lib);
        let zips = collect_library_zips(&lib);
        assert!(store.save(&state, &zips).is_err());

        // Reset to a clean directory, establish empty baseline with load_state(), then save.
        std::fs::remove_file(dir.path().join("mods.json")).unwrap();
        assert!(store.load_state().unwrap().is_none());
        store.save(&state, &zips).unwrap();

        // Corrupt Alpha's cached ZIP in place with the EXACT SAME byte length.
        let zip_path = dir.path().join("mods").join(format!("{sha_a}.zip"));
        let mut corrupted = zip_a.to_vec();
        corrupted[0] ^= 0xFF;
        assert_eq!(corrupted.len(), zip_a.len());
        std::fs::write(&zip_path, &corrupted).unwrap();
        assert!(matches!(store.load_zip(&sha_a), ZipLoad::Corrupt(_)));

        // Saving again detects the streaming SHA-256 mismatch and repairs the cached ZIP.
        store.save(&state, &zips).unwrap();
        assert_eq!(store.load_zip(&sha_a), ZipLoad::Present(zip_a.clone()));

        // No stray `.tmp.*` files remain in either directory.
        for folder in [dir.path().to_path_buf(), dir.path().join("mods")] {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                assert!(!name.contains(".tmp"), "stray temp file: {name}");
            }
        }

        // Symlinks for mods.json are rejected on both load_state() and save();
        // symlinked cached ZIPs are rejected by load_zip() and repaired by save().
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let decoy = dir.path().join("decoy.bin");
            std::fs::write(&decoy, &zip_a).unwrap();

            let state_path = dir.path().join("mods.json");
            let real_state = std::fs::read(&state_path).unwrap();
            let decoy_state = dir.path().join("decoy.json");
            std::fs::write(&decoy_state, &real_state).unwrap();
            std::fs::remove_file(&state_path).unwrap();
            symlink(&decoy_state, &state_path).unwrap();
            assert!(store.load_state().is_err());
            assert!(store.save(&state, &zips).is_err());
            assert!(
                std::fs::symlink_metadata(&state_path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );

            // Restore regular mods.json, then verify symlinked ZIP is rejected and repaired.
            std::fs::remove_file(&state_path).unwrap();
            std::fs::write(&state_path, &real_state).unwrap();
            std::fs::remove_file(&zip_path).unwrap();
            symlink(&decoy, &zip_path).unwrap();
            assert!(matches!(store.load_zip(&sha_a), ZipLoad::Corrupt(_)));

            store.save(&state, &zips).unwrap();
            assert!(
                std::fs::symlink_metadata(&zip_path)
                    .unwrap()
                    .file_type()
                    .is_file()
            );
            assert_eq!(store.load_zip(&sha_a), ZipLoad::Present(zip_a));
        }
    }

    #[test]
    fn file_mod_store_detects_concurrent_session_conflict_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let store_a = FileModStore::new(dir.path().to_path_buf());
        let store_b = FileModStore::new(dir.path().to_path_buf());

        assert!(store_a.load_state().unwrap().is_none());
        assert!(store_b.load_state().unwrap().is_none());

        let (zip_a, sha_a) = sample_zip("Alpha", 12000);
        let (zip_b, sha_b) = sample_zip("Beta", 15000);

        let mut lib_a = ModLibrary::default();
        lib_a
            .add(Arc::new(ModPackage::parse(&zip_a).unwrap()))
            .unwrap();
        let state_a = PersistedState::from_library(&lib_a);
        let zips_a = collect_library_zips(&lib_a);
        store_a.save(&state_a, &zips_a).unwrap();

        let mut lib_b = ModLibrary::default();
        lib_b
            .add(Arc::new(ModPackage::parse(&zip_b).unwrap()))
            .unwrap();
        let state_b = PersistedState::from_library(&lib_b);
        let zips_b = collect_library_zips(&lib_b);

        // Store B's baseline is now stale -> save must fail without writing Beta or GC'ing Alpha.
        let err = store_b.save(&state_b, &zips_b).unwrap_err();
        assert!(err.contains("another session"), "{err}");

        assert!(
            dir.path()
                .join("mods")
                .join(format!("{sha_a}.zip"))
                .exists()
        );
        assert!(
            !dir.path()
                .join("mods")
                .join(format!("{sha_b}.zip"))
                .exists()
        );
        let persisted = store_a.load_state().unwrap().unwrap();
        assert_eq!(persisted.entries.len(), 1);
        assert_eq!(persisted.entries[0].sha256, sha_a);
    }

    #[test]
    fn hydrate_distinguishes_empty_failed_and_zip_io_errors() {
        let store = MemoryModStore::new();
        assert!(matches!(hydrate_from_store(&store), HydrateOutcome::Empty));

        let (zip_a, sha_a) = sample_zip("Alpha", 12000);
        let mut lib = ModLibrary::default();
        lib.add(Arc::new(ModPackage::parse(&zip_a).unwrap()))
            .unwrap();
        store
            .save(
                &PersistedState::from_library(&lib),
                &collect_library_zips(&lib),
            )
            .unwrap();

        // Metadata read failure surfaces as HydrateOutcome::Failed.
        store.set_load_state_error(Some("disk offline".into()));
        assert!(matches!(
            hydrate_from_store(&store),
            HydrateOutcome::Failed(why) if why.contains("disk offline")
        ));
        store.set_load_state_error(None);

        // Transient ZIP I/O failure marks had_io_error = true so caller stays read-only.
        store.set_zip_io_error(&sha_a, Some("permission denied".into()));
        let HydrateOutcome::Loaded(hydrated) = hydrate_from_store(&store) else {
            panic!("expected Loaded with had_io_error");
        };
        assert!(hydrated.had_io_error);
        assert!(hydrated.library.entries.is_empty());
        assert_eq!(hydrated.warnings.len(), 1);
        assert!(hydrated.warnings[0].contains("Alpha"));
    }
}
