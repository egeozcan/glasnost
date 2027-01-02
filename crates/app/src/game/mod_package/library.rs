//! A library owns the player's choices, including the disabled ones. A set
//! has only the enabled inputs and their single interpretation for play and
//! sharing. Reordering or previewing a choice never reopens a file.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use bytes::Bytes;
use glasnost_ai::{gameplay, lua::Program};
use glasnost_mapgen::Pack;
use glasnost_net::lobby::content::{FileInfo, MAX_MODS, ModInfo, valid_label};
use serde::{Deserialize, Serialize};

use super::{
    ArtLayers, Contents, Design, EffectTrigger, LocalMap, MAX_EFFECTS, ModEffects, ModPackage,
    NamedAi, RuleFiles, Work, archive, layout, mod_audio, strings,
};

/// Maximum number of installed mods retained in a local [`ModLibrary`]
/// (including disabled rows). Active matches and multiplayer rooms remain
/// capped at [`MAX_MODS`] (8) enabled mods.
pub const LOCAL_MAX_MODS: usize = 32;

/// Maximum combined compressed ZIP bytes across all installed mods in a
/// local [`ModLibrary`] (256 MiB). Active matches and multiplayer rooms remain
/// capped at [`archive::MAX_BYTES`] (64 MiB) across enabled mods.
pub const LOCAL_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Maximum number of saved load-order profiles in a [`ModLibrary`].
pub const MAX_PROFILES: usize = 16;

/// Aggregate retained pixel cap across all enabled mod effect sheets (1x and HD)
/// (64 MiB decoded RGBA across up to `MAX_MODS` active packages).
/// Unique decoded images within a package are charged once.
pub(super) const MAX_EFFECT_PIXELS: u64 = 16 * 1024 * 1024;

/// Aggregate retained pixel cap across all installed mod effect sheets in a local library.
pub(super) const LOCAL_MAX_EFFECT_PIXELS: u64 = 4 * MAX_EFFECT_PIXELS;

/// Aggregate retained audio byte cap across all installed mods in a local library.
pub(super) const LOCAL_MAX_AUDIO_BYTES: usize = 4 * mod_audio::MAX_AUDIO_BYTES;

/// One mod reference stored in a saved load-order [`ModProfile`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileEntry {
    /// Lowercase 64-character hex SHA-256 of the mod ZIP archive.
    pub sha256: String,
    /// Whether this mod is enabled when the profile is active.
    pub enabled: bool,
}

/// A named load-order and enabled-state preset for a [`ModLibrary`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModProfile {
    /// Display name (1-24 valid ASCII label characters).
    pub name: String,
    /// Ordered mod archive digests and enabled flags.
    pub entries: Vec<ProfileEntry>,
}

pub(super) struct Budget {
    pub(super) archive_limits: archive::Limits,
    pub(super) effect_pixel_limit: u64,
    pub(super) audio_byte_limit: usize,
    pub(super) check_rules_aggregate: bool,
    pub(super) zip: archive::Usage,
    lua: super::linking::Usage,
    pub(super) rules: RuleFiles,
    // A room must use the whole list. Charge earlier layouts before
    // decoding the next map. Local drafts can disable or remove rows.
    pub(super) layouts: layout::Budget,
    pub(super) maps: usize,
    pub(super) designs: usize,
    pub(super) ais: usize,
    pub(super) effect_pixels: u64,
    pub(super) audio_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self::active()
    }
}

impl Budget {
    /// Strict active-match / room transfer budget (64 MiB, 512 entries, 16M px, 32 MiB audio).
    pub(super) fn active() -> Self {
        Self {
            archive_limits: archive::Limits::ACTIVE,
            effect_pixel_limit: MAX_EFFECT_PIXELS,
            audio_byte_limit: mod_audio::MAX_AUDIO_BYTES,
            check_rules_aggregate: true,
            zip: archive::Usage::default(),
            lua: super::linking::Usage::default(),
            rules: RuleFiles::default(),
            layouts: layout::Budget::default(),
            maps: 0,
            designs: 0,
            ais: 0,
            effect_pixels: 0,
            audio_bytes: 0,
        }
    }

    /// Wider local installed library budget (256 MiB, 2048 entries, 64M px, 128 MiB audio).
    pub(super) fn local() -> Self {
        Self {
            archive_limits: archive::Limits::LOCAL,
            effect_pixel_limit: LOCAL_MAX_EFFECT_PIXELS,
            audio_byte_limit: LOCAL_MAX_AUDIO_BYTES,
            check_rules_aggregate: false,
            zip: archive::Usage::default(),
            lua: super::linking::Usage::default(),
            rules: RuleFiles::default(),
            layouts: layout::Budget::default(),
            maps: 0,
            designs: 0,
            ais: 0,
            effect_pixels: 0,
            audio_bytes: 0,
        }
    }

    pub(super) fn check_lua(&self, usage: super::linking::Usage) -> Result<(), String> {
        let mut total = self.lua;
        total.include(usage, !self.check_rules_aggregate)
    }

    fn include(&mut self, package: &ModPackage) -> Result<(), String> {
        self.lua
            .include(package.lua_usage(), !self.check_rules_aggregate)?;
        self.zip.add_within(package.usage, self.archive_limits)?;
        let total = self
            .effect_pixels
            .saturating_add(package.unique_effect_pixels());
        if total > self.effect_pixel_limit {
            let m = self.effect_pixel_limit / (1024 * 1024);
            return Err(format!("combined effect sheets exceed {m}M pixel budget"));
        }
        self.effect_pixels = total;
        let total_audio = self
            .audio_bytes
            .saturating_add(package.unique_audio_bytes());
        if total_audio > self.audio_byte_limit {
            let mib = self.audio_byte_limit / (1024 * 1024);
            return Err(format!("combined mod audio exceeds {mib} MiB budget"));
        }
        self.audio_bytes = total_audio;
        if self.check_rules_aggregate {
            package.charge_rules(&mut self.rules)?;
        }
        Ok(())
    }

    pub(super) fn remaining(&self) -> usize {
        archive::MAX_BYTES.min(self.archive_limits.compressed - self.zip.compressed)
    }

