//! One local, explicit content selection. Only declared members reach their
//! respective hosts. The install's search path never sees the ZIP.

pub(in crate::game) mod archive;
pub mod campaign;
mod declarations;
mod layout;
mod linking;
use declarations::Declarations;
pub use declarations::Dependency;
pub use layout::LayoutMeta;
use linking::{Entry, Libraries, Programs};
mod library;
mod options;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack_split;
use library::Budget;
pub(crate) use library::layer_presentation_content;
pub use library::{
    ActiveCampaign, LOCAL_MAX_BYTES, LOCAL_MAX_MODS, LaunchPrograms, MAX_PROFILES, ModLibrary,
    ModMap, ModProfile, ModSet, ProfileEntry, RemoteMatch, ResolvedMissionLaunch,
};
#[cfg(not(target_arch = "wasm32"))]
pub use library::{ModInput, load_mod_set};

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use bytes::Bytes;
use glasnost_net::lobby::content::{FileInfo, ModInfo, Scripts};
use glasnost_sim::mod_options::valid_mod_id as valid_slug;
use glasnost_ui::mods::Contents;
use glasnost_ui::setup::ModOption;
use sha2::{Digest, Sha256};

use glasnost_ai::{gameplay, lua::Program};
use glasnost_mapgen::Pack;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{RuleFiles, install::LocalMap, mod_audio, mod_tileset, mod_vfx, strings};
use crate::art;
pub use crate::art::{ArtLayers, Bundle as PackageArt};
use archive::Files;
pub use archive::MAX_BYTES;

/// Identifies which ordered provider supplied a presentation asset or binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ProviderId {
    /// Index into the deduplicated `effective_providers` slice for a match.
    Package(usize),
    /// Loose local `glasnost-art/` directory outside packaged mods.
    #[cfg(test)]
    Loose,
}

/// Presentation-only cosmetic layers resolved for a match session.
///
/// Opaque outside this crate so [`crate::game::client::Job`] stays public
/// without exposing internal presentation types.
#[derive(Clone, Default)]
pub struct PresentationContent {
    pub(crate) art: ArtLayers,
    pub(crate) art_summary: Option<String>,
    pub(crate) vfx: Option<Arc<mod_vfx::ModVfx>>,
    pub(crate) tilesets: Option<Arc<mod_tileset::ModTilesets>>,
    pub(crate) selected_biome: Option<glasnost_mapgen::BiomeSlug>,
    pub(crate) map_label: Option<String>,
    pub(crate) decline_ambiguous_biome: bool,
    pub(crate) legacy_effects: ModEffects,
    pub(crate) strings: Option<Arc<strings::ModStrings>>,
    pub(crate) audio: Option<Arc<mod_audio::ModAudio>>,
    pub(crate) vfx_quality: crate::settings::VfxQuality,
    /// When `true` (`mod_tool check`), omits ambient library packages and loose `glasnost-art/`.
    pub(crate) check_mode: bool,
}

/// Maximum number of entries allowed in each dependency relation list.
pub const MAX_RELATIONS: usize = 8;

/// Maximum total declared mod effect entries across all enabled mods.
pub(super) const MAX_EFFECTS: usize = 32;

/// Trigger hook for a presentation-only mod effect sheet.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EffectTrigger {
    /// Default vehicle destruction effect (same slot as legacy `vehicle_destroyed`).
    VehicleDestroyed,
    /// Per-unit-type or building-type destruction effect (uppercase type ID).
    UnitDestroyed(String),
    /// Named animation / shot animation effect (uppercase anim name).
    Anim(String),
}

/// Resolved presentation-only mod effect sheets layered across enabled mods.
#[derive(Clone, Debug, Default)]
pub(crate) struct ModEffects {
    /// Default vehicle destruction effect (`vehicle_destroyed` or `"on": "destroyed"` without `target`).
    pub(crate) vehicle_destroyed: Option<art::Sheet>,
    /// Per-unit-type destruction effects, keyed by uppercase type ID.
    pub(crate) destroyed_by_type: BTreeMap<String, art::Sheet>,
    /// Named animation / shot animation effects, keyed by uppercase anim name.
    pub(crate) anims: BTreeMap<String, art::Sheet>,
}

impl ModEffects {
    #[allow(dead_code)] // called by mapview::Live::set_mod_effects
    pub(crate) fn is_empty(&self) -> bool {
        self.vehicle_destroyed.is_none()
            && self.destroyed_by_type.is_empty()
            && self.anims.is_empty()
    }

    pub(crate) fn assign_ids(&mut self) {
        let mut next = 0usize;
        if let Some(sheet) = &mut self.vehicle_destroyed {
            sheet.set_id(next);
            next += 1;
        }
        for sheet in self.destroyed_by_type.values_mut() {
            sheet.set_id(next);
            next += 1;
        }
        for sheet in self.anims.values_mut() {
            sheet.set_id(next);
            next += 1;
        }
    }
}

/// Base installation targeted by a mod package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetGame {
    /// Compatible with any supported base installation.
    #[default]
    Any,
    /// Targets the Glasnost Free Pack.
    Free,
    /// Targets an installed copy of Yuri's Revenge.
    Yr,
}

impl TargetGame {
    /// Whether this mod declares no base-game restriction.
    pub fn is_any(&self) -> bool {
        *self == Self::Any
    }

    /// Lowercase manifest value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Free => "free",
            Self::Yr => "yr",
        }
    }

    /// Human-readable target label for UI and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Free => "Free Pack",
            Self::Yr => "Yuri's Revenge",
        }
    }

    /// Whether this target matches the mounted base installation pack.
    pub fn matches(self, pack: Pack) -> bool {
        match self {
            Self::Any => true,
            Self::Free => pack == Pack::Free,
            Self::Yr => pack == Pack::Yuri,
        }
    }
}

/// Optional manifest metadata, compatibility, and dependency declarations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Metadata {
    /// Optional stable lowercase slug for dependency matching.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Optional ASCII version string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Optional author string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Optional short single-line summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Base installation targeted by this mod.
    #[serde(skip_serializing_if = "TargetGame::is_any")]
    pub target_game: TargetGame,
    /// Mod IDs that must be enabled and loaded before this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Required, explicitly identified library packages and their exact pins.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
    /// Mod IDs that cannot be enabled together with this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// Mod IDs that, if also enabled, must load before this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub load_after: Vec<String>,
}

