//! A library owns the player's choices, including the disabled ones. A set
//! has only the enabled inputs and their single interpretation for play and
//! sharing. Reordering or previewing a choice never reopens a file.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use bytes::Bytes;
use glasnost_ai::{gameplay, lua::Program};
use glasnost_mapgen::Pack;
use glasnost_net::lobby::content::{FileInfo, MAX_MODS, ModInfo, valid_label};
use glasnost_sim::mission::{MissionKey, MissionOpening, MissionRuntimeMeta};
use glasnost_sim::mod_options::{Constraints, ModOptions};
use glasnost_sim::rules::SimRules;
use glasnost_ui::setup::ModOption;
use serde::{Deserialize, Serialize};

use super::{
    ArtLayers, Contents, Design, EffectTrigger, LocalMap, MAX_EFFECTS, ModEffects, ModPackage,
    NamedAi, PresentationContent, ProviderId, RuleFiles, Work, archive, campaign, layout,
    mod_audio, mod_tileset, mod_vfx, options, strings,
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
    pub(super) vfx_pixel_limit: u64,
    pub(super) tileset_pixel_limit: u64,
    pub(super) campaign_art_pixel_limit: u64,
    pub(super) campaign_text_byte_limit: usize,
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
    pub(super) vfx_pixels: u64,
    pub(super) tileset_pixels: u64,
    pub(super) campaign_art_pixels: u64,
    pub(super) campaign_text_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self::active()
    }
}

impl Budget {
    /// Strict active-match / room transfer budget (64 MiB, 512 entries, 16M px, 32 MiB audio, 4M VFX px, 8M tileset px, 4M campaign art px, 2 MiB campaign text).
    pub(super) fn active() -> Self {
        Self {
            archive_limits: archive::Limits::ACTIVE,
            effect_pixel_limit: MAX_EFFECT_PIXELS,
            audio_byte_limit: mod_audio::MAX_AUDIO_BYTES,
            vfx_pixel_limit: mod_vfx::MAX_VFX_PIXELS,
            tileset_pixel_limit: mod_tileset::MAX_TILESET_PIXELS,
            campaign_art_pixel_limit: campaign::ACTIVE_CAMPAIGN_ART_PIXELS,
            campaign_text_byte_limit: campaign::ACTIVE_CAMPAIGN_TEXT_BYTES,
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
            vfx_pixels: 0,
            tileset_pixels: 0,
            campaign_art_pixels: 0,
            campaign_text_bytes: 0,
        }
    }