    pub(super) fn limit_mib(&self) -> usize {
        self.archive_limits.compressed / (1024 * 1024)
    }
}

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

/// One desktop command-line mod input: either a packaged `.zip` archive or an
/// unpacked mod folder containing `mod.json`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModInput {
    /// A packaged `.zip` archive (`--mod FILE.zip`).
    Zip(PathBuf),
    /// An unpacked mod directory (`--mod-dir DIR`).
    Dir(PathBuf),
}

/// Read-only view of one map packaged in a [`ModSet`].
#[derive(Clone, Copy, Debug)]
pub struct ModMap<'a> {
    name: &'a str,
    hash: &'a str,
    bytes: &'a [u8],
}

impl<'a> ModMap<'a> {
    /// Display label for the map (e.g. `"Mod Quartz"`).
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// Content hash identifier of the map file bytes (`map-<16 hex>` FNV-1a).
    pub fn hash(&self) -> &'a str {
        self.hash
    }

    /// Raw validated `.map` file bytes.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
}

/// Load and compose one or more desktop mod inputs (`.zip` files and/or
/// unpacked directories) in argument order into an immutable [`ModSet`].
#[cfg(not(target_arch = "wasm32"))]
pub fn load_mod_set(inputs: &[ModInput]) -> Result<Arc<ModSet>, String> {
    if inputs.is_empty() {
        return Err("Specify at least one --mod or --mod-dir input".into());
    }
    let library = ModLibrary::read_inputs(inputs)?;
    library
        .resolve()?
        .ok_or_else(|| "No enabled mods in input".into())
}

/// How a verified remote mod package relates to the entries already in a [`ModLibrary`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteMatch {
    /// No installed entry shares this archive's digest, name, or identifier.
    None,
    /// An entry with the exact same SHA-256 digest is already present.
    Exact {
        /// Index of the matching entry in the library.
        index: usize,
        /// Whether that entry is currently enabled.
        enabled: bool,
    },
    /// A different archive shares the same mod name or explicit identifier and would be replaced.
    Replaces {
        /// Index of the existing entry that would be replaced.
        index: usize,
        /// Display name of the existing entry.
        name: String,
        /// Whether the existing entry is currently enabled.
        enabled: bool,
    },
}

fn same_mod_identity(a: &ModPackage, b: &ModPackage) -> bool {
    if a.name.eq_ignore_ascii_case(&b.name) {
        return true;
    }
    let a_id = a.effective_id();
    let b_id = b.effective_id();
    !a_id.is_empty()
        && !b_id.is_empty()
        && (a.id().is_some() || b.id().is_some())
        && a_id.eq_ignore_ascii_case(b_id)
}

#[derive(Clone, Debug)]
pub(in crate::game) struct Entry {
    pub enabled: bool,
    pub package: Arc<ModPackage>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::game) source_dir: Option<PathBuf>,
}

/// In-memory local files, their proposed or committed order, and saved profiles.
#[derive(Clone, Debug, Default)]
pub struct ModLibrary {
    pub(in crate::game) entries: Vec<Entry>,
    pub(in crate::game) profiles: Vec<ModProfile>,
    pub(in crate::game) active_profile: Option<String>,
}