impl Metadata {
    /// Whether no optional metadata, compatibility, or dependency field was declared.
    pub fn is_empty(&self) -> bool {
        self.id.is_none()
            && self.version.is_none()
            && self.author.is_none()
            && self.description.is_none()
            && self.target_game.is_any()
            && self.requires.is_empty()
            && self.dependencies.is_empty()
            && self.conflicts.is_empty()
            && self.load_after.is_empty()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    name: String,
    #[serde(default, deserialize_with = "present")]
    id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    version: Option<String>,
    #[serde(default, deserialize_with = "present")]
    author: Option<String>,
    #[serde(default, deserialize_with = "present")]
    description: Option<String>,
    #[serde(default, deserialize_with = "present")]
    target_game: Option<TargetGame>,
    #[serde(default, deserialize_with = "present")]
    client_only: Option<bool>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    modules: Vec<Box<RawValue>>,
    #[serde(default)]
    dependencies: Vec<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    exports: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    imports: Option<Box<RawValue>>,
    #[serde(default)]
    conflicts: Vec<String>,
    #[serde(default)]
    load_after: Vec<String>,
    #[serde(default)]
    rules: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    ai: Option<String>,
    #[serde(default)]
    ais: Vec<Box<RawValue>>,
    #[serde(default)]
    scripts: Vec<Box<RawValue>>,
    // Bind declarations only after validating the explicit ID or fallback name.
    #[serde(rename = "options", default, deserialize_with = "present")]
    raw_options: Option<Box<RawValue>>,
    #[serde(skip)]
    options: Vec<ModOption>,
    #[serde(default)]
    generators: Vec<Box<RawValue>>,
    #[serde(default)]
    maps: Vec<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    art: Option<String>,
    #[serde(default, deserialize_with = "present")]
    strings: Option<String>,
    #[serde(default, deserialize_with = "present")]
    audio: Option<String>,
    #[serde(default, deserialize_with = "present")]
    vfx: Option<String>,
    #[serde(default, deserialize_with = "present")]
    tilesets: Option<String>,
    #[serde(default, deserialize_with = "present")]
    vehicle_destroyed: Option<Box<RawValue>>,
    #[serde(default)]
    effects: Vec<Box<RawValue>>,
    #[serde(rename = "campaign", default, deserialize_with = "present")]
    raw_campaign: Option<Box<RawValue>>,
    #[serde(skip)]
    campaign: Option<campaign::CampaignDecl>,
    #[serde(skip)]
    parsed_scripts: Vec<Script>,
}

impl Manifest {
    fn has_gameplay(&self) -> bool {
        !self.options.is_empty()
            || !self.modules.is_empty()
            || !self.dependencies.is_empty()
            || self.exports.is_some()
            || self.imports.is_some()
            || self.ai.is_some()
            || !self.rules.is_empty()
            || !self.ais.is_empty()
            || !self.scripts.is_empty()
            || !self.generators.is_empty()
            || !self.maps.is_empty()
            || self.raw_campaign.is_some()
            || self.campaign.is_some()
    }

    fn is_local_cosmetic_only(&self) -> bool {
        !self.has_gameplay()
            && (self.client_only.unwrap_or(false) || self.vfx.is_some() || self.tilesets.is_some())
    }