    /// Wider local installed library budget (256 MiB, 2048 entries, 64M px, 128 MiB audio, 16M VFX px, 32M tileset px, 8M campaign art px, 8 MiB campaign text).
    pub(super) fn local() -> Self {
        Self {
            archive_limits: archive::Limits::LOCAL,
            effect_pixel_limit: LOCAL_MAX_EFFECT_PIXELS,
            audio_byte_limit: LOCAL_MAX_AUDIO_BYTES,
            vfx_pixel_limit: mod_vfx::LOCAL_MAX_VFX_PIXELS,
            tileset_pixel_limit: mod_tileset::LOCAL_MAX_TILESET_PIXELS,
            campaign_art_pixel_limit: campaign::LOCAL_CAMPAIGN_ART_PIXELS,
            campaign_text_byte_limit: campaign::LOCAL_CAMPAIGN_TEXT_BYTES,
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
            vfx_pixels: 0,
            tileset_pixels: 0,
            campaign_art_pixels: 0,
            campaign_text_bytes: 0,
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
            .checked_add(package.unique_effect_pixels())
            .ok_or_else(|| "combined effect sheet pixel budget overflow".to_owned())?;
        if total > self.effect_pixel_limit {
            let m = self.effect_pixel_limit / (1024 * 1024);
            return Err(format!("combined effect sheets exceed {m}M pixel budget"));
        }
        self.effect_pixels = total;
        let total_audio = self
            .audio_bytes
            .checked_add(package.unique_audio_bytes())
            .ok_or_else(|| "combined mod audio byte budget overflow".to_owned())?;
        if total_audio > self.audio_byte_limit {
            let mib = self.audio_byte_limit / (1024 * 1024);
            return Err(format!("combined mod audio exceeds {mib} MiB budget"));
        }
        self.audio_bytes = total_audio;
        let total_vfx = self
            .vfx_pixels
            .checked_add(package.unique_vfx_pixels())
            .ok_or_else(|| "combined VFX texture pixel budget overflow".to_owned())?;
        if total_vfx > self.vfx_pixel_limit {
            let m = self.vfx_pixel_limit / (1024 * 1024);
            return Err(format!("combined VFX textures exceed {m}M pixel budget"));
        }
        self.vfx_pixels = total_vfx;
        let total_tilesets = self
            .tileset_pixels
            .checked_add(package.unique_tileset_pixels())
            .ok_or_else(|| "combined tileset texture pixel budget overflow".to_owned())?;
        if total_tilesets > self.tileset_pixel_limit {
            let m = self.tileset_pixel_limit / (1024 * 1024);
            return Err(format!(
                "combined tileset textures exceed {m}M pixel budget"
            ));
        }
        self.tileset_pixels = total_tilesets;
        let total_campaign_art = self
            .campaign_art_pixels
            .checked_add(package.campaign_art_pixels())
            .ok_or_else(|| "combined campaign art pixel budget overflow".to_owned())?;
        if total_campaign_art > self.campaign_art_pixel_limit {
            let m = self.campaign_art_pixel_limit / 1_000_000;
            return Err(format!("combined campaign art exceeds {m}M pixel budget"));
        }
        self.campaign_art_pixels = total_campaign_art;
        let total_campaign_text = self
            .campaign_text_bytes
            .checked_add(package.campaign_text_bytes())
            .ok_or_else(|| "combined campaign text byte budget overflow".to_owned())?;
        if total_campaign_text > self.campaign_text_byte_limit {
            let mib = self.campaign_text_byte_limit / (1024 * 1024);
            return Err(format!("combined campaign text exceeds {mib} MiB budget"));
        }
        self.campaign_text_bytes = total_campaign_text;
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

    /// Whether every entry in this library (including disabled rows) is a
    /// client-only cosmetic package with no gameplay fields.
    pub fn all_local_cosmetic_only(&self) -> bool {
        self.entries
            .iter()
            .all(|e| e.package.is_local_cosmetic_only())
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

/// Stable Kahn's topological sort over a subset of `packages` (identified by
/// `subset` indices) using all ordering edges internal to
/// that subset.
fn kahn_subset(packages: &[Arc<ModPackage>], subset: &[usize]) -> Result<Vec<usize>, String> {
    let m = subset.len();
    if m <= 1 {
        return Ok(subset.to_vec());
    }
    let sub_pkgs: Vec<Arc<ModPackage>> = subset.iter().map(|&idx| packages[idx].clone()).collect();
    let mut adj = vec![Vec::<usize>::new(); m];
    let mut in_degree = vec![0usize; m];
    for (i, degree) in in_degree.iter_mut().enumerate() {
        for (_, u) in ordering_edges(&sub_pkgs, i) {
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
    let mut local_order = Vec::with_capacity(m);
    while let Some(Reverse(u)) = ready.pop() {
        local_order.push(u);
        for &v in &adj[u] {
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                ready.push(Reverse(v));
            }
        }
    }
    if local_order.len() != m {
        let mut in_cycle: Vec<bool> = in_degree.iter().map(|&deg| deg > 0).collect();
        let mut out_degree = vec![0usize; m];
        let mut rev = vec![Vec::<usize>::new(); m];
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
        let mut sinks: Vec<usize> = (0..m)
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
        let cycle: Vec<&str> = sub_pkgs
            .iter()
            .enumerate()
            .filter_map(|(i, p)| in_cycle[i].then_some(p.name()))
            .collect();
        return Err(format!(
            "Circular dependency between: {}.",
            cycle.join(", ")
        ));
    }
    Ok(local_order.into_iter().map(|li| subset[li]).collect())
}

/// Partition-first stable Kahn's topological sort: shared-eligible packages are
/// ordered strictly using edges among shared-eligible packages (so toggling a
/// local cosmetic never reorders shared rules), followed by client-only
/// cosmetic packages ordered separately after them.
fn dependency_order(packages: &[Arc<ModPackage>]) -> Result<Option<Vec<usize>>, String> {
    let n = packages.len();
    if n <= 1 {
        return Ok(None);
    }
    let shared: Vec<usize> = packages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.is_shared_eligible().then_some(i))
        .collect();
    let cosmetics: Vec<usize> = packages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.is_local_cosmetic_only().then_some(i))
        .collect();

    let mut order = Vec::with_capacity(n);
    order.extend(kahn_subset(packages, &shared)?);
    order.extend(kahn_subset(packages, &cosmetics)?);

    if order.iter().enumerate().all(|(pos, &idx)| pos == idx) {
        Ok(None)
    } else {
        Ok(Some(order))
    }
}

/// Resolved mission controller metadata carried on [`LaunchPrograms`] for a
/// campaign mission launch (`#631` R2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMissionLaunch {
    /// Index of the owning campaign package in [`ModSet::packages`].
    pub owner_zip_index: usize,
    /// Explicit manifest ID of the owning campaign package.
    pub owner_id: String,
    /// Display name of the owning campaign package.
    pub owner_label: String,
    /// Zero-based declaration index of the `mission: true` script in the owning
    /// package's `scripts` array.
    pub script_decl_index: usize,
    /// Selected mission ID within the owning campaign.
    pub mission_id: String,
    /// Exact [`MissionKey`] bound onto the mission controller.
    pub key: MissionKey,
}

/// Explicit, mutually exclusive gameplay program selection for a match launch,
/// room, save/restore, or checker sample (`#631` R2).
///
/// Ordinary launches carry only ordinary (`mission: false`) scripts; mission
/// launches carry strictly the selected campaign ZIP's mission-bound controller.
#[derive(Clone, Debug)]
pub struct LaunchPrograms {
    /// Ordered executable gameplay programs.
    pub scripts: Vec<gameplay::Program>,
    /// Parallel `(owner_label, 1-based declaration number)` attribution matching
    /// `Play::script_sources`.
    pub script_sources: Vec<(String, usize)>,
    /// Present iff this selection targets a campaign mission.
    pub mission: Option<ResolvedMissionLaunch>,
}

/// Read-only view of one active campaign in a [`ModSet`], in load order.
#[derive(Clone, Copy, Debug)]
pub struct ActiveCampaign<'a> {
    /// Index of the owning package in [`ModSet::packages`].
    pub owner_zip_index: usize,
    /// Owning validated package.
    pub package: &'a ModPackage,
    /// Validated campaign manifest.
    pub campaign: &'a campaign::CampaignManifest,
}

struct CompiledMissionController {
    owner_id: String,
    owner_label: String,
    program: gameplay::Program,
}

/// Immutable effective inputs. The game, previews and rooms all use this
/// result. Disabled archives cannot be reached through this type.
pub struct ModSet {
    pub(in crate::game) packages: Vec<Arc<ModPackage>>,
    options: options::Definitions,
    title: String,
    pub(in crate::game) summary: String,
    pub(in crate::game) overrides: Vec<String>,
    pub(in crate::game) rules: RuleFiles,
    pub(in crate::game) ai: Option<Program>,
    pub(in crate::game) ais: Arc<[Arc<NamedAi>]>,
    /// Ordinary (non-mission) gameplay scripts only. Campaign `mission: true`
    /// controllers are isolated in `mission_controllers` and selected via
    /// [`ModSet::launch_programs_for_mission`].
    pub(in crate::game) scripts: Vec<gameplay::Program>,
    ordinary_script_sources: Vec<(String, usize)>,
    mission_controllers: BTreeMap<(usize, usize), CompiledMissionController>,
    pub(in crate::game) duplicate_scripts: bool,
    pub(in crate::game) generators: Arc<[Arc<Design>]>,
    pub(in crate::game) maps: Arc<[Arc<LocalMap>]>,
    pub(in crate::game) art: ArtLayers,
    pub(in crate::game) strings: Option<strings::ModStrings>,
    pub(in crate::game) audio: Option<mod_audio::ModAudio>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(in crate::game) vfx: Option<Arc<mod_vfx::ModVfx>>,
    pub(in crate::game) tilesets: Option<Arc<mod_tileset::ModTilesets>>,
    // One binding list per package in this selection. Imported sheets
    // share provider pixels but take their place in the consumer's layer.
    effect_layers: Vec<super::linking::Effects>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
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

    /// Ordered ordinary (non-mission) gameplay Lua scripts across enabled mods.
    ///
    /// Campaign `mission: true` controllers are excluded here and selected
    /// explicitly via [`Self::launch_programs_for_mission`].
    pub fn scripts(&self) -> &[gameplay::Program] {
        &self.scripts
    }

    /// Explicit executable program selection for ordinary (non-mission) games.
    pub fn launch_programs_ordinary(&self) -> LaunchPrograms {
        LaunchPrograms {
            scripts: self.scripts.clone(),
            script_sources: self.ordinary_script_sources.clone(),
            mission: None,
        }
    }