impl ModLibrary {
    /// Read all command-line inputs in argument order before opening a window.
    /// Resolving against the chosen installation is a separate, editable step.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_files(paths: &[String]) -> Result<Self, String> {
        let inputs: Vec<ModInput> = paths
            .iter()
            .map(|p| ModInput::Zip(PathBuf::from(p)))
            .collect();
        Self::read_inputs(&inputs)
    }

    /// Read mixed `.zip` archives and unpacked mod directories in exact argument
    /// order before opening a window or running headless checks.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_inputs(inputs: &[ModInput]) -> Result<Self, String> {
        let mut library = Self::default();
        for (i, input) in inputs.iter().enumerate() {
            let (label, res) = match input {
                ModInput::Zip(path) => (
                    "ZIP",
                    (|| {
                        let bytes =
                            ModPackage::read_file(path, library.remaining()?, LOCAL_MAX_BYTES)?;
                        pollster::block_on(Box::pin(library.import(
                            bytes,
                            None,
                            &mut Work::default(),
                        )))
                    })(),
                ),
                ModInput::Dir(dir) => (
                    "Dir",
                    (|| {
                        let limit = library.remaining()?;
                        let (bytes, _) = super::pack::pack_bytes(dir)?;
                        ModPackage::check_file_size(bytes.len() as u64, limit, LOCAL_MAX_BYTES)?;
                        pollster::block_on(Box::pin(library.import(
                            bytes,
                            None,
                            &mut Work::default(),
                        )))?;
                        if let Some(entry) = library.entries.last_mut() {
                            entry.source_dir = Some(dir.clone());
                        }
                        Ok(())
                    })(),
                ),
            };
            res.map_err(|why| format!("{label} {}: {why}", i + 1))?;
        }
        Ok(library)
    }

    #[cfg(test)]
    pub(in crate::game) fn single(package: Arc<ModPackage>) -> Self {
        Self {
            entries: vec![Entry {
                package,
                enabled: true,
                #[cfg(not(target_arch = "wasm32"))]
                source_dir: None,
            }],
            profiles: Vec::new(),
            active_profile: None,
        }
    }

    pub(in crate::game) fn from_active(active: Option<&ModSet>) -> Self {
        Self {
            entries: active
                .into_iter()
                .flat_map(|s| &s.packages)
                .map(|p| Entry {
                    package: p.clone(),
                    enabled: true,
                    #[cfg(not(target_arch = "wasm32"))]
                    source_dir: None,
                })
                .collect(),
            profiles: Vec::new(),
            active_profile: None,
        }
    }

    fn budget(&self) -> Result<Budget, String> {
        if self.entries.len() >= LOCAL_MAX_MODS {
            return Err(format!(
                "Keep up to {LOCAL_MAX_MODS} mods. Remove one to add another."
            ));
        }
        let mut used = Budget::local();
        for entry in &self.entries {
            used.include(&entry.package)?;
        }
        Ok(used)
    }

    fn active_import_budget(&self) -> Result<Budget, String> {
        if self.entries.len() >= MAX_MODS {
            return Err(format!(
                "Keep up to {MAX_MODS} mods. Remove one to add another."
            ));
        }
        let mut used = Budget::active();
        for entry in &self.entries {
            used.include(&entry.package)?;
        }
        Ok(used)
    }

    /// Check that all entries currently in this library fit within the active
    /// match / multiplayer room budget ([`MAX_MODS`], 64 MiB, 512 entries, etc.)
    /// and return remaining compressed bytes under the 64 MiB cap.
    pub(in crate::game) fn check_active_budget(&self) -> Result<usize, String> {
        if self.entries.len() > MAX_MODS {
            return Err(format!("Choose at most {MAX_MODS} mods for this match."));
        }
        let mut used = Budget::active();
        for entry in &self.entries {
            used.include(&entry.package)?;
        }
        Ok(used.remaining())
    }

    pub(in crate::game) fn remaining(&self) -> Result<usize, String> {
        Ok(self.budget()?.remaining())
    }

    pub(in crate::game) async fn import(
        &mut self,
        bytes: Bytes,
        verified: Option<&ModInfo>,
        work: &mut Work,
    ) -> Result<(), String> {
        let mut budget = if verified.is_some() {
            let mut active = self.active_import_budget()?;
            for p in self.active() {
                active.layouts.include(p.layouts)?;
                active.maps += p.maps.len();
                active.designs += p.generator_count();
                active.ais += p.named_ai_count();
            }
            active
        } else {
            self.budget()?
        };
        let package = Box::pin(ModPackage::parse_buffer(
            bytes, &budget, verified, None, work,
        ))
        .await?;
        let arc = Arc::new(package);
        if verified.is_some() {
            self.add_with_budget(arc, &mut budget)
        } else {
            self.add(arc)
        }
    }

    /// Import an archive whose SHA-256 [`FileInfo`] was already verified during hydration.
    pub(in crate::game) async fn import_hashed(
        &mut self,
        bytes: Bytes,
        file: FileInfo,
        work: &mut Work,
    ) -> Result<(), String> {
        let mut budget = self.budget()?;
        let package = Box::pin(ModPackage::parse_buffer(
            bytes,
            &budget,
            None,
            Some(file),
            work,
        ))
        .await?;
        self.add_with_budget(Arc::new(package), &mut budget)
    }

    pub(in crate::game) fn add(&mut self, package: Arc<ModPackage>) -> Result<(), String> {
        let mut budget = self.budget()?;
        self.add_with_budget(package, &mut budget)
    }

    fn add_with_budget(
        &mut self,
        package: Arc<ModPackage>,
        budget: &mut Budget,
    ) -> Result<(), String> {
        if self
            .entries
            .iter()
            .any(|e| e.package.name.eq_ignore_ascii_case(&package.name))
        {
            return Err(format!(
                "{} is already in the list. Use Replace on its row to update it.",
                package.name
            ));
        }
        let incoming_id = package.effective_id();
        if !incoming_id.is_empty()
            && let Some(existing) = self.entries.iter().find(|e| {
                let existing_id = e.package.effective_id();
                !existing_id.is_empty()
                    && (package.id().is_some() || e.package.id().is_some())
                    && existing_id.eq_ignore_ascii_case(incoming_id)
            })
        {
            return Err(format!(
                "Mod id '{}' is already in the list ({}). Use Replace on its row to update it.",
                incoming_id, existing.package.name
            ));
        }
        budget.include(&package)?;
        self.entries.push(Entry {
            package,
            enabled: true,
            #[cfg(not(target_arch = "wasm32"))]
            source_dir: None,
        });
        Ok(())
    }

    /// Inspects how `package` relates to existing entries in this library
    /// (identical SHA-256, same name/id replacement, or brand-new install).
    pub fn find_remote_conflict(&self, package: &ModPackage) -> RemoteMatch {
        if let Some((index, entry)) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.package.file.digest == package.file.digest)
        {
            return RemoteMatch::Exact {
                index,
                enabled: entry.enabled,
            };
        }
        if let Some((index, entry)) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| same_mod_identity(&e.package, package))
        {
            return RemoteMatch::Replaces {
                index,
                name: entry.package.name.clone(),
                enabled: entry.enabled,
            };
        }
        RemoteMatch::None
    }

    /// Transactionally stages a verified remote `package` onto a cloned copy of
    /// this library, returning the updated library and entry index without
    /// mutating `self`.
    ///
    /// - Identical SHA-256: updates `enabled = existing || enabled` in place.
    /// - Same name (ASCII case-insensitive) or matching explicit `effective_id`:
    ///   replaces that entry in place with explicit `enabled`, re-validating
    ///   the full [`Budget::local()`] across all entries.
    /// - New entry: checks [`LOCAL_MAX_MODS`] and [`Budget::local()`] and
    ///   appends with explicit `enabled`.
    pub fn stage_remote(
        &self,
        package: Arc<ModPackage>,
        enabled: bool,
    ) -> Result<(Self, usize), String> {
        let mut candidate = self.clone();

        if let Some((idx, entry)) = candidate
            .entries
            .iter_mut()
            .enumerate()
            .find(|(_, e)| e.package.file.digest == package.file.digest)
        {
            let next_enabled = entry.enabled || enabled;
            if next_enabled != entry.enabled {
                entry.enabled = next_enabled;
                candidate.active_profile = None;
            }
            return Ok((candidate, idx));
        }

        let matches: Vec<usize> = candidate
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| same_mod_identity(&e.package, &package).then_some(i))
            .collect();
        if matches.len() > 1 {
            return Err(format!(
                "{} conflicts with multiple installed mods ({}, {}). Remove one first.",
                package.name,
                candidate.entries[matches[0]].package.name,
                candidate.entries[matches[1]].package.name,
            ));
        }
        if let Some(&idx) = matches.first() {
            candidate.entries[idx] = Entry {
                package,
                enabled,
                #[cfg(not(target_arch = "wasm32"))]
                source_dir: None,
            };
            let mut used = Budget::local();
            for entry in &candidate.entries {
                used.include(&entry.package)?;
            }
            candidate.active_profile = None;
            return Ok((candidate, idx));
        }

        let mut used = candidate.budget()?;
        used.include(&package)?;
        let idx = candidate.entries.len();
        candidate.entries.push(Entry {
            package,
            enabled,
            #[cfg(not(target_arch = "wasm32"))]
            source_dir: None,
        });
        candidate.active_profile = None;
        Ok((candidate, idx))
    }

    /// Re-importing an unchanged file must not cause two retained copies.
    pub(in crate::game) fn reuse(&mut self, committed: &Self) {
        for entry in &mut self.entries {
            if let Some(old) = committed.entries.iter().find(|old| {
                Arc::ptr_eq(&old.package, &entry.package)
                    || (old.package.file == entry.package.file
                        && old.package.archive == entry.package.archive)
            }) {
                entry.package = old.package.clone();
            }
        }
    }

    pub(in crate::game) fn active(&self) -> impl Iterator<Item = &Arc<ModPackage>> {
        self.entries
            .iter()
            .filter(|e| e.enabled)
            .map(|e| &e.package)
    }

    pub(in crate::game) fn matches_set(&self, mounted: Option<&ModSet>) -> bool {
        let mounted_pkgs = mounted.map_or(&[][..], |set| set.packages.as_slice());
        self.active()
            .map(Arc::as_ptr)
            .eq(mounted_pkgs.iter().map(Arc::as_ptr))
    }

    pub(in crate::game) fn same_list(&self, other: &Self) -> bool {
        let identity = |e: &Entry| (Arc::as_ptr(&e.package), e.enabled);
        self.entries
            .iter()
            .map(identity)
            .eq(other.entries.iter().map(identity))
            && self.profiles == other.profiles
            && self.active_profile == other.active_profile
    }

    /// Saved load-order profiles.
    pub fn profiles(&self) -> &[ModProfile] {
        &self.profiles
    }

    /// Name of the currently active load-order profile, if any.
    pub fn active_profile(&self) -> Option<&str> {
        self.active_profile.as_deref()
    }

    /// Index of the currently active load-order profile in [`Self::profiles`], if any.
    pub fn active_profile_index(&self) -> Option<usize> {
        let active = self.active_profile.as_deref()?;
        self.profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(active))
    }

    /// Next profile index to switch to when cycling saved profiles.
    pub fn next_profile_index(&self) -> Option<usize> {
        if self.profiles.is_empty() {
            return None;
        }
        match self.active_profile_index() {
            Some(i) => Some((i + 1) % self.profiles.len()),
            None => Some(0),
        }
    }

    /// Save the current mod order and enabled states as a named profile.
    ///
    /// When `name` is `None`, assigns the first unused `"Profile N"` label.
    /// When `name` matches an existing profile (case-insensitively), updates it in place.
    pub fn save_profile(&mut self, name: Option<&str>) -> Result<String, String> {
        let resolved_name = match name {
            Some(n) => {
                if !valid_label(n, 24) {
                    return Err(
                        "Use a profile name of 1-24 letters, digits, spaces or simple punctuation."
                            .into(),
                    );
                }
                n.to_owned()
            }
            None => {
                let mut n = 1usize;
                loop {
                    let candidate = format!("Profile {n}");
                    if !self
                        .profiles
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(&candidate))
                    {
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        let entries: Vec<ProfileEntry> = self
            .entries
            .iter()
            .map(|e| ProfileEntry {
                sha256: e.package.sha256_hex(),
                enabled: e.enabled,
            })
            .collect();
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&resolved_name))
        {
            existing.name = resolved_name.clone();
            existing.entries = entries;
        } else {
            if self.profiles.len() >= MAX_PROFILES {
                return Err(format!(
                    "Keep up to {MAX_PROFILES} profiles. Delete one to save another."
                ));
            }
            self.profiles.push(ModProfile {
                name: resolved_name.clone(),
                entries,
            });
        }
        self.active_profile = Some(resolved_name.clone());
        Ok(resolved_name)
    }

    /// Reorder and toggle installed mods to match saved profile `index`.
    ///
    /// Profile entries whose archives are no longer installed are ignored.
    /// Installed mods not listed in the profile are kept at the bottom, disabled.
    pub fn apply_profile(&mut self, index: usize) -> Result<&str, String> {
        let Some(profile) = self.profiles.get(index).cloned() else {
            return Err("Profile not found.".into());
        };
        let mut remaining = std::mem::take(&mut self.entries);
        let mut ordered = Vec::with_capacity(remaining.len());
        for pe in &profile.entries {
            if let Some(pos) = remaining
                .iter()
                .position(|e| e.package.sha256_hex() == pe.sha256)
            {
                let mut entry = remaining.remove(pos);
                entry.enabled = pe.enabled;
                ordered.push(entry);
            }
        }
        for mut entry in remaining {
            entry.enabled = false;
            ordered.push(entry);
        }
        self.entries = ordered;
        self.active_profile = Some(profile.name);
        Ok(self.profiles[index].name.as_str())
    }

    /// Delete saved profile `index`, returning its name.
    pub fn delete_profile(&mut self, index: usize) -> Result<String, String> {
        if index >= self.profiles.len() {
            return Err("Profile not found.".into());
        }
        let removed = self.profiles.remove(index);
        if self
            .active_profile
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(&removed.name))
        {
            self.active_profile = None;
        }
        Ok(removed.name)
    }

    pub(in crate::game) fn resolve(&self) -> Result<Option<Arc<ModSet>>, String> {
        self.resolve_for(None)
    }

    pub(in crate::game) fn resolve_for(
        &self,
        pack: Option<Pack>,
    ) -> Result<Option<Arc<ModSet>>, String> {
        let packages: Vec<_> = self.active().cloned().collect();
        if packages.is_empty() {
            return Ok(None);
        }
        let disabled: Vec<_> = self
            .entries
            .iter()
            .filter(|e| !e.enabled)
            .map(|e| &e.package)
            .collect();
        let set = ModSet::compose_with_disabled(packages, &disabled)?;
        if let Some(pack) = pack {
            set.check_target(pack)?;
        }
        Ok(Some(Arc::new(set)))
    }

    /// Deterministically reorder enabled mods to satisfy `requires` and `load_after`
    /// constraints while preserving the relative order of unrelated mods and leaving
    /// disabled rows in place.
    ///
    /// Returns `Ok(true)` if the load order changed, `Ok(false)` if it was already
    /// satisfied, or `Err` if enabled mods form a circular dependency.
    pub fn sort_by_dependencies(&mut self) -> Result<bool, String> {
        let Some(order) = self.dependency_order()? else {
            return Ok(false);
        };
        let active_slots: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.enabled.then_some(i))
            .collect();
        let active_entries: Vec<Entry> = active_slots
            .iter()
            .map(|&slot| self.entries[slot].clone())
            .collect();
        for (slot, ordered_idx) in active_slots.into_iter().zip(order) {
            self.entries[slot] = active_entries[ordered_idx].clone();
        }
        Ok(true)
    }

    pub(in crate::game) fn can_sort_by_dependencies(&self) -> bool {
        matches!(self.dependency_order(), Ok(Some(_)))
    }

    fn dependency_order(&self) -> Result<Option<Vec<usize>>, String> {
        let packages: Vec<_> = self.active().cloned().collect();
        dependency_order(&packages)
    }
}