    fn parse(manifest: &[u8], verified: Option<&ModInfo>) -> Result<(Self, Declarations), String> {
        let mut m: Self = object(manifest).map_err(|why| format!("mod.json: {why}"))?;
        if m.schema != 1 {
            return Err("mod.json: expected schema 1".into());
        }
        label(&m.name, 32).map_err(|why| format!("mod.json: {why}"))?;
        if let Some(id) = &m.id
            && !valid_slug(id)
        {
            return Err(
                "mod.json id: use 1-48 lowercase letters, digits, dots, underscores or hyphens starting with a letter or digit"
                    .into(),
            );
        }
        if let Some(version) = &m.version
            && !valid_version(version)
        {
            return Err(
                "mod.json version: use 1-32 ASCII version characters starting with a letter or digit"
                    .into(),
            );
        }
        if let Some(author) = &m.author
            && !valid_metadata_text(author, 48)
        {
            return Err(
                "mod.json author: use 1-48 printable ASCII characters without leading or trailing spaces"
                    .into(),
            );
        }
        if let Some(description) = &m.description
            && !valid_metadata_text(description, 160)
        {
            return Err(
                "mod.json description: use 1-160 printable ASCII characters without leading or trailing spaces"
                    .into(),
            );
        }
        let fallback = fallback_id(&m.name);
        let self_id = m.id.as_deref().unwrap_or(&fallback);
        validate_relations("requires", &m.requires, self_id)?;
        validate_relations("conflicts", &m.conflicts, self_id)?;
        validate_relations("load_after", &m.load_after, self_id)?;
        for conflict in &m.conflicts {
            if m.requires.iter().any(|r| r == conflict) {
                return Err(format!(
                    "mod.json conflicts: '{conflict}' cannot also be in requires"
                ));
            }
            if m.load_after.iter().any(|l| l == conflict) {
                return Err(format!(
                    "mod.json conflicts: '{conflict}' cannot also be in load_after"
                ));
            }
        }
        if let Some(raw) = m.raw_options.take() {
            m.options = options::parse(&raw, self_id)
                .map_err(|why| format!("{} mod.json options: {why}", m.name))?;
        }
        if (m.client_only.unwrap_or(false) || m.vfx.is_some() || m.tilesets.is_some())
            && m.has_gameplay()
        {
            return Err(
                "mod.json: client_only, vfx and tilesets cannot be combined with gameplay fields (rules, ai, ais, scripts, options, generators, maps, modules, dependencies, imports or exports); place client-only visuals under visuals/ and run 'mod_tool pack --split-cosmetics' or ship a separate client_only: true ZIP"
                    .into(),
            );
        }
        // A validated offer bounds the combined script count. Compare
        // declarations before parsing rules, compiling code or decoding maps.
        if verified.is_some_and(|info| {
            m.is_local_cosmetic_only()
                || m.name != info.name
                || (m.ai.is_some() || !m.ais.is_empty()) != info.scripts.ai
                || m.scripts.len() != usize::from(info.scripts.gameplay)
                || m.generators.is_empty() == info.scripts.generators
        }) {
            return Err("The received mod does not match its description.".into());
        }
        if m.scripts.len() > gameplay::MAX_SCRIPTS {
            return Err(format!(
                "Use at most {} gameplay scripts",
                gameplay::MAX_SCRIPTS
            ));
        }
        let mut parsed_scripts = Vec::with_capacity(m.scripts.len());
        let mut mission_scripts = 0usize;
        for (i, value) in m.scripts.iter().enumerate() {
            let n = i + 1;
            let script: Script = object(value.get().as_bytes())
                .map_err(|why| format!("mod.json script {n}: {why}"))?;
            if script.mission {
                mission_scripts += 1;
                if m.raw_campaign.is_none() {
                    return Err(format!(
                        "mod.json script {n}: 'mission: true' is only allowed in a campaign mod"
                    ));
                }
                if script.api_version != Some(gameplay::API_VERSION)
                    || !script.hud
                    || !script.events.iter().any(|e| e == "start")
                {
                    return Err(format!(
                        "mod.json script {n}: campaign mission controller requires api_version: 2, hud: true and 'start' in events"
                    ));
                }
            }
            parsed_scripts.push(script);
        }
        if let Some(raw_campaign) = m.raw_campaign.take() {
            if m.id.is_none() || m.version.is_none() {
                return Err(
                    "mod.json campaign: declare explicit 'id' and 'version' on campaign mods"
                        .into(),
                );
            }
            if mission_scripts != 1 {
                return Err(
                    "mod.json campaign: declare exactly one script with 'mission: true'".into(),
                );
            }
            let raw_map_names: Vec<String> = parse_named_entries_borrowed(&m.maps, "map", 0)?
                .into_iter()
                .map(|entry| entry.name)
                .collect();
            m.campaign = Some(campaign::parse_decl(&raw_campaign, &raw_map_names)?);
        }
        m.parsed_scripts = parsed_scripts;
        let decl = Declarations::parse(&m)?;
        // Each distinct imported template requires a separate retained
        // provider file in addition to this ZIP's local and exported rules.
        let max_rules = glasnost_convert::user_rules::MAX_FILES;
        if m.rules.len() + decl.export_rules.len() + decl.import_rules.len() > max_rules {
            return Err(format!("Use at most {max_rules} rules files"));
        }
        if m.effects.len() + decl.import_assets.len() + usize::from(m.vehicle_destroyed.is_some())
            > MAX_EFFECTS
        {
            return Err(format!("Use at most {MAX_EFFECTS} mod effects"));
        }
        if m.rules.is_empty()
            && m.ai.is_none()
            && m.ais.is_empty()
            && m.scripts.is_empty()
            && m.options.is_empty()
            && m.generators.is_empty()
            && m.maps.is_empty()
            && m.art.is_none()
            && m.strings.is_none()
            && m.audio.is_none()
            && m.vfx.is_none()
            && m.tilesets.is_none()
            && m.vehicle_destroyed.is_none()
            && m.effects.is_empty()
            && m.exports.is_none()
            && m.campaign.is_none()
            && decl.import_rules.is_empty()
            && decl.import_assets.is_empty()
        {
            return Err(
                "mod.json: declare rules, ai, ais, scripts, options, generators, maps, campaign, art, strings, audio, vfx, tilesets, vehicle_destroyed or effects"
                    .into(),
            );
        }
        Ok((m, decl))
    }
}

fn effect_grid(raw: &RawValue) -> Result<art::EffectGrid, String> {
    object(raw.get().as_bytes()).map_err(|why| format!("mod.json vehicle_destroyed: {why}"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModEffectSpec {
    on: String,
    #[serde(default, deserialize_with = "present")]
    target: Option<String>,
    file: String,
    columns: u32,
    rows: u32,
    #[serde(default)]
    offset: [i32; 2],
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
}

fn valid_effect_target(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

fn parse_effect_specs(
    raw: &[Box<RawValue>],
    has_vehicle_destroyed: bool,
) -> Result<Vec<(EffectTrigger, art::EffectGrid)>, String> {
    let mut parsed = Vec::with_capacity(raw.len());
    let mut seen = std::collections::BTreeSet::new();
    if has_vehicle_destroyed {
        seen.insert(EffectTrigger::VehicleDestroyed);
    }
    for (i, value) in raw.iter().enumerate() {
        let n = i + 1;
        let spec: ModEffectSpec =
            object(value.get().as_bytes()).map_err(|why| format!("mod.json effects {n}: {why}"))?;
        let trigger = match spec.on.as_str() {
            "destroyed" => match spec.target {
                None => EffectTrigger::VehicleDestroyed,
                Some(target) => {
                    if !valid_effect_target(&target) {
                        return Err(format!("mod.json effects {n}: invalid effect target"));
                    }
                    EffectTrigger::UnitDestroyed(target.to_ascii_uppercase())
                }
            },
            "anim" => {
                let Some(target) = spec.target else {
                    return Err(format!(
                        "mod.json effects {n}: 'anim' effect requires a target"
                    ));
                };
                if !valid_effect_target(&target) {
                    return Err(format!("mod.json effects {n}: invalid effect target"));
                }
                EffectTrigger::Anim(target.to_ascii_uppercase())
            }
            _ => {
                return Err(format!(
                    "mod.json effects {n}: 'on' must be 'destroyed' or 'anim'"
                ));
            }
        };
        if !seen.insert(trigger.clone()) {
            return Err(format!("mod.json effects {n}: duplicate effect trigger"));
        }
        let grid = art::EffectGrid::new(
            spec.file,
            spec.columns,
            spec.rows,
            spec.offset,
            spec.scale.unwrap_or(1),
        );
        parsed.push((trigger, grid));
    }
    Ok(parsed)
}

// Optional fields can be omitted. An explicit null is never valid.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    file: String,
    #[serde(default, deserialize_with = "present")]
    api_version: Option<i32>,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    every: Option<u32>,
    #[serde(default)]
    units: bool,
    #[serde(default)]
    buildings: bool,
    #[serde(default)]
    houses: bool,
    #[serde(default)]
    override_victory: bool,
    #[serde(default)]
    hud: bool,
    #[serde(default)]
    mission: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    file: String,
}

pub(super) struct NamedAi {
    pub name: String,
    pub program: Program,
}

pub(super) struct Design {
    pub name: String,
    pub source: String,
    pub linked: Option<glasnost_lua::Linked>,
}

/// The match loader receives just the shared rules and renderer inputs.
pub(crate) struct Content<'a> {
    pub rules: &'a RuleFiles,
    pub art: &'a [(String, Arc<PackageArt>)],
    /// A separately opened file need not use the installed menu's rules.
    pub bind_base_sounds: bool,
    /// Optional resolved presentation-only cosmetic layers for this match.
    pub presentation: Option<&'a PresentationContent>,
}

/// A checked, immutable snapshot. No VM, handles or host file names.
pub struct ModPackage {
    /// Original validated bytes, never reopened by path when sharing.
    pub(super) archive: Bytes,
    file: FileInfo,
    usage: archive::Usage,
    layouts: layout::Budget,
    name: String,
    fallback_id: String,
    metadata: Metadata,
    options: Vec<ModOption>,
    client_only: bool,
    has_gameplay: bool,
    pub(super) rules: RuleFiles,
    libraries: Libraries,
    programs: Programs,
    pub(super) maps: Vec<Arc<LocalMap>>,
    pub(super) map_raw_names: Vec<String>,
    pub(super) map_metas: Vec<layout::LayoutMeta>,
    pub(super) campaign: Option<campaign::CampaignManifest>,
    pub(super) art: Option<Arc<art::Bundle>>,
    pub(super) strings: Option<strings::ModStrings>,
    pub(super) audio: Option<mod_audio::ModAudio>,
    pub(super) vfx: Option<Arc<mod_vfx::VfxLayer>>,
    pub(super) tilesets: Option<Arc<mod_tileset::TilesetLayer>>,
    pub(super) vehicle_destroyed: Option<art::Sheet>,
    pub(super) effects: Vec<(EffectTrigger, art::Sheet)>,
}

impl std::fmt::Debug for ModPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModPackage")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn label(name: &str, max: usize) -> Result<(), String> {
    if !glasnost_net::lobby::content::valid_label(name, max) {
        return Err(format!(
            "Use a name of 1-{max} letters, digits, spaces or simple punctuation"
        ));
    }
    Ok(())
}

pub(crate) fn valid_version(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

fn valid_metadata_text(s: &str, max: usize) -> bool {
    let bytes = s.as_bytes();
    (1..=max).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

pub(super) fn fallback_id(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            out.push(b.to_ascii_lowercase() as char);
            dash = false;
        } else {
            dash = true;
        }
    }
    out
}

fn validate_relations(field: &str, items: &[String], self_id: &str) -> Result<(), String> {
    if items.len() > MAX_RELATIONS {
        return Err(format!(
            "mod.json {field}: use at most {MAX_RELATIONS} entries"
        ));
    }
    for (i, item) in items.iter().enumerate() {
        if !valid_slug(item) {
            return Err(format!("mod.json {field}: invalid mod id"));
        }
        if !self_id.is_empty() && item == self_id {
            return Err(format!("mod.json {field}: a mod cannot reference itself"));
        }
        if items[..i].iter().any(|prev| prev == item) {
            return Err(format!("mod.json {field}: duplicate mod id '{item}'"));
        }
    }
    Ok(())
}

// A derived struct also accepts a positional JSON array. Require an object
// at both levels, retaining duplicate-field detection and source order.
fn object<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, String> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    serde_json::from_slice(bytes).map_err(|e| {
        // Avoid printing arbitrary values or paths supplied in the JSON.
        let detail = e.to_string();
        let reason = if detail.starts_with("duplicate field") {
            "duplicate field"
        } else if detail.starts_with("missing field") {
            "missing required field"
        } else if detail.starts_with("unknown field") {
            "unknown field"
        } else if e.is_data() {
            "wrong field type"
        } else {
            "invalid JSON"
        };
        format!("line {}, column {}: {reason}", e.line(), e.column())
    })
}

const MAX_NAMED: usize = 16;
const _: () = assert!(MAX_NAMED == glasnost_ai::scripts::MAX_MOD_AIS);

fn parse_named_entries(
    raw: Vec<Box<RawValue>>,
    role: &str,
    prior: usize,
) -> Result<Vec<Named>, String> {
    parse_named_entries_borrowed(&raw, role, prior)
}

fn parse_named_entries_borrowed(
    raw: &[Box<RawValue>],
    role: &str,
    prior: usize,
) -> Result<Vec<Named>, String> {
    if raw.len() + prior > MAX_NAMED {
        return Err(format!("Use at most 16 {role}s"));
    }
    let mut entries: Vec<Named> = Vec::new();
    for (i, value) in raw.iter().enumerate() {
        let entry: Named = object(value.get().as_bytes())
            .map_err(|why| format!("mod.json {role} {}: {why}", i + 1))?;
        label(&entry.name, 24).map_err(|why| format!("{role} {}: {why}", i + 1))?;
        if entries
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&entry.name))
        {
            return Err(format!("Duplicate {role} name: {}", entry.name));
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn text(files: &mut Files, path: &str, extension: &str) -> Result<String, String> {
    String::from_utf8(files.take(path, extension)?).map_err(|_| format!("Expected UTF-8: {path}"))
}

/// Keep the menu diagnostic short and single-line even for parser errors.
pub(super) fn diagnostic(message: &str) -> String {
    const LIMIT: usize = 200;

    // A package layer already identifies the rules. Leave room for its
    // filename and line number on the first line of a compact menu.
    let message = message
        .strip_prefix("the rules did not resolve: ")
        .filter(|s| s.starts_with("Rules ") || s.contains(" - Rules "))
        .unwrap_or(message);

    // An ID can occur on either side of the final separator. Preserve
    // both ends of each part so a long name cannot push a trailing
    // explanation ("is already registered") out of the message.
    fn append(out: &mut String, text: &str, budget: usize, tail: usize) {
        if text.len() <= budget {
            out.push_str(text);
        } else {
            out.push_str(&text[..text.floor_char_boundary(budget - tail - 3)]);
            out.push_str("...");
            out.push_str(&text[text.ceil_char_boundary(text.len() - tail)..]);
        }
    }

    let mut result = String::new();
    let mut body = message;
    if message.len() > LIMIT
        && let Some((location, reason)) = message.rsplit_once(": ")
    {
        // Prefer the start of the location with the file, line and column.
        append(&mut result, location, LIMIT / 2 - 2, 20);
        result.push_str(": ");
        body = reason;
    }
    let remaining = LIMIT - result.len();
    append(&mut result, body, remaining, remaining / 2);
    result.retain(|c| !c.is_control());
    result
}

/// Host previews use the same layout checks as downloaded maps. This
/// also returns the picker facts so successful previews need only one parse.
pub(super) fn check_layout(bytes: &[u8]) -> Result<(super::install::MapInfo, u32), String> {
    layout::Budget::default().check(bytes)
}

/// Only the bounded layout grammar is allowed for shared generator results.
pub(super) fn shared_layout(bytes: Vec<u8>) -> Result<LocalMap, String> {
    let mut map = layout::Budget::default().map("Generated", bytes)?;
    map.entry.label = "Generated map".into();
    Ok(map)
}

/// Browser test milestones for the first ZIP of a room transfer.
#[cfg(target_arch = "wasm32")]
pub(super) enum Expansion {
    Yielded,
    Cancelled,
    Complete,
}

/// A room or manager can close while a loader is expanding an archive.
/// Limit uninterrupted browser work even for one large compressed member.
#[derive(Default)]
pub(super) struct Work {
    lifetime: Option<Weak<()>>,
    processed: usize,
    #[cfg(target_arch = "wasm32")]
    pub(super) on_expand: Option<Box<dyn Fn(Expansion)>>,
}

impl Work {
    pub(super) fn until_cancelled(lifetime: Weak<()>) -> Self {
        Self {
            lifetime: Some(lifetime),
            ..Self::default()
        }
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self
            .lifetime
            .as_ref()
            .is_some_and(|t| t.upgrade().is_none())
        {
            return Err("Mod import cancelled.".into());
        }
        Ok(())
    }

    /// Match attachments and loose ZIPs use the same chunked checksum
    /// and cancellation budget. Large embedded archives must not block
    /// the browser while it is showing the file dialog.
    pub(super) async fn file_info(&mut self, bytes: &[u8]) -> Result<FileInfo, String> {
        let mut hash = Sha256::new();
        for chunk in bytes.chunks(512 * 1024) {
            hash.update(chunk);
            self.checkpoint(chunk.len()).await?;
        }
        Ok(FileInfo {
            len: bytes.len() as u32,
            digest: hash.finalize().into(),
        })
    }

    /// Return whether this call reached a yield point.
    pub(in crate::game) async fn checkpoint(&mut self, bytes: usize) -> Result<bool, String> {
        self.processed += bytes;
        if self.processed >= 2 * 1024 * 1024 {
            self.pause().await?;
            return Ok(true);
        }
        self.check()?;
        Ok(false)
    }

    pub(super) async fn pause(&mut self) -> Result<(), String> {
        self.processed = 0;
        #[cfg(target_arch = "wasm32")]
        if let Some(window) = web_sys::window() {
            // A timer also runs in a background tab.
            let turn = js_sys::Promise::new(&mut |resolve, reject| {
                if let Err(e) =
                    window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 0)
                {
                    let _ = reject.call1(&wasm_bindgen::JsValue::UNDEFINED, &e);
                }
            });
            let _ = wasm_bindgen_futures::JsFuture::from(turn).await;
        }
        self.check()
    }
}

impl ModPackage {
    /// Display name from the validated manifest.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Lowercase 64-character hex SHA-256 of the validated ZIP archive bytes.
    pub fn sha256_hex(&self) -> String {
        glasnost_net::sim::hex(&self.file.digest)
    }