    /// Explicit executable program selection for one campaign mission.
    ///
    /// Returns strictly the selected campaign ZIP's mission-bound controller
    /// (zero ordinary gameplay scripts and zero other campaign controllers)
    /// along with exact `(owner_label, 1-based declaration index)` attribution.
    pub fn launch_programs_for_mission(
        &self,
        owner_id: &str,
        mission_id: &str,
        meta: &MissionRuntimeMeta,
    ) -> Result<LaunchPrograms, String> {
        let Some(active) = self.campaign_by_owner(owner_id) else {
            return Err(format!("campaign owner '{owner_id}' is not active"));
        };
        let Some(mission) = active.campaign.mission(mission_id) else {
            return Err(format!(
                "campaign '{owner_id}' does not declare mission '{mission_id}'"
            ));
        };
        let Some((_map_idx, _map, map_meta)) = active.package.find_mission_map(&mission.map) else {
            return Err(format!(
                "campaign '{owner_id}' mission '{mission_id}' map '{}' not found in owner ZIP",
                mission.map
            ));
        };
        let expected_shared = self.shared_inputs_digest();
        if meta.key.owner_id != owner_id
            || meta.key.owner_version != active.campaign.owner_version()
            || meta.key.owner_zip_sha256 != active.package.zip_sha256()
            || meta.key.mission_id != mission_id
            || meta.key.map_name != mission.map
            || meta.key.map_sha256 != map_meta.sha256()
            || meta.key.shared_inputs_digest != expected_shared
        {
            return Err(format!(
                "mission runtime metadata does not match active campaign '{owner_id}' mission '{mission_id}'"
            ));
        }
        let Some(decl_idx) = active.package.mission_script_index() else {
            return Err(format!(
                "campaign '{owner_id}' has no compiled mission controller"
            ));
        };
        let Some(controller) = self
            .mission_controllers
            .get(&(active.owner_zip_index, decl_idx))
        else {
            return Err(format!(
                "campaign '{owner_id}' mission controller not found in resolved set"
            ));
        };
        debug_assert_eq!(controller.owner_id, owner_id);
        let bound = controller.program.bind_mission(meta)?;
        Ok(LaunchPrograms {
            scripts: vec![bound],
            script_sources: vec![(controller.owner_label.clone(), decl_idx + 1)],
            mission: Some(ResolvedMissionLaunch {
                owner_zip_index: active.owner_zip_index,
                owner_id: owner_id.to_owned(),
                owner_label: controller.owner_label.clone(),
                script_decl_index: decl_idx,
                mission_id: mission_id.to_owned(),
                key: meta.key.clone(),
            }),
        })
    }

    /// Whether any ordinary gameplay script OR any campaign `mission: true`
    /// controller in this set subscribes to `mod_action` (`#631` R7 P1.1).
    pub fn has_any_action_listener(&self) -> bool {
        self.scripts
            .iter()
            .any(gameplay::Program::subscribes_mod_action)
            || self
                .mission_controllers
                .values()
                .any(|c| c.program.subscribes_mod_action())
    }

    /// Whether `mod_action` is listened to ONLY by a campaign `mission: true`
    /// controller and by NO ordinary gameplay script (`#631` R7 P1.1).
    pub fn has_campaign_only_action_listener(&self) -> bool {
        !self
            .scripts
            .iter()
            .any(gameplay::Program::subscribes_mod_action)
            && self
                .mission_controllers
                .values()
                .any(|c| c.program.subscribes_mod_action())
    }

    /// All active campaigns in enabled package load order.
    pub fn campaigns(&self) -> Vec<ActiveCampaign<'_>> {
        self.packages
            .iter()
            .enumerate()
            .filter_map(|(owner_zip_index, package)| {
                package.campaign.as_ref().map(|campaign| ActiveCampaign {
                    owner_zip_index,
                    package: package.as_ref(),
                    campaign,
                })
            })
            .collect()
    }

    /// Whether this active set contains at least one campaign package.
    pub fn has_campaigns(&self) -> bool {
        self.packages.iter().any(|p| p.campaign.is_some())
    }