/// Return all provider indices matching `target_id` (excluding `exclude`),
/// preferring explicit `id` declarations over fallback slugs derived from `name`.
fn providers_excluding(
    packages: &[Arc<ModPackage>],
    target_id: &str,
    exclude: Option<usize>,
) -> Vec<usize> {
    let explicit: Vec<usize> = packages
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            (Some(idx) != exclude && p.id().is_some_and(|id| id.eq_ignore_ascii_case(target_id)))
                .then_some(idx)
        })
        .collect();
    if !explicit.is_empty() {
        return explicit;
    }
    packages
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            (Some(idx) != exclude
                && p.id().is_none()
                && p.effective_id().eq_ignore_ascii_case(target_id))
            .then_some(idx)
        })
        .collect()
}

fn has_disabled_provider(disabled: &[&Arc<ModPackage>], target_id: &str) -> bool {
    disabled.iter().any(|p| {
        p.id().is_some_and(|id| id.eq_ignore_ascii_case(target_id))
            || (p.id().is_none() && p.effective_id().eq_ignore_ascii_case(target_id))
    })
}

/// Legacy requirements can use a fallback name. Library edges can
/// only bind explicit IDs, including while sorting an incomplete draft.
fn ordering_edges(packages: &[Arc<ModPackage>], i: usize) -> Vec<(&str, usize)> {
    let package = &packages[i];
    let mut edges = Vec::new();
    for dep in package.requires().iter().chain(package.load_after()) {
        for j in providers_excluding(packages, dep, Some(i)) {
            edges.push((dep.as_str(), j));
        }
    }
    for dep in &package.metadata.dependencies {
        for (j, p) in packages.iter().enumerate() {
            if p.id() == Some(dep.id.as_str()) {
                edges.push((dep.id.as_str(), j));
            }
        }
    }
    edges
}