    /// Raw 32-byte SHA-256 digest of the validated ZIP archive bytes.
    pub fn zip_sha256(&self) -> [u8; 32] {
        self.file.digest
    }

    /// Validated campaign manifest owned by this package, if any.
    pub fn campaign(&self) -> Option<&campaign::CampaignManifest> {
        self.campaign.as_ref()
    }

    /// Zero-based declaration index of this package's `mission: true` script, if any.
    pub fn mission_script_index(&self) -> Option<usize> {
        self.programs.mission_script_index
    }

    /// Raw manifest `maps[].name` entries in declaration order (parallel to packaged maps).
    pub fn map_raw_names(&self) -> &[String] {
        &self.map_raw_names
    }

    /// Checked [`LayoutMeta`] entries in declaration order (parallel to packaged maps).
    pub fn map_metas(&self) -> &[layout::LayoutMeta] {
        &self.map_metas
    }

    /// Direct same-ZIP lookup for a mission map by its exact manifest `maps[].name`.
    pub(in crate::game) fn find_mission_map(
        &self,
        raw_name: &str,
    ) -> Option<(usize, &Arc<LocalMap>, &layout::LayoutMeta)> {
        let idx = self.map_raw_names.iter().position(|n| n == raw_name)?;
        Some((idx, self.maps.get(idx)?, self.map_metas.get(idx)?))
    }