    /// Look up an active campaign directly by its explicit manifest `id`.
    pub fn campaign_by_owner(&self, owner_id: &str) -> Option<ActiveCampaign<'_>> {
        self.packages
            .iter()
            .enumerate()
            .find_map(|(owner_zip_index, package)| {
                if package.id() == Some(owner_id) {
                    package.campaign.as_ref().map(|campaign| ActiveCampaign {
                        owner_zip_index,
                        package: package.as_ref(),
                        campaign,
                    })
                } else {
                    None
                }
            })
    }

    /// Domain-separated canonical digest over ordered shared-eligible ZIP
    /// SHA-256 digests (including providers, excluding local cosmetics).
    pub fn shared_inputs_digest(&self) -> [u8; 32] {
        let digests: Vec<[u8; 32]> = self
            .packages
            .iter()
            .filter(|p| p.is_shared_eligible())
            .map(|p| p.file.digest)
            .collect();
        glasnost_sim::mission::shared_inputs_digest(&digests)
    }

    /// Direct same-ZIP lookup for a mission map owned by `owner_id` using its
    /// exact manifest `maps[].name`. Never consults merged `ModSet::maps` or
    /// installed base maps.
    pub(in crate::game) fn mission_map(
        &self,
        owner_id: &str,
        raw_map_name: &str,
    ) -> Option<(usize, &Arc<LocalMap>)> {
        let active = self.campaign_by_owner(owner_id)?;
        active
            .package
            .find_mission_map(raw_map_name)
            .map(|(idx, map, _meta)| (idx, map))
    }

    /// Direct same-ZIP lookup returning `(map_index, &Arc<LocalMap>, &LayoutMeta)`.
    pub(in crate::game) fn mission_map_with_meta(
        &self,
        owner_id: &str,
        raw_map_name: &str,
    ) -> Option<(usize, &Arc<LocalMap>, &layout::LayoutMeta)> {
        let active = self.campaign_by_owner(owner_id)?;
        active.package.find_mission_map(raw_map_name)
    }

    /// Direct same-ZIP lookup returning `(map_index, &LayoutMeta)` for a mission map.
    pub fn mission_map_meta(
        &self,
        owner_id: &str,
        raw_map_name: &str,
    ) -> Option<(usize, &layout::LayoutMeta)> {
        let active = self.campaign_by_owner(owner_id)?;
        active
            .package
            .find_mission_map(raw_map_name)
            .map(|(idx, _map, meta)| (idx, meta))
    }

    /// Direct same-ZIP lookup returning raw validated `.map` bytes for a
    /// mission map owned by `owner_id`. Never consults merged [`Self::maps`].
    pub fn mission_map_bytes(&self, owner_id: &str, raw_map_name: &str) -> Option<&[u8]> {
        let active = self.campaign_by_owner(owner_id)?;
        active
            .package
            .find_mission_map(raw_map_name)
            .map(|(_idx, map, _meta)| map.bytes.as_slice())
    }

    /// Convenience wrapper validating and constructing the deterministic
    /// `(MissionOpening, MissionRuntimeMeta, MissionKey)` triple directly from
    /// this active [`ModSet`].
    pub fn build_mission_opening(
        &self,
        owner_id: &str,
        mission_id: &str,
        rules: &SimRules,
        offered_countries: &[String],
    ) -> Result<(MissionOpening, MissionRuntimeMeta, MissionKey), String> {
        let active = self
            .campaign_by_owner(owner_id)
            .ok_or_else(|| format!("campaign owner '{owner_id}' is not active"))?;
        let mission = active
            .campaign
            .mission(mission_id)
            .ok_or_else(|| format!("campaign '{owner_id}' has no mission '{mission_id}'"))?;
        let (_map_idx, _map, map_meta) = active.package.find_mission_map(&mission.map).ok_or_else(
            || {
                format!(
                    "campaign '{owner_id}' mission '{mission_id}' map '{}' missing in owner ZIP",
                    mission.map
                )
            },
        )?;
        let named_ais: Vec<&str> = self.ais.iter().map(|a| a.name.as_str()).collect();
        active.campaign.build_mission_opening(
            mission,
            rules,
            offered_countries,
            map_meta,
            &named_ais,
            self.shared_inputs_digest(),
        )
    }

    /// Settings need the verified archive identities of the option owners.
    pub(crate) fn option_packages(&self) -> impl Iterator<Item = &ModPackage> {
        self.packages
            .iter()
            .map(AsRef::as_ref)
            .filter(|package| !package.options().is_empty())
    }

    /// Did the room inherit these option owners from the local selection?
    /// Sharing may project the list, but a separately loaded ZIP (even one
    /// with identical bytes) must not grant ownership of local preferences.
    pub(in crate::game) fn shares_option_owners(&self, local: &Self) -> bool {
        self.option_packages()
            .map(std::ptr::from_ref)
            .eq(local.option_packages().map(std::ptr::from_ref))
    }

    /// Options in package load order and then manifest declaration order.
    pub fn options(&self) -> &[ModOption] {
        &self.options.declarations
    }

    /// Complete initial values for a fresh match, in canonical owner/key order.
    pub fn option_defaults(&self) -> ModOptions {
        self.options.defaults.clone()
    }

    /// Exact domains for validating received or recorded values without UI metadata.
    pub fn option_constraints(&self) -> &Constraints {
        &self.options.constraints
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

    /// Composed presentation-only VFX set across enabled packages, if any.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn vfx(&self) -> Option<&Arc<mod_vfx::ModVfx>> {
        self.vfx.as_ref()
    }

    /// Composed presentation-only tilesets & biomes across enabled packages, if any.
    pub(crate) fn tilesets(&self) -> Option<&Arc<mod_tileset::ModTilesets>> {
        self.tilesets.as_ref()
    }

    /// Ordered client-only cosmetic packages enabled in this set.
    pub(crate) fn local_cosmetics(&self) -> Vec<Arc<ModPackage>> {
        self.packages
            .iter()
            .filter(|p| p.is_local_cosmetic_only())
            .cloned()
            .collect()
    }

    /// Compose a new [`ModSet`] containing ONLY the shared-eligible packages
    /// from `self` in their existing order. Returns `Ok(None)` when all enabled
    /// packages are client-only cosmetics.
    pub fn compose_shared(&self) -> Result<Option<Arc<ModSet>>, String> {
        let shared: Vec<Arc<ModPackage>> = self
            .packages
            .iter()
            .filter(|p| p.is_shared_eligible())
            .cloned()
            .collect();
        if shared.is_empty() {
            return Ok(None);
        }
        Ok(Some(Arc::new(Self::compose_with_disabled(shared, &[])?)))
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
        let shared_pkgs: Vec<Arc<ModPackage>> = packages
            .iter()
            .filter(|p| p.is_shared_eligible())
            .cloned()
            .collect();
        let disabled_shared: Vec<&Arc<ModPackage>> = disabled
            .iter()
            .copied()
            .filter(|p| p.is_shared_eligible())
            .collect();

        // 1. Partition-first `requires` validation:
        //    - Shared-eligible mods MUST resolve `requires` strictly within shared-eligible mods.
        //    - Local cosmetic mods may require either shared or local cosmetic mods.
        for (i, package) in packages.iter().enumerate() {
            if package.is_shared_eligible() {
                for dep in package.requires() {
                    let shared_providers = providers_excluding(
                        &shared_pkgs,
                        dep,
                        shared_pkgs.iter().position(|p| Arc::ptr_eq(p, package)),
                    );
                    if shared_providers.is_empty() {
                        if !providers_excluding(packages, dep, Some(i)).is_empty() {
                            return Err(format!(
                                "{} requires '{dep}', which is a client-only cosmetic mod and cannot be required by a shared mod.",
                                package.name
                            ));
                        }
                        if has_disabled_provider(&disabled_shared, dep) {
                            return Err(format!(
                                "{} requires '{dep}' (currently off).",
                                package.name
                            ));
                        }
                        return Err(format!("{} requires '{dep}'.", package.name));
                    }
                }
            } else {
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
        }
        for package in &shared_pkgs {
            for dep in &package.metadata.dependencies {
                let id = dep.id.as_str();
                let mut candidates = shared_pkgs.iter().filter(|p| p.id() == Some(id));
                let Some(provider) = candidates.next() else {
                    let hint = if disabled_shared.iter().any(|p| p.id() == Some(id)) {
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
        // Shared dependencies and ordering cannot be satisfied or
        // shadowed by cosmetics. Optional cosmetics may require either.
        let mut out_of_order = None;
        for (i, package) in shared_pkgs.iter().enumerate() {
            for (dep, j) in ordering_edges(&shared_pkgs, i) {
                if j > i {
                    out_of_order.get_or_insert((package.name(), shared_pkgs[j].name(), dep));
                }
            }
        }
        for (i, package) in packages.iter().enumerate() {
            if package.is_shared_eligible() {
                continue;
            }
            for (dep, j) in ordering_edges(packages, i) {
                if j > i {
                    out_of_order.get_or_insert((package.name(), packages[j].name(), dep));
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
        for (i, p) in shared_pkgs.iter().enumerate() {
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
                for j in providers_excluding(&shared_pkgs, id, Some(i)) {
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
        let mut active_vfx_pixels = 0u64;
        let mut active_tileset_pixels = 0u64;
        let mut active_campaign_art_pixels = 0u64;
        let mut active_campaign_text_bytes = 0usize;
        for package in &packages {
            active_zip.add_active(package.usage)?;
            active_effect_pixels = active_effect_pixels
                .checked_add(package.unique_effect_pixels())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled effect sheet pixel budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_effect_pixels > MAX_EFFECT_PIXELS {
                return Err(format!(
                    "{} brings enabled effect sheets above the 16M pixel budget. Disable a mod.",
                    package.name
                ));
            }
            active_audio_bytes = active_audio_bytes
                .checked_add(package.unique_audio_bytes())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled mod audio byte budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_audio_bytes > mod_audio::MAX_AUDIO_BYTES {
                return Err(format!(
                    "{} brings enabled mod audio above the 32 MiB budget. Disable a mod.",
                    package.name
                ));
            }
            active_vfx_pixels = active_vfx_pixels
                .checked_add(package.unique_vfx_pixels())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled VFX pixel budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_vfx_pixels > mod_vfx::MAX_VFX_PIXELS {
                return Err(format!(
                    "{} brings enabled VFX textures above the 4M pixel budget. Disable a mod.",
                    package.name
                ));
            }
            active_tileset_pixels = active_tileset_pixels
                .checked_add(package.unique_tileset_pixels())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled tileset pixel budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_tileset_pixels > mod_tileset::MAX_TILESET_PIXELS {
                return Err(format!(
                    "{} brings enabled tileset textures above the 8M pixel budget. Disable a mod.",
                    package.name
                ));
            }
            active_campaign_art_pixels = active_campaign_art_pixels
                .checked_add(package.campaign_art_pixels())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled campaign art pixel budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_campaign_art_pixels > campaign::ACTIVE_CAMPAIGN_ART_PIXELS {
                return Err(format!(
                    "{} brings enabled campaign art above the 4M pixel budget. Disable a mod.",
                    package.name
                ));
            }
            active_campaign_text_bytes = active_campaign_text_bytes
                .checked_add(package.campaign_text_bytes())
                .ok_or_else(|| {
                    format!(
                        "{} overflows enabled campaign text byte budget. Disable a mod.",
                        package.name
                    )
                })?;
            if active_campaign_text_bytes > campaign::ACTIVE_CAMPAIGN_TEXT_BYTES {
                return Err(format!(
                    "{} brings enabled campaign text above the 2 MiB budget. Disable a mod.",
                    package.name
                ));
            }
        }
        // Require every active campaign package to have a unique explicit owner
        // among all enabled shared-eligible effective IDs.
        for (i, package) in packages.iter().enumerate() {
            if package.campaign.is_none() {
                continue;
            }
            let Some(owner) = package.id() else {
                return Err(format!(
                    "{} campaign requires an explicit mod id.",
                    package.name
                ));
            };
            if let Some((_, other)) = packages.iter().enumerate().find(|(j, p)| {
                *j != i && p.is_shared_eligible() && p.effective_id().eq_ignore_ascii_case(owner)
            }) {
                return Err(format!(
                    "{} and {} share campaign owner id '{owner}'. Give each a unique id.",
                    package.name, other.name
                ));
            }
        }
        Self::check_relations(&packages, disabled)?;
        let options = options::Definitions::compose(&packages)?;
        let resolved = super::linking::resolve(&packages)?;
        let mut rules = RuleFiles::default();
        let mut scripts = Vec::new();
        let mut ordinary_script_sources = Vec::new();
        let mut mission_controllers = BTreeMap::new();
        let mut first_script = std::collections::BTreeMap::new();
        let mut layouts = layout::Budget::default();
        let mut overrides = Vec::new();
        if packages
            .windows(2)
            .any(|pair| pair[0].is_local_cosmetic_only() && pair[1].is_shared_eligible())
        {
            overrides.push(
                "The checker and override notices use list order. Matches load shared mods first. Move client-only cosmetics to the end or use Auto-sort.".into(),
            );
        }
        let mut ai = None;
        let mut art_layers = Vec::new();
        let mut mod_strings: Option<strings::ModStrings> = None;
        let mut composed_audio: Option<mod_audio::ModAudio> = None;
        let mut effects = ModEffects::default();
        let mut effect_count = 0usize;
        let mut contents = Contents::default();
        for (pkg_idx, (package, inputs)) in packages.iter().zip(&resolved).enumerate() {
            contents.include(package.contents());
            if inputs.rules.replaces_base() && !rules.is_empty() {
                overrides.push(format!("{} replaces all earlier rules.", package.name));
            }
            rules.append(&inputs.rules)?;
            // Copies have independent memory and still count toward the
            // budget. Point each duplicate at the first active instance.
            // Campaign `mission: true` controllers stay isolated from the
            // ordinary script list and are bound only when launching a mission.
            for (decl_idx, script) in inputs.programs.scripts.iter().enumerate() {
                if package.programs.mission_script_index == Some(decl_idx) {
                    let owner_id = package
                        .id()
                        .ok_or_else(|| {
                            format!("{} campaign requires an explicit mod id.", package.name)
                        })?
                        .to_owned();
                    mission_controllers.insert(
                        (pkg_idx, decl_idx),
                        CompiledMissionController {
                            owner_id,
                            owner_label: package.name.clone(),
                            program: script.clone(),
                        },
                    );
                    continue;
                }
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
                ordinary_script_sources.push((package.name.clone(), decl_idx + 1));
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
        #[cfg(all(test, not(target_arch = "wasm32")))]
        effects.assign_ids();
        let vfx_layers: Vec<(ProviderId, &mod_vfx::VfxLayer)> = packages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.vfx.as_deref().map(|v| (ProviderId::Package(i), v)))
            .collect();
        let vfx = if vfx_layers.is_empty() {
            None
        } else {
            Some(Arc::new(mod_vfx::ModVfx::merge(&vfx_layers)?))
        };
        let tileset_layers: Vec<(ProviderId, &mod_tileset::TilesetLayer)> = packages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.tilesets.as_deref().map(|t| (ProviderId::Package(i), t)))
            .collect();
        let tilesets = if tileset_layers.is_empty() {
            None
        } else {
            Some(Arc::new(mod_tileset::ModTilesets::merge(&tileset_layers)?))
        };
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
            options,
            title,
            summary: contents.summary(None),
            overrides,
            rules,
            ai,
            ais,
            scripts,
            ordinary_script_sources,
            mission_controllers,
            duplicate_scripts,
            generators,
            maps,
            art,
            strings: mod_strings,
            audio: composed_audio,
            vfx,
            tilesets,
            effect_layers: resolved.into_iter().map(|r| r.effects).collect(),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            effects,
        })
    }
}

/// Updated cumulative presentation state from admitting one local cosmetic candidate.
type LocalCosmeticTrial = (
    archive::Usage,
    u64,
    usize,
    usize,
    u64,
    usize,
    Option<strings::ModStrings>,
    Option<mod_audio::ModAudio>,
);

/// Build ONE deduplicated ordered provider list and incrementally trial-charge
/// optional client-only local cosmetics on top of authoritative `shared` match
/// packages without ever mutating or failing the required shared match.
///
/// In `check_mode`, uses the exact ordered explicit `Selection` (`shared.packages`)
/// directly, omitting ambient local cosmetic candidates.
pub(crate) fn layer_presentation_content(
    shared: Option<&ModSet>,
    local_cosmetics: &[Arc<ModPackage>],
    target: Pack,
    vfx_quality: crate::settings::VfxQuality,
    check_mode: bool,
) -> (PresentationContent, Vec<String>) {
    let mut warnings = Vec::new();
    let mut admitted: Vec<Arc<ModPackage>> = shared.map(|s| s.packages.clone()).unwrap_or_default();
    let layers = shared.map_or(&[][..], |s| s.effect_layers.as_slice());

    if !check_mode && !local_cosmetics.is_empty() {
        let mut trial_zip = archive::Usage::default();
        let mut trial_effect_pixels = 0u64;
        let mut trial_effect_count = 0usize;
        let mut trial_audio_bytes = 0usize;
        let mut trial_campaign_art_pixels = 0u64;
        let mut trial_campaign_text_bytes = 0usize;
        let mut trial_strings: Option<strings::ModStrings> = None;
        let mut trial_audio: Option<mod_audio::ModAudio> = None;
        let mut trial_vfx_layers: Vec<(ProviderId, Arc<mod_vfx::VfxLayer>)> = Vec::new();
        let mut trial_tileset_layers: Vec<(ProviderId, Arc<mod_tileset::TilesetLayer>)> =
            Vec::new();

        for (idx, p) in admitted.iter().enumerate() {
            let _ = trial_zip.add_active(p.usage);
            trial_effect_pixels = trial_effect_pixels.saturating_add(p.unique_effect_pixels());
            trial_effect_count += layers[idx].len();
            trial_audio_bytes = trial_audio_bytes.saturating_add(p.unique_audio_bytes());
            trial_campaign_art_pixels =
                trial_campaign_art_pixels.saturating_add(p.campaign_art_pixels());
            trial_campaign_text_bytes =
                trial_campaign_text_bytes.saturating_add(p.campaign_text_bytes());
            if let Some(s) = &p.strings {
                match &mut trial_strings {
                    Some(existing) => existing.merge_from(s),
                    None => trial_strings = Some(s.clone()),
                }
            }
            if let Some(a) = &p.audio {
                match &mut trial_audio {
                    Some(existing) => existing.merge_from(a),
                    None => trial_audio = Some(a.clone()),
                }
            }
            if let Some(v) = &p.vfx {
                trial_vfx_layers.push((ProviderId::Package(idx), v.clone()));
            }
            if let Some(t) = &p.tilesets {
                trial_tileset_layers.push((ProviderId::Package(idx), t.clone()));
            }
        }

        for candidate in local_cosmetics {
            if !candidate.is_local_cosmetic_only() {
                continue;
            }
            if admitted.iter().any(|p| {
                Arc::ptr_eq(p, candidate)
                    || (p.file == candidate.file && p.archive == candidate.archive)
            }) {
                continue;
            }

            let trial_result: Result<LocalCosmeticTrial, String> = (|| {
                // 1. Package count & aggregate archive usage (MAX_MODS = 8, Limits::ACTIVE).
                if admitted.len() + 1 > MAX_MODS {
                    return Err(format!(
                        "{}: skipped local cosmetic (active mod limit of {MAX_MODS} reached).",
                        candidate.name
                    ));
                }
                let mut next_zip = trial_zip;
                next_zip
                    .add_active(candidate.usage)
                    .map_err(|why| format!("{}: skipped local cosmetic ({why})", candidate.name))?;

                // 2. Target game compatibility.
                if !candidate.target_game().matches(target) {
                    return Err(format!(
                        "{}: skipped local cosmetic (targets {}).",
                        candidate.name,
                        candidate.target_game().label()
                    ));
                }

                // 3. Name & effective-ID uniqueness.
                if admitted
                    .iter()
                    .any(|p| p.name.eq_ignore_ascii_case(&candidate.name))
                {
                    return Err(format!(
                        "{}: skipped local cosmetic (name collides with active mod).",
                        candidate.name
                    ));
                }
                let cand_id = candidate.effective_id();
                if !cand_id.is_empty()
                    && admitted.iter().any(|p| {
                        let pid = p.effective_id();
                        !pid.is_empty()
                            && (candidate.id().is_some() || p.id().is_some())
                            && pid.eq_ignore_ascii_case(cand_id)
                    })
                {
                    return Err(format!(
                        "{}: skipped local cosmetic (id '{cand_id}' collides with active mod).",
                        candidate.name
                    ));
                }

                // 4. Relations: requires in admitted, bidirectional conflicts clear.
                for dep in candidate.requires() {
                    if providers_excluding(&admitted, dep, None).is_empty() {
                        return Err(format!(
                            "{}: skipped local cosmetic (requires '{dep}').",
                            candidate.name
                        ));
                    }
                }
                for conflict in candidate.conflicts() {
                    if let Some(other) = providers_excluding(&admitted, conflict, None)
                        .into_iter()
                        .next()
                    {
                        return Err(format!(
                            "{}: skipped local cosmetic (conflicts with '{}').",
                            candidate.name, admitted[other].name
                        ));
                    }
                }
                for existing in &admitted {
                    for conflict in existing.conflicts() {
                        let matched = candidate
                            .id()
                            .is_some_and(|id| id.eq_ignore_ascii_case(conflict))
                            || (candidate.id().is_none()
                                && !cand_id.is_empty()
                                && cand_id.eq_ignore_ascii_case(conflict));
                        if matched {
                            return Err(format!(
                                "{}: skipped local cosmetic (conflicts with '{}').",
                                candidate.name, existing.name
                            ));
                        }
                    }
                }

                // 5. Legacy effect pixel & count caps.
                let next_effect_pixels = trial_effect_pixels
                    .checked_add(candidate.unique_effect_pixels())
                    .ok_or_else(|| {
                        format!(
                            "{}: skipped local cosmetic (effect pixel budget overflow).",
                            candidate.name
                        )
                    })?;
                if next_effect_pixels > MAX_EFFECT_PIXELS {
                    return Err(format!(
                        "{}: skipped local cosmetic (combined effect sheets exceed 16M pixel budget).",
                        candidate.name
                    ));
                }
                let next_effect_count = trial_effect_count + candidate.effect_count();
                if next_effect_count > MAX_EFFECTS {
                    return Err(format!(
                        "{}: skipped local cosmetic (combined effects exceed {MAX_EFFECTS}).",
                        candidate.name
                    ));
                }

                // 6. Combined audio bytes & entry limits (including campaign WAV cues).
                let next_audio_bytes = trial_audio_bytes
                    .checked_add(candidate.unique_audio_bytes())
                    .ok_or_else(|| {
                        format!(
                            "{}: skipped local cosmetic (audio byte budget overflow).",
                            candidate.name
                        )
                    })?;
                if next_audio_bytes > mod_audio::MAX_AUDIO_BYTES {
                    return Err(format!(
                        "{}: skipped local cosmetic (combined audio exceeds 32 MiB budget).",
                        candidate.name
                    ));
                }
                let next_campaign_art_pixels = trial_campaign_art_pixels
                    .checked_add(candidate.campaign_art_pixels())
                    .ok_or_else(|| {
                        format!(
                            "{}: skipped local cosmetic (campaign art pixel budget overflow).",
                            candidate.name
                        )
                    })?;
                if next_campaign_art_pixels > campaign::ACTIVE_CAMPAIGN_ART_PIXELS {
                    return Err(format!(
                        "{}: skipped local cosmetic (combined campaign art exceeds 4M pixel budget).",
                        candidate.name
                    ));
                }
                let next_campaign_text_bytes = trial_campaign_text_bytes
                    .checked_add(candidate.campaign_text_bytes())
                    .ok_or_else(|| {
                        format!(
                            "{}: skipped local cosmetic (campaign text byte budget overflow).",
                            candidate.name
                        )
                    })?;
                if next_campaign_text_bytes > campaign::ACTIVE_CAMPAIGN_TEXT_BYTES {
                    return Err(format!(
                        "{}: skipped local cosmetic (combined campaign text exceeds 2 MiB budget).",
                        candidate.name
                    ));
                }
                let next_audio = if let Some(a) = &candidate.audio {
                    let mut merged = trial_audio.clone().unwrap_or_default();
                    merged.merge_from(a);
                    merged
                        .check_combined_limits(&candidate.name)
                        .map_err(|why| {
                            format!("{}: skipped local cosmetic ({why})", candidate.name)
                        })?;
                    Some(merged)
                } else {
                    trial_audio.clone()
                };

                // 7. Combined string entries.
                let next_strings = if let Some(s) = &candidate.strings {
                    let mut merged = trial_strings.clone().unwrap_or_default();
                    merged.merge_from(s);
                    if merged.len() > strings::MAX_COMBINED_ENTRIES {
                        return Err(format!(
                            "{}: skipped local cosmetic (combined strings exceed {}).",
                            candidate.name,
                            strings::MAX_COMBINED_ENTRIES
                        ));
                    }
                    Some(merged)
                } else {
                    trial_strings.clone()
                };

                // 8. Combined VFX caps & pixel budget.
                if let Some(v) = &candidate.vfx {
                    let mut refs: Vec<(ProviderId, &mod_vfx::VfxLayer)> = trial_vfx_layers
                        .iter()
                        .map(|(p, l)| (*p, l.as_ref()))
                        .collect();
                    refs.push((ProviderId::Package(admitted.len()), v.as_ref()));
                    mod_vfx::ModVfx::merge(&refs).map_err(|why| {
                        format!("{}: skipped local cosmetic ({why})", candidate.name)
                    })?;
                }

                // 9. Combined tileset caps & pixel budget.
                if let Some(t) = &candidate.tilesets {
                    let mut refs: Vec<(ProviderId, &mod_tileset::TilesetLayer)> =
                        trial_tileset_layers
                            .iter()
                            .map(|(p, l)| (*p, l.as_ref()))
                            .collect();
                    refs.push((ProviderId::Package(admitted.len()), t.as_ref()));
                    mod_tileset::ModTilesets::merge(&refs).map_err(|why| {
                        format!("{}: skipped local cosmetic ({why})", candidate.name)
                    })?;
                }

                Ok((
                    next_zip,
                    next_effect_pixels,
                    next_effect_count,
                    next_audio_bytes,
                    next_campaign_art_pixels,
                    next_campaign_text_bytes,
                    next_strings,
                    next_audio,
                ))
            })();

            match trial_result {
                Ok((
                    next_zip,
                    next_effect_pixels,
                    next_effect_count,
                    next_audio_bytes,
                    next_campaign_art_pixels,
                    next_campaign_text_bytes,
                    next_strings,
                    next_audio,
                )) => {
                    let new_idx = admitted.len();
                    if let Some(v) = &candidate.vfx {
                        trial_vfx_layers.push((ProviderId::Package(new_idx), v.clone()));
                    }
                    if let Some(t) = &candidate.tilesets {
                        trial_tileset_layers.push((ProviderId::Package(new_idx), t.clone()));
                    }
                    trial_zip = next_zip;
                    trial_effect_pixels = next_effect_pixels;
                    trial_effect_count = next_effect_count;
                    trial_audio_bytes = next_audio_bytes;
                    trial_campaign_art_pixels = next_campaign_art_pixels;
                    trial_campaign_text_bytes = next_campaign_text_bytes;
                    trial_strings = next_strings;
                    trial_audio = next_audio;
                    admitted.push(candidate.clone());
                }
                Err(warn) => warnings.push(warn),
            }
        }
    }

    // Build presentation layers ONCE across the finalized `admitted` provider list.
    let mut art_layers = Vec::new();
    let mut legacy_effects = ModEffects::default();
    let mut composed_strings: Option<strings::ModStrings> = None;
    let mut composed_audio: Option<mod_audio::ModAudio> = None;
    let mut vfx_layers: Vec<(ProviderId, &mod_vfx::VfxLayer)> = Vec::new();
    let mut tileset_layers: Vec<(ProviderId, &mod_tileset::TilesetLayer)> = Vec::new();

    for (idx, package) in admitted.iter().enumerate() {
        let provider = ProviderId::Package(idx);
        if let Some(bundle) = &package.art {
            art_layers.push((package.name.clone(), bundle.clone()));
        }
        if let Some(s) = &package.strings {
            match &mut composed_strings {
                Some(existing) => existing.merge_from(s),
                None => composed_strings = Some(s.clone()),
            }
        }
        if let Some(a) = &package.audio {
            match &mut composed_audio {
                Some(existing) => existing.merge_from(a),
                None => composed_audio = Some(a.clone()),
            }
        }
        let bindings = if let Some(layer) = layers.get(idx) {
            layer
        } else {
            // Only extra local cosmetics are admitted after the resolved
            // prefix. These cannot import assets from another package.
            if let Some(sheet) = &package.vehicle_destroyed {
                legacy_effects.vehicle_destroyed = Some(sheet.clone());
            }
            &package.effects
        };
        for (trigger, sheet) in bindings {
            match trigger {
                EffectTrigger::VehicleDestroyed => {
                    legacy_effects.vehicle_destroyed = Some(sheet.clone());
                }
                EffectTrigger::UnitDestroyed(target) => {
                    legacy_effects
                        .destroyed_by_type
                        .insert(target.clone(), sheet.clone());
                }
                EffectTrigger::Anim(target) => {
                    legacy_effects.anims.insert(target.clone(), sheet.clone());
                }
            }
        }
        if let Some(v) = &package.vfx {
            vfx_layers.push((provider, v.as_ref()));
        }
        if let Some(t) = &package.tilesets {
            tileset_layers.push((provider, t.as_ref()));
        }
    }
    legacy_effects.assign_ids();
    let art = ArtLayers::from_layers(art_layers);
    let art_summary = art.provider_summary();
    let vfx = if vfx_layers.is_empty() {
        None
    } else {
        match mod_vfx::ModVfx::merge(&vfx_layers) {
            Ok(v) => Some(Arc::new(v)),
            Err(why) => {
                warnings.push(why);
                None
            }
        }
    };
    let tilesets = if tileset_layers.is_empty() {
        None
    } else {
        match mod_tileset::ModTilesets::merge(&tileset_layers) {
            Ok(t) => Some(Arc::new(t)),
            Err(why) => {
                warnings.push(why);
                None
            }
        }
    };

    (
        PresentationContent {
            art,
            art_summary,
            vfx,
            tilesets,
            selected_biome: None,
            map_label: None,
            decline_ambiguous_biome: false,
            legacy_effects,
            strings: composed_strings.map(Arc::new),
            audio: composed_audio.map(Arc::new),
            vfx_quality,
            check_mode,
        },
        warnings,
    )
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

    #[test]
    fn mission_map_bytes_resolves_owner_zip_even_when_later_mod_shadows_label() {
        use glasnost_convert::map::synth::{MapText, Record, record_bytes};
        use glasnost_map::Footprint;

        let make_map = |preview_byte: u8| {
            let cells = Footprint::new(12, 12, [0, 0, 12, 12]).visiting_order(false);
            let records: Vec<_> = cells
                .iter()
                .map(|p| Record {
                    x: p.x as u16,
                    y: p.y as u16,
                    tile: 0,
                    sub_tile: 0,
                    level: 0,
                    ice: 0,
                })
                .collect();
            MapText {
                ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,12,12\nLocalSize=0,0,12,12\nTheater=TEMPERATE\n\
                    [Waypoints]\n0=9010\n1=12012\n2=14015\n\
                    [Header]\nNumberStartingPoints=3\nStartX=0\nStartY=0\nWidth=24\nHeight=24\n\
                    Waypoint1=13,7\nWaypoint2=13,12\nWaypoint3=13,17\n\
                    [Preview]\nSize=0,0,2,2\n"
                    .into(),
                terrain: Some(record_bytes(&records)),
                preview: Some(vec![preview_byte; 12]),
                ..Default::default()
            }
            .text()
        };

        let owner_map = make_map(111);
        let shadow_map = make_map(222);
        assert_ne!(owner_map, shadow_map);

        let owner_manifest = json!({
            "schema": 1,
            "id": "owner-camp",
            "version": "1.0.0",
            "name": "Owner Camp",
            "maps": [{"name": "Harbor", "file": "harbor.map"}],
            "scripts": [{
                "file": "mission.lua",
                "api_version": 2,
                "hud": true,
                "events": ["start"],
                "mission": true
            }],
            "campaign": {
                "title": "story",
                "default_locale": "en",
                "locales": [{"id": "en", "file": "en.json"}],
                "missions": [{
                    "id": "bay",
                    "mode": "solo",
                    "map": "Harbor",
                    "scenario": "bay.json",
                    "title": "m1_title",
                    "intel": "m1_intel",
                    "objectives": [{"id": "hold", "text": "obj_hold"}]
                }]
            }
        });
        let en = json!({
            "story": "Owner Story",
            "m1_title": "Harbor Dawn",
            "m1_intel": "Hold the harbor.",
            "obj_hold": "Hold Harbor"
        });
        let scenario = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 500},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 300}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let owner_zip = zip(&[
            ("mod.json", owner_manifest.to_string().as_bytes()),
            ("harbor.map", owner_map.as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.to_string().as_bytes()),
            ("bay.json", scenario.to_string().as_bytes()),
        ]);
        let owner_pkg = Arc::new(ModPackage::parse(&owner_zip).unwrap());

        let shadow_manifest = json!({
            "schema": 1,
            "id": "shadow-mod",
            "name": "Shadow Mod",
            "maps": [{"name": "Harbor", "file": "harbor.map"}]
        });
        let shadow_zip = zip(&[
            ("mod.json", shadow_manifest.to_string().as_bytes()),
            ("harbor.map", shadow_map.as_bytes()),
        ]);
        let shadow_pkg = Arc::new(ModPackage::parse(&shadow_zip).unwrap());

        let mut lib = ModLibrary::default();
        lib.add(owner_pkg).unwrap();
        lib.add(shadow_pkg).unwrap();
        let mods = lib.resolve().unwrap().unwrap();

        // Merged maps list is shadowed by the later mod's "Mod Harbor".
        assert_eq!(mods.maps().len(), 1);
        assert_eq!(mods.maps()[0].name(), "Mod Harbor");
        assert_eq!(mods.maps()[0].bytes(), shadow_map.as_bytes());

        // Direct owner lookup still resolves the campaign owner ZIP's original bytes.
        assert_eq!(
            mods.mission_map_bytes("owner-camp", "Harbor"),
            Some(owner_map.as_bytes())
        );
        assert!(mods.mission_map_bytes("shadow-mod", "Harbor").is_none());
        assert!(mods.mission_map_bytes("owner-camp", "Missing").is_none());
    }
}