/// Stable Kahn's topological sort over `packages` using all declared ordering edges.
fn dependency_order(packages: &[Arc<ModPackage>]) -> Result<Option<Vec<usize>>, String> {
    let n = packages.len();
    if n <= 1 {
        return Ok(None);
    }
    let mut adj = vec![Vec::<usize>::new(); n];
    let mut in_degree = vec![0usize; n];
    for (i, degree) in in_degree.iter_mut().enumerate() {
        for (_, u) in ordering_edges(packages, i) {
            if !adj[u].contains(&i) {
                adj[u].push(i);
                *degree += 1;
            }
        }
    }
    let mut ready = BinaryHeap::new();
    for (i, &deg) in in_degree.iter().enumerate() {
        if deg == 0 {
            ready.push(Reverse(i));
        }
    }
    let mut order = Vec::with_capacity(n);
    while let Some(Reverse(u)) = ready.pop() {
        order.push(u);
        for &v in &adj[u] {
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                ready.push(Reverse(v));
            }
        }
    }
    if order.len() != n {
        // Peel downstream dependents (out_degree == 0 in the remaining subgraph)
        // so the diagnostic only lists actual cycle members.
        let mut in_cycle: Vec<bool> = in_degree.iter().map(|&deg| deg > 0).collect();
        let mut out_degree = vec![0usize; n];
        let mut rev = vec![Vec::<usize>::new(); n];
        for (u, edges) in adj.iter().enumerate() {
            if !in_cycle[u] {
                continue;
            }
            for &v in edges {
                if in_cycle[v] {
                    out_degree[u] += 1;
                    rev[v].push(u);
                }
            }
        }
        let mut sinks: Vec<usize> = (0..n)
            .filter(|&i| in_cycle[i] && out_degree[i] == 0)
            .collect();
        while let Some(v) = sinks.pop() {
            in_cycle[v] = false;
            for &u in &rev[v] {
                if in_cycle[u] {
                    out_degree[u] -= 1;
                    if out_degree[u] == 0 {
                        sinks.push(u);
                    }
                }
            }
        }
        let cycle: Vec<&str> = packages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| in_cycle[i].then_some(p.name()))
            .collect();
        return Err(format!(
            "Circular dependency between: {}.",
            cycle.join(", ")
        ));
    }
    if order.iter().enumerate().all(|(pos, &idx)| pos == idx) {
        Ok(None)
    } else {
        Ok(Some(order))
    }
}

/// Immutable effective inputs. The game, previews and rooms all use this
/// result. Disabled archives cannot be reached through this type.
pub struct ModSet {
    pub(in crate::game) packages: Vec<Arc<ModPackage>>,
    title: String,
    pub(in crate::game) summary: String,
    pub(in crate::game) overrides: Vec<String>,
    pub(in crate::game) rules: RuleFiles,
    pub(in crate::game) ai: Option<Program>,
    pub(in crate::game) ais: Arc<[Arc<NamedAi>]>,
    pub(in crate::game) scripts: Vec<gameplay::Program>,
    pub(in crate::game) duplicate_scripts: bool,
    pub(in crate::game) generators: Arc<[Arc<Design>]>,
    pub(in crate::game) maps: Arc<[Arc<LocalMap>]>,
    pub(in crate::game) art: ArtLayers,
    pub(in crate::game) strings: Option<strings::ModStrings>,
    pub(in crate::game) audio: Option<mod_audio::ModAudio>,
    pub(in crate::game) effects: ModEffects,
}