    /// Explicit stable slug from the validated manifest, if declared.
    pub fn id(&self) -> Option<&str> {
        self.metadata.id.as_deref()
    }

    /// Explicit `id` if present, otherwise the normalized fallback slug derived from `name`.
    pub fn effective_id(&self) -> &str {
        self.metadata.id.as_deref().unwrap_or(&self.fallback_id)
    }

    /// Optional version string from the validated manifest.
    pub fn version(&self) -> Option<&str> {
        self.metadata.version.as_deref()
    }

    /// Optional author string from the validated manifest.
    pub fn author(&self) -> Option<&str> {
        self.metadata.author.as_deref()
    }

    /// Optional short single-line summary from the validated manifest.
    pub fn description(&self) -> Option<&str> {
        self.metadata.description.as_deref()
    }

    /// Target base installation declared by the manifest (defaults to [`TargetGame::Any`]).
    pub fn target_game(&self) -> TargetGame {
        self.metadata.target_game
    }

    /// Declared required mod IDs.
    pub fn requires(&self) -> &[String] {
        &self.metadata.requires
    }

    /// Declared conflicting mod IDs.
    pub fn conflicts(&self) -> &[String] {
        &self.metadata.conflicts
    }

    /// Declared load-order dependencies.
    pub fn load_after(&self) -> &[String] {
        &self.metadata.load_after
    }

    /// Optional metadata, compatibility, and dependency declarations.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Validated match options in this manifest's declaration order.
    pub fn options(&self) -> &[ModOption] {
        &self.options
    }

    /// Includes shared library declarations even without a direct entry point.
    pub fn has_gameplay(&self) -> bool {
        self.has_gameplay
    }

    /// Whether this package is strictly a local client-only cosmetic package
    /// (`!has_gameplay && (client_only || vfx || tilesets)`).
    ///
    /// Client-only cosmetic packages never enter multiplayer offers, shared
    /// room transfers, or replay/save dependency slots.
    pub fn is_local_cosmetic_only(&self) -> bool {
        !self.has_gameplay() && (self.client_only || self.vfx.is_some() || self.tilesets.is_some())
    }

    /// Complement of [`Self::is_local_cosmetic_only`]: whether this package is
    /// eligible to participate in shared multiplayer offers and replay/save dependencies.
    pub fn is_shared_eligible(&self) -> bool {
        !self.is_local_cosmetic_only()
    }

    /// Total decoded pixels retained across unique VFX textures in this package.
    pub(super) fn unique_vfx_pixels(&self) -> u64 {
        self.vfx.as_ref().map_or(0, |layer| layer.unique_pixels())
    }

    /// Total decoded pixels retained across unique tileset textures in this package.
    pub(super) fn unique_tileset_pixels(&self) -> u64 {
        self.tilesets
            .as_ref()
            .map_or(0, |layer| layer.unique_pixels())
    }

    /// Legacy sprite-sheet effects. VFX manifests have their own capability.
    pub(in crate::game) fn effect_count(&self) -> usize {
        self.effects.len()
            + self.libraries.asset_imports.len()
            + usize::from(self.vehicle_destroyed.is_some())
    }

    pub(super) fn effect_sheets(&self) -> impl Iterator<Item = &art::Sheet> {
        self.vehicle_destroyed
            .iter()
            .chain(self.effects.iter().map(|(_, s)| s))
    }

    /// Total decoded pixels retained across unique effect sheet images in this package.
    pub(super) fn unique_effect_pixels(&self) -> u64 {
        let mut seen = std::collections::BTreeSet::new();
        let mut total = 0u64;
        for sheet in self.effect_sheets().chain(self.libraries.assets.values()) {
            if seen.insert(sheet.image_ptr()) {
                total = total.saturating_add(sheet.image_pixels());
            }
        }
        total
    }

    /// Total raw bytes retained across unique audio files in this package
    /// (ordinary `audio.json` overrides plus campaign WAV cues).
    pub(super) fn unique_audio_bytes(&self) -> usize {
        let mod_audio_bytes = self
            .audio
            .as_ref()
            .map_or(0, mod_audio::ModAudio::unique_bytes);
        let campaign_bytes = self
            .campaign
            .as_ref()
            .map_or(0, campaign::CampaignManifest::unique_audio_bytes);
        mod_audio_bytes.saturating_add(campaign_bytes)
    }

    /// Total decoded pixels retained across campaign briefing/result art PNGs.
    pub(super) fn campaign_art_pixels(&self) -> u64 {
        self.campaign
            .as_ref()
            .map_or(0, campaign::CampaignManifest::art_pixels)
    }

    /// Total campaign JSON text bytes (locales + scenarios) in this package.
    pub(super) fn campaign_text_bytes(&self) -> usize {
        self.campaign
            .as_ref()
            .map_or(0, campaign::CampaignManifest::text_bytes)
    }

    pub(super) fn contents(&self) -> Contents {
        let campaign_scripts = usize::from(self.mission_script_index().is_some());
        let gameplay = self.script_count();
        let ordinary_scripts = gameplay.saturating_sub(campaign_scripts);
        let (campaign_missions, campaign_solo, campaign_coop) =
            self.campaign.as_ref().map_or((0, 0, 0), |c| {
                let solo = c
                    .missions
                    .iter()
                    .filter(|m| m.mode == campaign::CampaignMode::Solo)
                    .count();
                let coop = c
                    .missions
                    .iter()
                    .filter(|m| m.mode == campaign::CampaignMode::Coop)
                    .count();
                (c.missions.len(), solo, coop)
            });
        Contents {
            rules: !self.rules.is_empty() || !self.libraries.rule_imports.is_empty(),
            gameplay,
            ordinary_scripts,
            campaign_scripts,
            campaign_missions,
            campaign_solo,
            campaign_coop,
            options: !self.options.is_empty(),
            ai: self.programs.has_ai(),
            maps: !self.maps.is_empty(),
            generators: self.generator_count() != 0,
            art: self.art.is_some()
                || self.effect_count() != 0
                || self.vfx.is_some()
                || self.tilesets.is_some(),
            animated_models: self.art.as_ref().is_some_and(|art| art.has_animations()),
            vfx: self.vfx.is_some(),
            tilesets: self.tilesets.is_some(),
            strings: self.strings.is_some(),
            audio: self.audio.is_some(),
        }
    }

    pub(super) fn info(&self) -> ModInfo {
        ModInfo {
            name: self.name.clone(),
            zip: self.file,
            scripts: Scripts {
                ai: self.programs.has_ai(),
                gameplay: self.script_count() as u8,
                generators: self.generator_count() != 0,
            },
        }
    }

    /// Read one standalone ZIP for the authoring tools.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        Self::standalone(Self::read_file(path, MAX_BYTES, MAX_BYTES)?)
    }