/// Retain the last occurrence in its own position. File names never
/// participate in this comparison. Each ZIP has its own file namespace.
fn resolve_named_overrides<'a, T: 'a>(
    packages: &[Arc<ModPackage>],
    entries: impl Iterator<Item = &'a [Arc<T>]>,
    title: impl Fn(&T) -> &str,
    kind: &str,
    overrides: &mut Vec<String>,
) -> Result<Arc<[Arc<T>]>, String> {
    let mut result = Vec::<Arc<T>>::new();
    let mut count = 0;
    for (package, entries) in packages.iter().zip(entries) {
        for entry in entries {
            count += 1;
            if count > super::MAX_NAMED {
                return Err(format!(
                    "{} brings the total above 16 {kind}s. Disable a mod.",
                    package.name
                ));
            }
            let name = title(entry);
            if let Some(i) = result
                .iter()
                .position(|old| title(old).eq_ignore_ascii_case(name))
            {
                result.remove(i);
                overrides.push(format!(
                    "{} replaces {kind} {}.",
                    package.name,
                    name.strip_prefix("Mod ").unwrap_or(name)
                ));
            }
            result.push(entry.clone());
        }
    }
    Ok(result.into())
}

impl std::fmt::Debug for ModSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModSet")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl ModSet {
    /// A single manifest name or the size of the active set.
    pub fn name(&self) -> &str {
        &self.title
    }

    /// Composed rules patch layers across all enabled mods in load order.
    pub fn rules(&self) -> &RuleFiles {
        &self.rules
    }

    /// Effective default Lua AI program (`ai` manifest field), if any.
    pub fn ai(&self) -> Option<&Program> {
        self.ai.as_ref()
    }

    /// Effective named mod AIs (`ais` manifest field) as `(name, program)` pairs
    /// in load order.
    pub fn ais(&self) -> Vec<(&str, &Program)> {
        self.ais
            .iter()
            .map(|a| (a.name.as_str(), &a.program))
            .collect()
    }

    /// Display names of active named mod AIs, in effective load order.
    pub(in crate::game) fn ai_names(&self) -> Vec<String> {
        self.ais.iter().map(|a| a.name.clone()).collect()
    }

    /// Compiled Lua programs of active named mod AIs, parallel to [`Self::ais`].
    pub fn ai_programs(&self) -> Vec<Program> {
        self.ais.iter().map(|a| a.program.clone()).collect()
    }

    /// Ordered gameplay Lua scripts across all enabled mods.
    pub fn scripts(&self) -> &[gameplay::Program] {
        &self.scripts
    }

    /// Effective maps packaged across enabled mods.
    pub fn maps(&self) -> Vec<ModMap<'_>> {
        self.maps
            .iter()
            .map(|m| ModMap {
                name: &m.entry.label,
                hash: &m.hash,
                bytes: &m.bytes,
            })
            .collect()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::game) fn art_provider(&self) -> Option<&str> {
        self.art.last_provider()
    }

    pub(in crate::game) fn art_provider_summary(&self) -> Option<String> {
        self.art.provider_summary()
    }

    /// Check that every enabled mod in this set targets the mounted base installation.
    pub fn check_target(&self, pack: Pack) -> Result<(), String> {
        let active = match pack {
            Pack::Free => "Free Pack",
            Pack::Yuri => "Yuri's Revenge",
        };
        for package in &self.packages {
            if !package.target_game().matches(pack) {
                return Err(format!(
                    "{} targets {}, not {}.",
                    package.name,
                    package.target_game().label(),
                    active
                ));
            }
        }
        Ok(())
    }

    fn check_relations(
        packages: &[Arc<ModPackage>],
        disabled: &[&Arc<ModPackage>],
    ) -> Result<(), String> {
        // 1. Check that all required mods are present and enabled.
        for (i, package) in packages.iter().enumerate() {
            for dep in package.requires() {
                if providers_excluding(packages, dep, Some(i)).is_empty() {
                    if has_disabled_provider(disabled, dep) {
                        return Err(format!(
                            "{} requires '{dep}' (currently off).",
                            package.name
                        ));
                    }
                    return Err(format!("{} requires '{dep}'.", package.name));
                }
            }
        }
        for package in packages {
            for dep in &package.metadata.dependencies {
                let id = dep.id.as_str();
                let mut candidates = packages.iter().filter(|p| p.id() == Some(id));
                let Some(provider) = candidates.next() else {
                    let hint = if disabled.iter().any(|p| p.id() == Some(id)) {
                        " (currently off)"
                    } else {
                        ""
                    };
                    return Err(format!("{} requires library '{id}'{hint}.", package.name));
                };
                if candidates.next().is_some() {
                    return Err(format!("Ambiguous library id '{id}'"));
                }
                if let Some(version) = &dep.version
                    && provider.version() != Some(version.as_str())
                {
                    return Err(format!(
                        "{} requires library '{id}' version {version}.",
                        package.name
                    ));
                }
                if let Some(digest) = &dep.sha256
                    && provider.sha256_hex() != *digest
                {
                    return Err(format!(
                        "{} requires a different SHA-256 for library '{id}'.",
                        package.name
                    ));
                }
            }
        }
        // 2. Check that no two enabled mods conflict in either direction.
        for (i, package) in packages.iter().enumerate() {
            for conflict in package.conflicts() {
                if let Some(other) = providers_excluding(packages, conflict, Some(i))
                    .into_iter()
                    .next()
                {
                    return Err(format!(
                        "{} conflicts with '{}'.",
                        package.name, packages[other].name
                    ));
                }
            }
        }
        // 3. Check load order for libraries, requirements and soft hints.
        let mut out_of_order = None;
        for (i, package) in packages.iter().enumerate() {
            for (dep, dep_idx) in ordering_edges(packages, i) {
                if dep_idx > i {
                    out_of_order.get_or_insert((package.name(), packages[dep_idx].name(), dep));
                }
            }
        }
        if let Some((name, provider, dep)) = out_of_order {
            // Surface circular dependencies directly rather than suggesting an impossible reorder.
            let _ = dependency_order(packages)?;
            if provider.eq_ignore_ascii_case(dep) {
                return Err(format!("{name} must load after '{provider}'."));
            }
            return Err(format!("{name} must load after '{provider}' ({dep})."));
        }
        // With providers first, propagate the intersection of supported games
        // through required edges, including through an unrestricted intermediate.
        let mut targets = Vec::<(u8, bool)>::new();
        for (i, p) in packages.iter().enumerate() {
            let mut games = match p.target_game() {
                super::TargetGame::Any => 3,
                super::TargetGame::Free => 1,
                super::TargetGame::Yr => 2,
            };
            let mut linked = !p.metadata.dependencies.is_empty();
            for id in p
                .requires()
                .iter()
                .chain(p.metadata.dependencies.iter().map(|d| &d.id))
            {
                for j in providers_excluding(packages, id, Some(i)) {
                    games &= targets[j].0;
                    linked |= targets[j].1;
                }
            }
            if linked && games == 0 {
                return Err(format!("{} has incompatible library game targets.", p.name));
            }
            targets.push((games, linked));
        }
        Ok(())
    }

    fn compose_with_disabled(
        packages: Vec<Arc<ModPackage>>,
        disabled: &[&Arc<ModPackage>],
    ) -> Result<Self, String> {
        if packages.len() > MAX_MODS {
            return Err(format!(
                "Enable at most {MAX_MODS} mods ({} currently on). Disable a mod to apply.",
                packages.len()
            ));
        }
        let mut active_zip = archive::Usage::default();
        let mut active_effect_pixels = 0u64;
        let mut active_audio_bytes = 0usize;
        for package in &packages {
            active_zip.add_active(package.usage)?;
            active_effect_pixels =
                active_effect_pixels.saturating_add(package.unique_effect_pixels());
            if active_effect_pixels > MAX_EFFECT_PIXELS {
                return Err(format!(
                    "{} brings enabled effect sheets above the 16M pixel budget. Disable a mod.",
                    package.name
                ));
            }
            active_audio_bytes = active_audio_bytes.saturating_add(package.unique_audio_bytes());
            if active_audio_bytes > mod_audio::MAX_AUDIO_BYTES {
                return Err(format!(
                    "{} brings enabled mod audio above the 32 MiB budget. Disable a mod.",
                    package.name
                ));
            }
        }
        Self::check_relations(&packages, disabled)?;
        let resolved = super::linking::resolve(&packages)?;
        let mut rules = RuleFiles::default();
        let mut scripts = Vec::new();
        let mut first_script = std::collections::BTreeMap::new();
        let mut layouts = layout::Budget::default();
        let mut overrides = Vec::new();
        let mut ai = None;
        let mut art_layers = Vec::new();
        let mut mod_strings: Option<strings::ModStrings> = None;
        let mut composed_audio: Option<mod_audio::ModAudio> = None;
        let mut effects = ModEffects::default();
        let mut effect_count = 0usize;
        let mut contents = Contents::default();
        for (package, inputs) in packages.iter().zip(&resolved) {
            contents.include(package.contents());
            if inputs.rules.replaces_base() && !rules.is_empty() {
                overrides.push(format!("{} replaces all earlier rules.", package.name));
            }
            rules.append(&inputs.rules)?;
            // Copies have independent memory and still count toward the
            // budget. Point each duplicate at the first active instance.
            for script in &inputs.programs.scripts {
                let number = scripts.len() + 1;
                let (first, name) = *first_script
                    .entry(script.digest())
                    .or_insert((number, package.name()));
                if number != first {
                    overrides.push(format!(
                        "Duplicate gameplay scripts #{first} ({name}) and #{number} ({}). Both run.",
                        package.name
                    ));
                }
                scripts.push(script.clone());
            }
            layouts
                .include(package.layouts)
                .map_err(|why| format!("{} / {why} Disable a map mod.", package.name))?;
            if let Some(program) = &inputs.programs.ai
                && ai.replace(program.clone()).is_some()
            {
                overrides.push(format!("{} replaces the Lua opponent.", package.name));
            }
            if let Some(bundle) = &package.art {
                if !art_layers.is_empty() {
                    overrides.push(format!("{} layers art over earlier mods.", package.name));
                }
                art_layers.push((package.name.clone(), bundle.clone()));
            }
            if let Some(s) = &package.strings {
                if let Some(existing) = &mut mod_strings {
                    overrides.push(format!(
                        "{} layers custom strings over earlier mods.",
                        package.name
                    ));
                    existing.merge_from(s);
                } else {
                    mod_strings = Some(s.clone());
                }
                if mod_strings
                    .as_ref()
                    .is_some_and(|m| m.len() > strings::MAX_COMBINED_ENTRIES)
                {
                    return Err(format!(
                        "{} brings the total above {} custom strings. Disable a mod.",
                        package.name,
                        strings::MAX_COMBINED_ENTRIES
                    ));
                }
            }
            if let Some(a) = &package.audio {
                if let Some(existing) = &mut composed_audio {
                    overrides.push(format!(
                        "{} layers custom audio over earlier mods.",
                        package.name
                    ));
                    existing.merge_from(a);
                } else {
                    composed_audio = Some(a.clone());
                }
                if let Some(combined) = &composed_audio {
                    combined.check_combined_limits(&package.name)?;
                }
            }
            for (trigger, sheet) in &inputs.effects {
                effect_count += 1;
                if effect_count > MAX_EFFECTS {
                    return Err(format!(
                        "{} brings the total above {MAX_EFFECTS} mod effects. Disable a mod.",
                        package.name
                    ));
                }
                match trigger {
                    EffectTrigger::VehicleDestroyed => {
                        if effects.vehicle_destroyed.replace(sheet.clone()).is_some() {
                            overrides.push(format!(
                                "{} replaces the vehicle destruction effect.",
                                package.name
                            ));
                        }
                    }
                    EffectTrigger::UnitDestroyed(target) => {
                        if effects
                            .destroyed_by_type
                            .insert(target.clone(), sheet.clone())
                            .is_some()
                        {
                            overrides.push(format!(
                                "{} replaces destruction effect {target}.",
                                package.name
                            ));
                        }
                    }
                    EffectTrigger::Anim(target) => {
                        if effects
                            .anims
                            .insert(target.clone(), sheet.clone())
                            .is_some()
                        {
                            overrides.push(format!(
                                "{} replaces animation effect {target}.",
                                package.name
                            ));
                        }
                    }
                }
            }
        }
        effects.assign_ids();
        let art = ArtLayers::from_layers(art_layers);
        let maps = resolve_named_overrides(
            &packages,
            packages.iter().map(|p| p.maps.as_slice()),
            |m| &m.entry.label,
            "map",
            &mut overrides,
        )?;
        let generators = resolve_named_overrides(
            &packages,
            resolved.iter().map(|r| r.programs.generators.as_slice()),
            |m| &m.name,
            "design",
            &mut overrides,
        )?;
        let ais = resolve_named_overrides(
            &packages,
            resolved.iter().map(|r| r.programs.ais.as_slice()),
            |a| &a.name,
            "AI",
            &mut overrides,
        )?;
        let title = match &packages[..] {
            [p] => p.name.clone(),
            _ => format!("{} mods", packages.len()),
        };
        let duplicate_scripts = first_script.len() != scripts.len();
        Ok(Self {
            packages,
            title,
            summary: contents.summary(None),
            overrides,
            rules,
            ai,
            ais,
            scripts,
            duplicate_scripts,
            generators,
            maps,
            art,
            strings: mod_strings,
            audio: composed_audio,
            effects,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod stage_remote_tests {
    use super::*;
    use crate::game::mod_package::tests::zip;
    use serde_json::json;

    fn make_pkg(name: &str, id: Option<&str>, credits: u32) -> Arc<ModPackage> {
        let mut manifest = json!({
            "schema": 1,
            "name": name,
            "rules": ["r.jsonc"]
        });
        if let Some(id) = id {
            manifest["id"] = json!(id);
        }
        let rule = json!({"schema": 1, "mode": "patch", "sim": {"general": {"economy": {
            "min_money": 2000, "max_money": 26000, "money": credits, "money_increment": 500, "crates": false
        }}}});
        let bytes = zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("r.jsonc", rule.to_string().as_bytes()),
        ]);
        Arc::new(ModPackage::parse(&bytes).unwrap())
    }

    #[test]
    fn stage_remote_adds_new_enabled_and_disabled_without_mutating_original() {
        let mut base = ModLibrary::default();
        let p1 = make_pkg("Alpha", None, 10000);
        base.add(p1.clone()).unwrap();
        base.save_profile(Some("Main")).unwrap();

        let p2 = make_pkg("Beta", None, 11000);
        assert_eq!(base.find_remote_conflict(&p2), RemoteMatch::None);

        let (staged_on, idx_on) = base.stage_remote(p2.clone(), true).unwrap();
        assert_eq!(idx_on, 1);
        assert_eq!(base.entries.len(), 1);
        assert_eq!(base.active_profile(), Some("Main"));
        assert_eq!(staged_on.entries.len(), 2);
        assert!(staged_on.entries[1].enabled);
        assert_eq!(staged_on.active_profile(), None);

        let (staged_off, idx_off) = base.stage_remote(p2, false).unwrap();
        assert_eq!(idx_off, 1);
        assert!(!staged_off.entries[1].enabled);
        assert_eq!(staged_off.active_profile(), None);
    }

    #[test]
    fn stage_remote_handles_identical_sha256_and_in_place_replacement() {
        let mut base = ModLibrary::default();
        let v1 = make_pkg("Alpha", Some("alpha-mod"), 10000);
        base.add(v1.clone()).unwrap();
        base.entries[0].enabled = false;
        base.save_profile(Some("Preset")).unwrap();

        assert_eq!(
            base.find_remote_conflict(&v1),
            RemoteMatch::Exact {
                index: 0,
                enabled: false
            }
        );

        // Identical SHA-256 with enabled=false makes no state change and keeps profile.
        let (same_off, idx) = base.stage_remote(v1.clone(), false).unwrap();
        assert_eq!(idx, 0);
        assert!(!same_off.entries[0].enabled);
        assert_eq!(same_off.active_profile(), Some("Preset"));

        // Identical SHA-256 with enabled=true enables in place and clears active_profile.
        let (same_on, idx) = base.stage_remote(v1, true).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(same_on.entries.len(), 1);
        assert!(same_on.entries[0].enabled);
        assert_eq!(same_on.active_profile(), None);

        // Different SHA-256 matching same effective_id (even with different display name) replaces in place.
        let v2 = make_pkg("Alpha Remastered", Some("alpha-mod"), 12000);
        assert_eq!(
            same_on.find_remote_conflict(&v2),
            RemoteMatch::Replaces {
                index: 0,
                name: "Alpha".into(),
                enabled: true
            }
        );

        let (replaced_off, idx) = same_on.stage_remote(v2.clone(), false).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(replaced_off.entries.len(), 1);
        assert_eq!(replaced_off.entries[0].package.name(), "Alpha Remastered");
        assert!(!replaced_off.entries[0].enabled);

        let (replaced_on, idx) = same_on.stage_remote(v2, true).unwrap();
        assert_eq!(idx, 0);
        assert!(replaced_on.entries[0].enabled);
    }

    #[test]
    fn stage_remote_rejects_ambiguous_collision_and_local_mod_cap() {
        // Two distinct entries where incoming mod matches one by name and the other by id.
        let mut dual = ModLibrary::default();
        dual.add(make_pkg("Twin", None, 10000)).unwrap();
        dual.add(make_pkg("Other", Some("shared-id"), 11000))
            .unwrap();
        let colliding = make_pkg("twin", Some("shared-id"), 12000);
        assert!(dual.stage_remote(colliding, true).is_err());
        assert_eq!(dual.entries.len(), 2);

        // LOCAL_MAX_MODS (32) overflow leaves original untouched.
        let mut full = ModLibrary::default();
        for i in 0..LOCAL_MAX_MODS {
            full.add(make_pkg(&format!("Mod {i}"), None, 10000 + i as u32))
                .unwrap();
        }
        let extra = make_pkg("Overflow", None, 20000);
        assert!(full.stage_remote(extra, false).is_err());
        assert_eq!(full.entries.len(), LOCAL_MAX_MODS);
    }
}