    pub(super) fn check_file_size(len: u64, limit: usize, cap_bytes: usize) -> Result<(), String> {
        if len > MAX_BYTES as u64 {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        if len > limit as u64 {
            let mib = cap_bytes / (1024 * 1024);
            return Err(format!(
                "Use at most {mib} MiB of ZIPs. Remove an unused mod."
            ));
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read_file(
        path: &std::path::Path,
        limit: usize,
        cap_bytes: usize,
    ) -> Result<Bytes, String> {
        use std::{fs, io::Read};

        let io = |_| "Cannot read the selected mod ZIP";
        let info = fs::metadata(path).map_err(io)?;
        if !info.is_file() {
            return Err("Choose a regular ZIP file".into());
        }
        Self::check_file_size(info.len(), limit, cap_bytes)?;
        let mut bytes = Vec::with_capacity(info.len() as usize);
        fs::File::open(path)
            .map_err(io)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        Self::check_file_size(bytes.len() as u64, limit, cap_bytes)?;
        Ok(bytes.into())
    }

    /// Validate a borrowed ZIP and compile scripts without running them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        Self::standalone(Bytes::copy_from_slice(bytes))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn standalone(bytes: Bytes) -> Result<Self, String> {
        pollster::block_on(Box::pin(Self::parse_buffer(
            bytes,
            &Budget::default(),
            None,
            None,
            &mut Work::default(),
        )))
    }

    /// Local inputs are hashed once here. A room has already checked each
    /// digest incrementally as the transfer arrived, and hydration passes
    /// a verified `prehashed` digest so each archive is hashed only once.
    async fn parse_buffer(
        bytes: Bytes,
        prior: &Budget,
        verified: Option<&ModInfo>,
        prehashed: Option<FileInfo>,
        work: &mut Work,
    ) -> Result<Self, String> {
        work.check()?;
        if bytes.len() > MAX_BYTES {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        if bytes.len() > prior.remaining() {
            return Err(format!(
                "Use at most {} MiB of ZIPs. Remove an unused mod.",
                prior.limit_mib()
            ));
        }
        let file = if let Some(info) = verified {
            info.zip
        } else if let Some(info) = prehashed {
            info
        } else {
            work.file_info(&bytes).await?
        };
        let (files, usage) = Box::pin(Files::read(&bytes, prior.zip, prior.archive_limits, work))
            .await
            .map_err(|e| diagnostic(&e))?;
        Box::pin(Self::load(files, bytes, file, usage, prior, verified, work))
            .await
            .map_err(|e| diagnostic(&e))
    }

    async fn load(
        mut files: Files,
        bytes: Bytes,
        file: FileInfo,
        usage: archive::Usage,
        prior: &Budget,
        verified: Option<&ModInfo>,
        work: &mut Work,
    ) -> Result<Self, String> {
        let manifest = files
            .take("mod.json", ".json")
            .map_err(|_| "Put mod.json at the root of the ZIP")?;
        let (m, mut decl) = Manifest::parse(&manifest, verified)?;
        let mut libraries = Libraries::default();
        libraries.owner = m.id.clone();
        let is_local_cosmetic_only = m.is_local_cosmetic_only();
        let client_only = m.client_only.unwrap_or(false);
        let has_gameplay = m.has_gameplay();
        if verified.is_some() && is_local_cosmetic_only {
            return Err("The received mod does not match its description.".into());
        }
        let mut rules = RuleFiles::default();
        for (i, path) in m.rules.iter().enumerate() {
            let file = path
                .rsplit('/')
                .next()
                .filter(|s| crate::art::valid_name(s))
                .unwrap_or("(invalid name)");
            let layer = format!("{} - Rules {} {file:.48}", m.name, i + 1);
            let source = files
                .take_rule(path)
                .map_err(|why| format!("{layer}: {why}"))?;
            work.checkpoint(source.len()).await?;
            rules.push_after(&prior.rules, &layer, source)?;
        }
        libraries
            .load(&mut decl, &mut files, &rules, prior, work)
            .await?;
        let mut programs = Programs::default();
        if let Some(path) = m.ai {
            programs
                .read(Entry::Ai, &path, &mut files, &libraries, work)
                .await?;
        }
        for Named { name, file } in parse_named_entries(m.ais, "ai", prior.ais)? {
            programs
                .read(Entry::Named(name), &file, &mut files, &libraries, work)
                .await?;
        }
        for script in m.parsed_scripts {
            let file = script.file.clone();
            programs
                .read(Entry::Gameplay(script), &file, &mut files, &libraries, work)
                .await?;
        }
        for Named { name, file } in parse_named_entries(m.generators, "generator", prior.designs)? {
            programs
                .read(Entry::Generator(name), &file, &mut files, &libraries, work)
                .await?;
        }
        programs.link_local(&libraries, prior, work).await?;
        let mut maps = Vec::new();
        let mut map_raw_names = Vec::new();
        let mut map_metas = Vec::new();
        let mut budget = prior.layouts;
        for Named { name, file } in parse_named_entries(m.maps, "map", prior.maps)? {
            let bytes = files
                .take(&file, ".map")
                .map_err(|why| format!("{name}: {why}"))?;
            work.checkpoint(bytes.len().max(256 * 1024)).await?;
            let (map, meta) = budget
                .map_with_meta(&name, bytes)
                .map_err(|why| format!("{name}: {why}"))?;
            maps.push(Arc::new(map));
            map_raw_names.push(name);
            map_metas.push(meta);
        }
        let mut decoded_effects: BTreeMap<String, (usize, Arc<image::RgbaImage>)> = BTreeMap::new();
        let mut pkg_effect_pixels = libraries
            .assets
            .values()
            .map(art::Sheet::image_pixels)
            .sum::<u64>();
        let mut effect_pixels = prior.effect_pixels + pkg_effect_pixels;
        let vehicle_destroyed = if let Some(raw) = m.vehicle_destroyed {
            let grid = effect_grid(&raw)?;
            let key = archive::key(&grid.file)?;
            let data = files.take(&grid.file, ".png")?;
            work.checkpoint(data.len()).await?;
            let remaining = library::MAX_EFFECT_PIXELS
                .saturating_sub(pkg_effect_pixels)
                .min(prior.effect_pixel_limit.saturating_sub(effect_pixels));
            let sheet = grid
                .decode_within(&data, remaining)
                .map_err(|why| format!("vehicle_destroyed: {why}"))?;
            pkg_effect_pixels = pkg_effect_pixels.saturating_add(sheet.image_pixels());
            effect_pixels = effect_pixels.saturating_add(sheet.image_pixels());
            decoded_effects.insert(key, (data.len(), sheet.image().clone()));
            Some(sheet)
        } else {
            None
        };
        let mut effects = Vec::new();
        for (i, (trigger, grid)) in parse_effect_specs(&m.effects, vehicle_destroyed.is_some())?
            .into_iter()
            .enumerate()
        {
            let key = archive::key(&grid.file)?;
            let sheet = if let Some((byte_len, image)) = decoded_effects.get(&key) {
                grid.with_decoded(image.clone(), *byte_len)
                    .map_err(|why| format!("effects {}: {why}", i + 1))?
            } else {
                let data = files.take(&grid.file, ".png")?;
                work.checkpoint(data.len()).await?;
                let remaining = library::MAX_EFFECT_PIXELS
                    .saturating_sub(pkg_effect_pixels)
                    .min(prior.effect_pixel_limit.saturating_sub(effect_pixels));
                let sheet = grid
                    .decode_within(&data, remaining)
                    .map_err(|why| format!("effects {}: {why}", i + 1))?;
                pkg_effect_pixels = pkg_effect_pixels.saturating_add(sheet.image_pixels());
                effect_pixels = effect_pixels.saturating_add(sheet.image_pixels());
                decoded_effects.insert(key, (data.len(), sheet.image().clone()));
                sheet
            };
            effects.push((trigger, sheet));
        }
        for (_, trigger) in &libraries.asset_imports {
            if (vehicle_destroyed.is_some() && *trigger == EffectTrigger::VehicleDestroyed)
                || effects.iter().any(|(local, _)| local == trigger)
            {
                return Err("mod.json imports: duplicate effect trigger".into());
            }
        }
        let mod_strings = if let Some(path) = m.strings {
            let data = files
                .take(&path, ".json")
                .map_err(|why| format!("Strings: {why}"))?;
            work.checkpoint(data.len()).await?;
            Some(strings::ModStrings::parse(&data).map_err(|why| format!("Strings: {why}"))?)
        } else {
            None
        };
        let audio = if let Some(path) = m.audio {
            let data = files
                .take(&path, ".json")
                .map_err(|why| format!("Audio: {why}"))?;
            work.checkpoint(data.len()).await?;
            Some(
                Box::pin(mod_audio::load_from_archive(
                    &data,
                    &mut files,
                    prior.audio_bytes,
                    prior.audio_byte_limit,
                    work,
                ))
                .await
                .map_err(|why| format!("Audio: {why}"))?,
            )
        } else {
            None
        };
        let vfx = if let Some(path) = m.vfx {
            let data = files
                .take(&path, ".json")
                .map_err(|why| format!("VFX: {why}"))?;
            work.checkpoint(data.len()).await?;
            Some(Arc::new(
                Box::pin(mod_vfx::load_from_archive(
                    &data,
                    &mut files,
                    prior.vfx_pixels,
                    prior.vfx_pixel_limit,
                    work,
                ))
                .await
                .map_err(|why| format!("VFX: {why}"))?,
            ))
        } else {
            None
        };
        let tilesets = if let Some(path) = m.tilesets {
            let data = files
                .take(&path, ".json")
                .map_err(|why| format!("Tilesets: {why}"))?;
            work.checkpoint(data.len()).await?;
            Some(Arc::new(
                Box::pin(mod_tileset::load_from_archive(
                    &data,
                    &mut files,
                    prior.tileset_pixels,
                    prior.tileset_pixel_limit,
                    work,
                ))
                .await
                .map_err(|why| format!("Tilesets: {why}"))?,
            ))
        } else {
            None
        };
        let campaign = if let Some(campaign_decl) = m.campaign {
            let owner_id =
                m.id.clone()
                    .ok_or_else(|| "mod.json campaign: missing explicit id".to_owned())?;
            let owner_version = m
                .version
                .clone()
                .ok_or_else(|| "mod.json campaign: missing explicit version".to_owned())?;
            let pkg_prior_audio_bytes = audio.as_ref().map_or(0, mod_audio::ModAudio::unique_bytes);
            let prior_audio_bytes = prior
                .audio_bytes
                .checked_add(pkg_prior_audio_bytes)
                .ok_or_else(|| "combined mod audio byte overflow".to_owned())?;
            let limits = campaign::LoadLimits {
                prior_art_pixels: prior.campaign_art_pixels,
                art_pixel_limit: prior.campaign_art_pixel_limit,
                prior_text_bytes: prior.campaign_text_bytes,
                text_byte_limit: prior.campaign_text_byte_limit,
                pkg_prior_audio_bytes,
                prior_audio_bytes,
                audio_byte_limit: prior.audio_byte_limit,
            };
            Some(
                Box::pin(campaign::load_from_archive(
                    campaign_decl,
                    owner_id,
                    owner_version,
                    file.digest,
                    &mut files,
                    &map_metas,
                    limits,
                    work,
                ))
                .await?,
            )
        } else {
            None
        };
        let art = if let Some(path) = m.art {
            if !path.eq_ignore_ascii_case("glasnost-art/pack.json") {
                return Err("Set art to glasnost-art/pack.json".into());
            }
            Some(Arc::new(art::Bundle::new_zip(
                files.art(),
                is_local_cosmetic_only,
            )?))
        } else {
            None
        };
        let fallback_id = fallback_id(&m.name);
        let metadata = Metadata {
            id: m.id,
            version: m.version,
            author: m.author,
            description: m.description,
            target_game: m.target_game.unwrap_or_default(),
            requires: m.requires,
            dependencies: decl.dependencies,
            conflicts: m.conflicts,
            load_after: m.load_after,
        };
        let package = Self {
            archive: bytes,
            file,
            usage,
            layouts: budget.since(prior.layouts),
            name: m.name,
            fallback_id,
            metadata,
            options: m.options,
            client_only,
            has_gameplay,
            rules,
            programs,
            libraries,
            maps,
            map_raw_names,
            map_metas,
            campaign,
            art,
            strings: mod_strings,
            audio,
            vfx,
            tilesets,
            vehicle_destroyed,
            effects,
        };
        if verified.is_some() && !package.is_shared_eligible() {
            return Err("The received mod does not match its description.".into());
        }
        Ok(package)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) mod tests;
