//! Headless skirmishes for authors (the mod_tool example). Exercise menu
//! actions and real client jobs, including the private mount, sidecars,
//! generated-map handoff and Lua seat, without a window or settings store.

use super::{
    Client, GenHit, Job, MenuHit, ModChoice, ModLibrary, ModSet, Session, SessionEvent, SetupHit,
    run_job,
};
use crate::game::{
    install::LocalMap,
    mod_package::{
        Content, Metadata, ModInput, ModPackage, ProviderId,
        campaign::{CampaignManifest, CampaignMission, CampaignMode},
    },
    mod_tileset::{BiomeBindingKind, DeclaredBiomeBinding, ResolvedBiomeTrace, generator_keys},
    play::fault_text,
    recording::map_label,
    session::{MapOrigin, MapSource, MissionLaunch, content_hash},
};
use glasnost_convert::game::{LoadOptions, load_with_rules};
use glasnost_sim::{
    econ::{production::available_credits, setup::credits_setting, victory},
    mission::MissionHouseRole,
    rules::{Kind, SimRules},
    world::{AiSeat, HouseId},
};
use glasnost_ui::{
    mod_hud::MissionHudLookup,
    setup::{self as ui_setup, MAX_SLOTS, Slot, SlotKind},
};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

#[path = "client_mod_explain.rs"]
mod explain;
pub use crate::art::{ArtDiagnostic, ArtSeverity};
pub use explain::Explanation;

/// Results of all skirmishes and campaign missions, with declaration coverage across the entire selection.
#[derive(Debug, Serialize)]
pub struct CheckReport {
    /// Played missions and layouts in sampling order.
    #[serde(rename = "matches")]
    pub samples: Vec<Sample>,
    /// One entry per declared tileset binding, independent of script log limits.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tileset_coverage: Vec<BiomeCoverageEntry>,
    /// Non-fatal checker warnings (e.g. skipped ordinary skirmish samples on
    /// campaign mission maps without skirmish starters or with campaign-only
    /// custom `mod_actions`, or uncounted forces under `override_victory`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Summary of one active campaign in a selection for `mod_tool` reports (`#631`).
#[derive(Debug, Serialize)]
pub struct CampaignReport {
    /// Explicit manifest ID of the owning campaign package.
    pub owner_id: String,
    /// Declared version of the owning campaign package.
    pub owner_version: String,
    /// Display name of the owning campaign package.
    pub name: String,
    /// Declared default locale tag.
    pub default_locale: String,
    /// Declared locale tags in manifest order.
    pub locales: Vec<String>,
    /// Total number of declared missions.
    pub mission_count: usize,
    /// Number of solo missions.
    pub solo_missions: usize,
    /// Number of co-op missions.
    pub coop_missions: usize,
    /// Ordered mission summaries.
    pub missions: Vec<CampaignMissionSummary>,
}

/// Compact summary of one declared campaign mission (`#631`).
#[derive(Debug, Serialize)]
pub struct CampaignMissionSummary {
    /// Stable mission identifier.
    pub id: String,
    /// `"solo"` or `"coop"`.
    pub mode: &'static str,
    /// Exact same-ZIP map name referenced by this mission.
    pub map: String,
    /// Total player houses (humans + AIs).
    pub players: usize,
    /// Declared human slots.
    pub humans: usize,
    /// Declared AI opponent slots.
    pub ais: usize,
    /// Declared public objective count.
    pub objectives: usize,
    /// Prerequisite mission IDs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
}

/// Extra checker filter options beyond per-match skirmish inputs (`#631`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckOptions {
    /// When `true`, validate every declared campaign mission and skip ordinary
    /// skirmish, generator, and extra installed-map sampling.
    pub missions_only: bool,
}

/// A presentation diagnostic and the skirmish that produced it.
#[derive(Debug, Serialize)]
pub struct CheckDiagnostic {
    /// Omitted for the default or legacy AI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_ai: Option<String>,
    /// Loader severity, provider, entry and reason.
    #[serde(flatten)]
    pub art: ArtDiagnostic,
}

impl std::fmt::Display for CheckDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(name) = &self.named_ai {
            write!(f, "Named AI {name}: ")?;
        }
        if let Some(provider) = &self.art.provider {
            write!(f, "{provider}: ")?;
        }
        f.write_str(&self.art.message)
    }
}

/// Manifest name and optional metadata for one package in a selection.
#[derive(Debug, Serialize)]
pub struct PackageReport {
    /// Display name from the manifest.
    pub name: String,
    /// Optional metadata, compatibility, and dependency declarations.
    #[serde(flatten)]
    pub metadata: Metadata,
}

/// The same ordered, validated ZIPs, budgets and winner selection used by the manager.
pub struct Selection(Arc<ModSet>);

/// Inputs for every skirmish. A design's recipe has its own seed.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Human and computer IDs in seat order, or the menu's Random choices.
    pub countries: Option<[&'a str; 2]>,
    /// Match seed.
    pub seed: u32,
    /// Maximum simulation ticks per sample. A match can end earlier.
    pub ticks: u32,
}

impl Default for Options<'_> {
    fn default() -> Self {
        // Preserve the original checker and browser fixtures.
        Self {
            countries: None,
            seed: 193,
            ticks: 90,
        }
    }
}

impl Selection {
    /// Parse each ZIP and check their combined limits without mounting a game.
    pub fn read(paths: &[String]) -> Result<Self, String> {
        Self::resolve(&ModLibrary::read_files(paths)?)
    }

    /// Parse mixed `.zip` archives and unpacked mod folders in exact argument order
    /// without mounting a game.
    pub fn read_inputs(inputs: &[ModInput]) -> Result<Self, String> {
        Self::resolve(&ModLibrary::read_inputs(inputs)?)
    }

    fn resolve(library: &ModLibrary) -> Result<Self, String> {
        library
            .resolve()?
            .map(Self)
            .ok_or_else(|| "Choose at least one mod ZIP".into())
    }

    /// The original name for a single ZIP, or the number of enabled ZIPs.
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Manifest names in load order, without local paths.
    pub fn names(&self) -> Vec<&str> {
        self.0.packages.iter().map(|p| p.name()).collect()
    }

    /// The same non-blocking notices shown before Apply.
    pub fn notices(&self) -> &[String] {
        &self.0.overrides
    }

    /// Optional per-package metadata in load order, present when any selected mod declares
    /// optional metadata, compatibility, or dependency fields.
    pub fn metadata(&self) -> Option<Vec<PackageReport>> {
        if self.0.packages.iter().all(|p| p.metadata().is_empty()) {
            return None;
        }
        Some(
            self.0
                .packages
                .iter()
                .map(|p| PackageReport {
                    name: p.name().to_owned(),
                    metadata: p.metadata().clone(),
                })
                .collect(),
        )
    }

    /// Summary of active campaigns in load order, present when any selected mod
    /// declares a scripted `campaign` (`#631`).
    pub fn campaigns(&self) -> Option<Vec<CampaignReport>> {
        let active = self.0.campaigns();
        if active.is_empty() {
            return None;
        }
        Some(
            active
                .into_iter()
                .map(|c| {
                    let solo_missions = c
                        .campaign
                        .missions
                        .iter()
                        .filter(|m| m.mode == CampaignMode::Solo)
                        .count();
                    let coop_missions = c
                        .campaign
                        .missions
                        .iter()
                        .filter(|m| m.mode == CampaignMode::Coop)
                        .count();
                    let missions = c
                        .campaign
                        .missions
                        .iter()
                        .map(|m| CampaignMissionSummary {
                            id: m.id.clone(),
                            mode: m.mode.as_str(),
                            map: m.map.clone(),
                            players: m.scenario.houses.len(),
                            humans: m.scenario.human_count(),
                            ais: m.scenario.ai_count(),
                            objectives: m.objectives.len(),
                            requires: m.requires.clone(),
                        })
                        .collect();
                    CampaignReport {
                        owner_id: c.campaign.owner_id().to_owned(),
                        owner_version: c.campaign.owner_version().to_owned(),
                        name: c.package.name().to_owned(),
                        default_locale: c.campaign.default_locale.clone(),
                        locales: c
                            .campaign
                            .locale_ids()
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        mission_count: c.campaign.missions.len(),
                        solo_missions,
                        coop_missions,
                        missions,
                    }
                })
                .collect(),
        )
    }

    /// Start one game per declared campaign mission and effective skirmish layout,
    /// including each design's preview.
    pub fn check(&self, folder: PathBuf, options: Options<'_>) -> Result<CheckReport, String> {
        self.run(&mut mount(folder)?, options)
    }

    /// Start checker games using explicit [`CheckOptions`] (e.g. `missions_only`).
    pub fn check_with_options(
        &self,
        folder: PathBuf,
        options: Options<'_>,
        check_options: CheckOptions,
    ) -> Result<CheckReport, String> {
        self.run_with_options(&mut mount(folder)?, options, check_options)
    }

    fn run(&self, c: &mut Client, options: Options<'_>) -> Result<CheckReport, String> {
        self.run_with_options(c, options, CheckOptions::default())
    }

    fn run_with_options(
        &self,
        c: &mut Client,
        options: Options<'_>,
        check_options: CheckOptions,
    ) -> Result<CheckReport, String> {
        if !(1..=1_000_000).contains(&options.ticks) {
            return Err("Use --ticks between 1 and 1000000".into());
        }
        let mut sampled_meta: Vec<SampledMapMeta> = Vec::new();
        let mut unsampled_installed: Vec<(usize, String, String, String)> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let samples = self.visit_with_options(
            c,
            check_options,
            &mut sampled_meta,
            &mut unsampled_installed,
            &mut warnings,
            |c, target, trace_out, report_warnings| {
                if let Some(mission_ref) = target.mission_ref.clone() {
                    play_mission(
                        c,
                        &self.0,
                        target,
                        mission_ref,
                        options,
                        trace_out,
                        report_warnings,
                    )
                    .map(VisitStep::Keep)
                } else {
                    play_skirmish(c, target, options, trace_out)
                }
            },
        )?;
        let tileset_coverage = self.0.tilesets().map_or_else(Vec::new, |tilesets| {
            classify_biome_coverage(
                &tilesets.declared_bindings,
                &sampled_meta,
                &unsampled_installed,
            )
        });
        Ok(CheckReport {
            samples,
            tileset_coverage,
            warnings,
        })
    }
}

const MAX_SAMPLE_LOGS: usize = 64;
/// Maximum additional matching installed maps sampled when a selection declares
/// `tilesets` (§5 bounded coverage sampling).
const MAX_EXTRA_TILESET_MAPS: usize = 4;

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn normalize_theater_id(label: &str) -> String {
    label
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn provider_index(p: ProviderId) -> Option<usize> {
    match p {
        ProviderId::Package(i) => Some(i),
        #[cfg(test)]
        ProviderId::Loose => None,
    }
}

/// Disjoint aggregate coverage status for a declared tileset biome binding (§5).
/// Strict precedence: `Won > Shadowed > BudgetSkipped > Unmatched`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BiomeCoverageStatus {
    /// Binding won biome resolution on at least one sampled map or generator.
    Won,
    /// Binding matched a sampled map or generator but lost to a higher-precedence binding or redefinition.
    Shadowed,
    /// Binding matched only unsampled installed maps skipped due to the extra-sample budget.
    BudgetSkipped,
    /// Binding matched neither sampled nor unsampled installed maps or generators.
    Unmatched,
}

/// Structured coverage classification for one [`DeclaredBiomeBinding`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BiomeCoverageEntry {
    /// Zero-based index of the provider package that declared this binding.
    pub declaring_provider: usize,
    /// Zero-based index of the provider supplying the winning biome definition, when `status` is `Won`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winning_provider: Option<usize>,
    /// Zero-based row in `matches` of the first win, or first shadowed match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    /// Slug of the target biome declared by this binding.
    pub biome_id: String,
    /// Kind of binding (`"map_label"`, `"map_hash"`, `"generator_binding"`, `"auto_apply_theater"`, or `"explicit"`).
    pub binding_kind: &'static str,
    /// Normalized key matched by this binding (map label, map hash, generator design name, or theater).
    pub binding_key: String,
    /// Aggregate coverage classification for this binding.
    pub status: BiomeCoverageStatus,
    /// Reason code for a declaration that did not win.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// Zero-based index of the later provider package that superseded this binding, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by_provider: Option<usize>,
    /// Number of additional unsampled installed map rows that also matched this binding.
    #[serde(skip_serializing_if = "is_zero")]
    pub also_matched_unsampled_rows: usize,
}

#[derive(Clone, Debug)]
pub(super) struct SampledMapMeta {
    hash: String,
    label: String,
    theater: String,
    design_name: Option<String>,
    trace: Option<ResolvedBiomeTrace>,
}

fn binding_kind_str(kind: BiomeBindingKind) -> &'static str {
    match kind {
        BiomeBindingKind::ExplicitUiOrLua => "explicit",
        BiomeBindingKind::GeneratorBinding => "generator_binding",
        BiomeBindingKind::MapLabel => "map_label",
        BiomeBindingKind::MapHash => "map_hash",
        BiomeBindingKind::AutoApplyTheater => "auto_apply_theater",
    }
}

fn binding_matches_map(
    decl: &DeclaredBiomeBinding,
    hash: &str,
    label: &str,
    theater: &str,
) -> bool {
    match decl.kind {
        BiomeBindingKind::MapLabel | BiomeBindingKind::MapHash => {
            decl.key.eq_ignore_ascii_case(label) || decl.key.eq_ignore_ascii_case(hash)
        }
        BiomeBindingKind::AutoApplyTheater => decl.key.eq_ignore_ascii_case(theater),
        BiomeBindingKind::GeneratorBinding | BiomeBindingKind::ExplicitUiOrLua => false,
    }
}

fn classify_biome_coverage(
    declared: &[DeclaredBiomeBinding],
    sampled: &[SampledMapMeta],
    unsampled_installed: &[(usize, String, String, String)],
) -> Vec<BiomeCoverageEntry> {
    declared
        .iter()
        .map(|decl| {
            let declaring_provider = provider_index(decl.declaring_provider).unwrap_or(usize::MAX);
            let superseded_by_provider = decl.superseded_by_provider.and_then(provider_index);

            // 1. Strict precedence: Won
            let won_trace = sampled.iter().enumerate().find_map(|(row, s)| {
                let trace = s.trace.as_ref()?;
                let (kind, key) = &trace.binding_kind_and_key;
                (trace.declaring_provider == Some(decl.declaring_provider)
                    && (*kind == decl.kind || (kind.is_map() && decl.kind.is_map()))
                    && key.eq_ignore_ascii_case(&decl.key)
                    && trace.biome_id == decl.biome_id)
                    .then_some((row, trace))
            });

            if let Some((row, trace)) = won_trace {
                return BiomeCoverageEntry {
                    declaring_provider,
                    winning_provider: provider_index(trace.final_biome_provider),
                    row: Some(row),
                    biome_id: decl.biome_id.as_str().to_owned(),
                    binding_kind: binding_kind_str(trace.binding_kind_and_key.0),
                    binding_key: decl.key.clone(),
                    status: BiomeCoverageStatus::Won,
                    reason: None,
                    superseded_by_provider: None,
                    also_matched_unsampled_rows: 0,
                };
            }

            let unsampled_matches = unsampled_installed
                .iter()
                .filter(|(_, h, l, t)| binding_matches_map(decl, h, l, t))
                .count();

            // 2. Strict precedence: Shadowed
            let mut matched_sampled = sampled.iter().enumerate().filter(|(_, s)| {
                if decl.kind == BiomeBindingKind::GeneratorBinding {
                    s.design_name
                        .as_deref()
                        .is_some_and(|d| generator_keys(d).any(|key| key == decl.key))
                } else {
                    binding_matches_map(decl, &s.hash, &s.label, &s.theater)
                }
            });

            if let Some((row, first)) = matched_sampled.next() {
                let any_won =
                    first.trace.is_some() || matched_sampled.any(|(_, s)| s.trace.is_some());
                let reason = if decl.superseded_by_provider.is_some() && !any_won {
                    Some("superseded_to_stock")
                } else {
                    Some("superseded_by_binding")
                };
                return BiomeCoverageEntry {
                    declaring_provider,
                    winning_provider: None,
                    row: Some(row),
                    biome_id: decl.biome_id.as_str().to_owned(),
                    binding_kind: binding_kind_str(decl.kind),
                    binding_key: decl.key.clone(),
                    status: BiomeCoverageStatus::Shadowed,
                    reason,
                    superseded_by_provider,
                    also_matched_unsampled_rows: unsampled_matches,
                };
            }

            // 3. Strict precedence: BudgetSkipped
            if unsampled_matches > 0 {
                return BiomeCoverageEntry {
                    declaring_provider,
                    winning_provider: None,
                    row: None,
                    biome_id: decl.biome_id.as_str().to_owned(),
                    binding_kind: binding_kind_str(decl.kind),
                    binding_key: decl.key.clone(),
                    status: BiomeCoverageStatus::BudgetSkipped,
                    reason: Some("installed_sample_limit"),
                    superseded_by_provider,
                    also_matched_unsampled_rows: unsampled_matches,
                };
            }

            // 4. Strict precedence: Unmatched
            BiomeCoverageEntry {
                declaring_provider,
                winning_provider: None,
                row: None,
                biome_id: decl.biome_id.as_str().to_owned(),
                binding_kind: binding_kind_str(decl.kind),
                binding_key: decl.key.clone(),
                status: BiomeCoverageStatus::Unmatched,
                reason: Some("no_matching_map_or_generator"),
                superseded_by_provider,
                also_matched_unsampled_rows: 0,
            }
        })
        .collect()
}

/// Drop guard scoping `Client::check_mode = true` to the entire `Selection::visit`.
struct CheckModeGuard<'a>(&'a mut Client);

impl<'a> CheckModeGuard<'a> {
    fn enter(c: &'a mut Client) -> Self {
        c.check_mode = true;
        Self(c)
    }
}

impl Drop for CheckModeGuard<'_> {
    fn drop(&mut self) {
        self.0.check_mode = false;
    }
}

impl std::ops::Deref for CheckModeGuard<'_> {
    type Target = Client;
    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl std::ops::DerefMut for CheckModeGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
    }
}

/// Authored house entry rendered inside a campaign mission sample or explanation (`#631`).
#[derive(Clone, Debug, Serialize)]
pub struct MissionPlayerInfo {
    /// Scenario house ID.
    pub id: String,
    /// `"human"` or `"ai"`.
    pub role: &'static str,
    /// Exact rules country ID.
    pub country: String,
    /// Lobby team (`1..=4`).
    pub team: u8,
    /// Zero-based map start index.
    pub start: u32,
    /// Authored starting credits.
    pub credits: i32,
    /// Optional named mod AI reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<String>,
}

/// Campaign mission metadata rendered on mission samples and explanations (`#631`).
#[derive(Clone, Debug, Serialize)]
pub struct MissionTargetInfo {
    /// Explicit package ID of the owning campaign ZIP.
    pub owner_id: String,
    /// Display name of the owning campaign ZIP.
    pub owner_name: String,
    /// Stable mission identifier.
    pub mission_id: String,
    /// `"solo"` or `"coop"`.
    pub mode: &'static str,
    /// Exact same-ZIP `maps[].name` used by this mission.
    pub map_name: String,
    /// Authored player roster in house order.
    pub players: Vec<MissionPlayerInfo>,
    /// Declared public objective IDs in authored display order.
    pub objectives: Vec<String>,
    /// One-based declaration index of the isolated `mission: true` controller
    /// in the owning package's `scripts` array.
    pub controller_script: usize,
    /// Always `true`: confirms ordinary gameplay scripts and other campaign
    /// controllers are excluded during mission execution.
    pub isolated_controller: bool,
}

#[derive(Clone, Debug)]
pub(super) struct MissionRef {
    pub(super) owner_zip_index: usize,
    pub(super) owner_id: String,
    pub(super) mission_id: String,
    pub(super) map_index: usize,
    pub(super) map_name: String,
}

/// A selected layout's content ID and position in the effective list.
#[derive(Debug, Serialize)]
pub(super) struct Target {
    source: &'static str,
    index: usize,
    map: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    mission: Option<MissionTargetInfo>,
    #[serde(skip)]
    preview_logs: Vec<String>,
    #[serde(skip)]
    mission_ref: Option<MissionRef>,
    #[serde(skip)]
    is_mission_map: bool,
}

/// Outcome of visiting one target inside [`Selection::visit_with_options`].
pub(super) enum VisitStep<T> {
    /// Keep this completed sample or explanation in the report.
    Keep(T),
    /// Skip this ordinary skirmish sample with a non-fatal report warning.
    SkipWarning(String),
}

/// One sampled skirmish or campaign mission. Keep installed names, paths and data out of reports.
#[derive(Debug, Serialize)]
pub struct Sample {
    #[serde(flatten)]
    target: Target,
    rules_hash: String,
    seed: u32,
    lua: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    named_ais: Vec<String>,
    scripts: usize,
    script_activations: Vec<u64>,
    credits_setting: i32,
    starting_credits: [i32; 2],
    starting_units: [usize; 2],
    starting_buildings: [usize; 2],
    /// Full-roster per-house starting credits for campaign mission samples (including 3+ houses).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    house_starting_credits: Vec<i32>,
    /// Full-roster per-house starting mobile unit counts for campaign mission samples.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    house_starting_units: Vec<usize>,
    /// Full-roster per-house starting building counts for campaign mission samples.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    house_starting_buildings: Vec<usize>,
    start: String,
    ticks: i32,
    state: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    logs: Vec<String>,
    /// Non-fatal mission diagnostics (such as uncounted opening forces under `override_victory`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Presentation notices across the primary and named-AI games.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<CheckDiagnostic>,
}

fn finish(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(Box::pin(run_job(job))));
    }
}

/// Check a single already parsed archive with the default seed and duration.
pub fn check(
    folder: PathBuf,
    package: ModPackage,
    countries: Option<[&str; 2]>,
) -> Result<CheckReport, String> {
    let mut library = ModLibrary::default();
    library.add(Arc::new(package))?;
    Selection::resolve(&library)?.check(
        folder,
        Options {
            countries,
            ..Options::default()
        },
    )
}

fn mount(folder: PathBuf) -> Result<Client, String> {
    let mut c = Client::new();
    c.resize((960, 600));
    c.begin_job(Job::Folder(folder));
    finish(&mut c);
    if c.install.is_none() {
        return Err("Cannot prepare the game folder. Choose a working base game.".into());
    }
    Ok(c)
}

fn is_mission_layout_map(package: &ModSet, local_map: &Arc<LocalMap>) -> bool {
    package.campaigns().into_iter().any(|active| {
        active.campaign.missions.iter().any(|mission| {
            active
                .package
                .maps
                .get(mission.map_index)
                .is_some_and(|m| Arc::ptr_eq(m, local_map))
        })
    })
}

pub(super) fn build_mission_lobby(
    package: &ModSet,
    setup_rules: &ui_setup::SetupRules,
    mission: &CampaignMission,
    map_entry: &ui_setup::MapEntry,
) -> Result<(ui_setup::Lobby, Vec<String>), String> {
    let mut slots = [Slot::closed(); MAX_SLOTS];
    let named_ais = package.ai_names();
    let mut used_named_ais = Vec::new();
    for (row, house) in mission.scenario.houses.iter().enumerate() {
        if row >= MAX_SLOTS {
            return Err(format!(
                "mission '{}' exceeds {MAX_SLOTS} player slots",
                mission.id
            ));
        }
        let mut matches = setup_rules
            .countries
            .iter()
            .enumerate()
            .filter_map(|(idx, id)| (id == &house.country).then_some(idx));
        let country_idx = matches.next().ok_or_else(|| {
            format!(
                "house '{}': country '{}' is not offered. Check the ID, registration order and multiplay.",
                house.id, house.country
            )
        })?;
        if matches.next().is_some() {
            return Err(format!(
                "house '{}': country '{}' is ambiguous in offered countries",
                house.id, house.country
            ));
        }
        let (kind, ai) = match house.role {
            MissionHouseRole::Human => (SlotKind::Human, AiSeat::DEFAULT),
            MissionHouseRole::Ai => {
                let mut seat = AiSeat::DEFAULT;
                if let Some(ai_name) = &house.ai {
                    let ai_matches: Vec<usize> = named_ais
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, n)| n.eq_ignore_ascii_case(ai_name).then_some(idx))
                        .collect();
                    if ai_matches.is_empty() {
                        return Err(format!(
                            "house '{}': unknown named AI '{}'",
                            house.id, ai_name
                        ));
                    }
                    if ai_matches.len() > 1 {
                        return Err(format!(
                            "house '{}': ambiguous named AI '{}'",
                            house.id, ai_name
                        ));
                    }
                    let idx = ai_matches[0];
                    if idx >= glasnost_ai::scripts::MAX_MOD_AIS {
                        return Err(format!(
                            "house '{}': named AI '{}' index out of range",
                            house.id, ai_name
                        ));
                    }
                    seat.script = glasnost_ai::scripts::MOD_ID_BASE + idx as u8;
                    let canonical = named_ais[idx].clone();
                    if !used_named_ais.contains(&canonical) {
                        used_named_ais.push(canonical);
                    }
                }
                (SlotKind::Ai, seat)
            }
        };
        slots[row] = Slot {
            kind,
            country: Some(country_idx),
            colour: Some(row as u8),
            team: Some(house.team),
            start: Some(house.start),
            ai,
        };
    }
    let pinned = ui_setup::Setup::mission_pinned(setup_rules, slots, package.option_defaults());
    let maps = [map_entry.clone()];
    let mut lobby = pinned.mission_lobby(setup_rules, &maps)?;
    lobby.settings.network = mission.mode == CampaignMode::Coop;
    Ok((lobby, used_named_ais))
}

fn build_mission_hud_lookup(
    campaign: &CampaignManifest,
    mission: &CampaignMission,
) -> MissionHudLookup {
    let locale = Some(campaign.default_locale.as_str());
    let objectives = mission
        .objectives
        .iter()
        .map(|obj| {
            let label = campaign
                .localize(locale, &obj.text)
                .unwrap_or(&obj.id)
                .to_owned();
            (obj.id.clone(), label)
        })
        .collect();
    let transmissions = mission
        .transmissions
        .iter()
        .map(|tx| {
            let text = campaign
                .localize(locale, &tx.text)
                .unwrap_or(&tx.id)
                .to_owned();
            (tx.id.clone(), text)
        })
        .collect();
    MissionHudLookup {
        publisher: 0,
        objectives,
        transmissions,
    }
}

fn cleanup_client(c: &mut Client) {
    if c.session.is_some() {
        c.session_event(SessionEvent::Leave);
    }
    if c.shell.setup.is_some() {
        c.setup_press(SetupHit::Back);
    }
    if c.active_mod().is_some() {
        c.select_mod(ModChoice::Remove);
        finish(c);
    }
}

impl Selection {
    // Use the same setup and preview controls for simulation and rule inspection.
    // The visitor returns to the menu after each sample.
    #[allow(dead_code)]
    fn visit<T>(
        &self,
        c: &mut Client,
        mut sample: impl FnMut(&mut Client, Target) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let mut sampled_meta = Vec::new();
        let mut unsampled = Vec::new();
        self.visit_with_tileset_sampling(
            c,
            &mut sampled_meta,
            &mut unsampled,
            |c, target, _trace_out| sample(c, target),
        )
    }

    #[allow(dead_code)]
    fn visit_with_tileset_sampling<T>(
        &self,
        c: &mut Client,
        sampled_meta: &mut Vec<SampledMapMeta>,
        unsampled_installed: &mut Vec<(usize, String, String, String)>,
        mut sample: impl FnMut(
            &mut Client,
            Target,
            &mut Option<ResolvedBiomeTrace>,
        ) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let mut warnings = Vec::new();
        self.visit_with_options(
            c,
            CheckOptions::default(),
            sampled_meta,
            unsampled_installed,
            &mut warnings,
            |c, target, trace_out, _warnings| sample(c, target, trace_out).map(VisitStep::Keep),
        )
    }

    pub(super) fn visit_with_options<T>(
        &self,
        c: &mut Client,
        check_options: CheckOptions,
        sampled_meta: &mut Vec<SampledMapMeta>,
        unsampled_installed: &mut Vec<(usize, String, String, String)>,
        warnings: &mut Vec<String>,
        mut sample: impl FnMut(
            &mut Client,
            Target,
            &mut Option<ResolvedBiomeTrace>,
            &mut Vec<String>,
        ) -> Result<VisitStep<T>, String>,
    ) -> Result<Vec<T>, String> {
        let mut c = CheckModeGuard::enter(c);
        let package = &self.0;
        if check_options.missions_only && !package.has_campaigns() {
            return Err("Selection contains no campaign missions".into());
        }
        if let Some(pack) = c.active_pack() {
            package.check_target(pack)?;
        }
        c.select_mod(ModChoice::Apply(package.clone()));
        finish(&mut c);
        if c.active_mod().is_none() {
            return Err(c.status.clone());
        }
        let result = self.visit_applied(
            &mut c,
            check_options,
            sampled_meta,
            unsampled_installed,
            warnings,
            &mut sample,
        );
        match result {
            Ok(samples) => {
                c.select_mod(ModChoice::Remove);
                finish(&mut c);
                if c.active_mod().is_some() {
                    return Err(c.status.clone());
                }
                Ok(samples)
            }
            Err(why) => {
                cleanup_client(&mut c);
                Err(why)
            }
        }
    }

    fn visit_applied<T>(
        &self,
        c: &mut Client,
        check_options: CheckOptions,
        sampled_meta: &mut Vec<SampledMapMeta>,
        unsampled_installed: &mut Vec<(usize, String, String, String)>,
        warnings: &mut Vec<String>,
        sample: &mut impl FnMut(
            &mut Client,
            Target,
            &mut Option<ResolvedBiomeTrace>,
            &mut Vec<String>,
        ) -> Result<VisitStep<T>, String>,
    ) -> Result<Vec<T>, String> {
        let package = &self.0;
        let mut samples = Vec::new();
        let mut sampled_keys: Vec<(Option<usize>, String, String)> = Vec::new();

        // 1. Run mission samples FIRST (independently before ordinary skirmish samples)
        // for EVERY declared mission in EVERY active campaign, even when multiple
        // missions reference the same map (#631).
        for active in package.campaigns() {
            let owner_id = active.campaign.owner_id();
            let owner_name = active.package.name();
            let controller_script = active
                .package
                .mission_script_index()
                .ok_or_else(|| format!("campaign '{owner_id}' has no mission controller"))?
                + 1;
            for (mission_idx, mission) in active.campaign.missions.iter().enumerate() {
                let (map_index, local_map) =
                    package.mission_map(owner_id, &mission.map).ok_or_else(|| {
                        format!(
                            "mission {owner_id}/{}: map '{}' not found in owner ZIP",
                            mission.id, mission.map
                        )
                    })?;
                let id = content_hash(&local_map.bytes);
                let label = map_label(local_map.entry.label.clone());
                let theater = normalize_theater_id(&local_map.info.facts.theater);
                let players = mission
                    .scenario
                    .houses
                    .iter()
                    .map(|h| MissionPlayerInfo {
                        id: h.id.clone(),
                        role: match h.role {
                            MissionHouseRole::Human => "human",
                            MissionHouseRole::Ai => "ai",
                        },
                        country: h.country.clone(),
                        team: h.team,
                        start: h.start,
                        credits: h.credits,
                        ai: h.ai.clone(),
                    })
                    .collect();
                let objectives = mission.objectives.iter().map(|o| o.id.clone()).collect();
                let target = Target {
                    source: "mission",
                    index: mission_idx + 1,
                    map: id.clone(),
                    mission: Some(MissionTargetInfo {
                        owner_id: owner_id.to_owned(),
                        owner_name: owner_name.to_owned(),
                        mission_id: mission.id.clone(),
                        mode: mission.mode.as_str(),
                        map_name: mission.map.clone(),
                        players,
                        objectives,
                        controller_script,
                        isolated_controller: true,
                    }),
                    preview_logs: Vec::new(),
                    mission_ref: Some(MissionRef {
                        owner_zip_index: active.owner_zip_index,
                        owner_id: owner_id.to_owned(),
                        mission_id: mission.id.clone(),
                        map_index,
                        map_name: mission.map.clone(),
                    }),
                    is_mission_map: true,
                };
                let mut trace = None;
                match sample(c, target, &mut trace, warnings)
                    .map_err(|why| format!("mission {owner_id}/{}: {why}", mission.id))?
                {
                    VisitStep::Keep(item) => {
                        samples.push(item);
                        sampled_keys.push((None, id.clone(), label.clone()));
                        sampled_meta.push(SampledMapMeta {
                            hash: id,
                            label,
                            theater,
                            design_name: None,
                            trace,
                        });
                    }
                    VisitStep::SkipWarning(warn) => {
                        warnings.push(warn);
                    }
                }
            }
        }

        if check_options.missions_only {
            return Ok(samples);
        }

        let (installed_count, installed_snapshot): (usize, Vec<(usize, String, String, String)>) = {
            let install = c.install.as_ref().ok_or("Missing base game")?;
            let rows = install
                .maps
                .iter()
                .enumerate()
                .map(|(row, (_, entry))| {
                    let hash = install.map_hashes.get(row).cloned().unwrap_or_default();
                    let label = map_label(entry.label.clone());
                    let theater = install
                        .map_info
                        .get(row)
                        .map(|m| normalize_theater_id(&m.facts.theater))
                        .unwrap_or_default();
                    (row, hash, label, theater)
                })
                .collect();
            (install.maps.len(), rows)
        };
        let source = if package.maps.is_empty() {
            "installed"
        } else {
            "maps"
        };
        for i in 0..package.maps.len().max(1) {
            c.menu_press(MenuHit::Skirmish);
            let (index, id, row_opt, label, theater, is_mission_map) =
                if let Some(map) = package.maps.get(i) {
                    (
                        installed_count + i,
                        content_hash(&map.bytes),
                        None,
                        map_label(map.entry.label.clone()),
                        normalize_theater_id(&map.info.facts.theater),
                        is_mission_layout_map(package, map),
                    )
                } else {
                    let first = installed_snapshot
                        .first()
                        .ok_or("No installed skirmish map")?;
                    (
                        0,
                        first.1.clone(),
                        Some(first.0),
                        first.2.clone(),
                        first.3.clone(),
                        false,
                    )
                };
            let map_entries = c.map_list.entries().to_vec();
            c.shell
                .setup
                .as_mut()
                .ok_or("Cannot open setup")?
                .choose_map(index, &map_entries);
            let mut trace = None;
            let step = sample(
                c,
                Target {
                    source,
                    index: i + 1,
                    map: id.clone(),
                    mission: None,
                    preview_logs: Vec::new(),
                    mission_ref: None,
                    is_mission_map,
                },
                &mut trace,
                warnings,
            )
            .map_err(|why| format!("{source} {}: {why}", i + 1))?;
            match step {
                VisitStep::Keep(item) => {
                    samples.push(item);
                    sampled_keys.push((row_opt, id.clone(), label.clone()));
                    sampled_meta.push(SampledMapMeta {
                        hash: id,
                        label,
                        theater,
                        design_name: None,
                        trace,
                    });
                }
                VisitStep::SkipWarning(warn) => {
                    warnings.push(warn);
                }
            }
        }
        // When the selection declares `tilesets`, additionally sample up to
        // MAX_EXTRA_TILESET_MAPS (4) distinct matching installed maps in
        // deterministic install order, recording remaining matching rows as
        // unsampled for disjoint coverage classification (§5).
        if let Some(tilesets) = package.tilesets() {
            let mut extra_sampled = 0usize;
            for (row, hash, label, theater) in &installed_snapshot {
                let matches_any = tilesets
                    .declared_bindings
                    .iter()
                    .any(|decl| binding_matches_map(decl, hash, label, theater));
                if !matches_any {
                    continue;
                }
                let already_sampled = sampled_keys.iter().any(|(r, h, l)| {
                    *r == Some(*row) && h == hash && l.eq_ignore_ascii_case(label)
                });
                if already_sampled {
                    continue;
                }
                if extra_sampled < MAX_EXTRA_TILESET_MAPS {
                    extra_sampled += 1;
                    c.menu_press(MenuHit::Skirmish);
                    let map_entries = c.map_list.entries().to_vec();
                    c.shell
                        .setup
                        .as_mut()
                        .ok_or("Cannot open setup")?
                        .choose_map(*row, &map_entries);
                    let mut trace = None;
                    let step = sample(
                        c,
                        Target {
                            source: "tileset_installed",
                            index: row + 1,
                            map: hash.clone(),
                            mission: None,
                            preview_logs: Vec::new(),
                            mission_ref: None,
                            is_mission_map: false,
                        },
                        &mut trace,
                        warnings,
                    )
                    .map_err(|why| format!("tileset_installed {}: {why}", row + 1))?;
                    match step {
                        VisitStep::Keep(item) => {
                            samples.push(item);
                            sampled_keys.push((Some(*row), hash.clone(), label.clone()));
                            sampled_meta.push(SampledMapMeta {
                                hash: hash.clone(),
                                label: label.clone(),
                                theater: theater.clone(),
                                design_name: None,
                                trace,
                            });
                        }
                        VisitStep::SkipWarning(warn) => {
                            warnings.push(warn);
                        }
                    }
                } else {
                    unsampled_installed.push((*row, hash.clone(), label.clone(), theater.clone()));
                }
            }
        }
        for (i, design) in package.generators.iter().enumerate() {
            c.menu_press(MenuHit::Skirmish);
            c.setup_press(SetupHit::OpenMaps);
            c.generation.select_mod_design(i)?;
            c.generate_press(GenHit::Open);
            finish(c);
            let draft = c.generation.draft.as_ref().ok_or_else(|| {
                format!(
                    "{}: {}",
                    design.name,
                    c.generation.error.as_deref().unwrap_or("Missing preview")
                )
            })?;
            let id = content_hash(&draft.map.bytes);
            let label = map_label(draft.map.entry.label.clone());
            let theater = normalize_theater_id(&draft.map.info.facts.theater);
            let preview_logs: Vec<String> = draft
                .logs
                .iter()
                .take(MAX_SAMPLE_LOGS)
                .map(|line| format!("mapgen: {line}"))
                .collect();
            c.generate_press(GenHit::Use);
            let mut trace = None;
            let step = sample(
                c,
                Target {
                    source: "generators",
                    index: i + 1,
                    map: id.clone(),
                    mission: None,
                    preview_logs,
                    mission_ref: None,
                    is_mission_map: false,
                },
                &mut trace,
                warnings,
            )
            .map_err(|why| format!("{}: {why}", design.name))?;
            match step {
                VisitStep::Keep(item) => {
                    samples.push(item);
                    sampled_meta.push(SampledMapMeta {
                        hash: id,
                        label,
                        theater,
                        design_name: Some(design.name.clone()),
                        trace,
                    });
                }
                VisitStep::SkipWarning(warn) => {
                    warnings.push(warn);
                }
            }
        }
        Ok(samples)
    }
}

fn play_mission(
    c: &mut Client,
    package: &Arc<ModSet>,
    target: Target,
    mission_ref: MissionRef,
    options: Options<'_>,
    trace_out: &mut Option<ResolvedBiomeTrace>,
    report_warnings: &mut Vec<String>,
) -> Result<Sample, String> {
    let active = package
        .campaign_by_owner(&mission_ref.owner_id)
        .ok_or_else(|| format!("campaign owner '{}' is not active", mission_ref.owner_id))?;
    let mission = active
        .campaign
        .mission(&mission_ref.mission_id)
        .ok_or_else(|| {
            format!(
                "campaign '{}' does not declare mission '{}'",
                mission_ref.owner_id, mission_ref.mission_id
            )
        })?;
    let (map_index, local_map, _map_meta) = package
        .mission_map_with_meta(&mission_ref.owner_id, &mission_ref.map_name)
        .ok_or_else(|| {
            format!(
                "map '{}' not found in owner ZIP '{}'",
                mission_ref.map_name, mission_ref.owner_id
            )
        })?;
    if map_index != mission_ref.map_index {
        return Err("Mission map index changed while loading".into());
    }
    let (setup_rules, cursor_palette) = {
        let install = c.install.as_ref().ok_or("Missing base game")?;
        (install.setup.clone(), install.cursor_palette.clone())
    };
    let (lobby, used_named_ais) =
        build_mission_lobby(package, &setup_rules, mission, &local_map.entry)?;

    let mut vfs = c.vfs.clone().ok_or("Missing game files")?;
    let preflight = pollster::block_on(Box::pin(load_with_rules(
        &mut vfs,
        local_map.bytes.clone(),
        target.map.clone(),
        lobby.layers,
        LoadOptions::for_play(),
        &package.rules,
    )));
    let resolved = preflight.inputs.resolved?;
    let sim_rules = SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash);

    let (opening, meta, key) = package.build_mission_opening(
        &mission_ref.owner_id,
        &mission_ref.mission_id,
        &sim_rules,
        &setup_rules.countries,
    )?;
    let programs = package.launch_programs_for_mission(
        &mission_ref.owner_id,
        &mission_ref.mission_id,
        &meta,
    )?;
    let override_victory = programs
        .scripts
        .first()
        .is_some_and(glasnost_ai::gameplay::Program::override_victory);
    let named_ai_programs = package.ai_programs();

    let selected_label = map_label(local_map.entry.label.clone());
    let presentation = c.build_presentation_content(
        Some(package.as_ref()),
        local_map.biome.clone(),
        Some(selected_label.clone()),
        false,
    );
    let art_slice = if !presentation.art.as_slice().is_empty() {
        presentation.art.as_slice()
    } else {
        package.art.as_slice()
    };
    let offered = setup_rules.countries.clone();
    let make = |rules: &SimRules| {
        ui_setup::game_setup(&lobby, rules, &offered, options.seed, options.seed)
            .map_err(|e| e.to_string())
    };
    let launch = MissionLaunch {
        opening: &opening,
        key: key.clone(),
        meta: &meta,
        programs: &programs,
        mod_options: lobby.mod_options.clone(),
        default_ai: package.ai.as_ref(),
        named_ais: &named_ai_programs,
        hud_lookup: Some(build_mission_hud_lookup(active.campaign, mission)),
    };
    let mut session = pollster::block_on(Box::pin(Session::start_mission_with_content(
        &mut vfs,
        MapSource::Generated(local_map.bytes.clone()),
        &make,
        Some(HouseId(0)),
        &cursor_palette,
        c.palettes.as_deref().cloned(),
        c.settings.colour_blind,
        c.loads_xbrz(),
        false,
        lobby.layers,
        Content {
            rules: &package.rules,
            art: art_slice,
            bind_base_sounds: false,
            presentation: Some(&presentation),
        },
        launch,
    )))?;
    session.selected_map_label = Some(selected_label);
    session.selected_map_origin = Some(MapOrigin::MissionPackaged {
        owner_index: mission_ref.owner_zip_index,
        map_index,
    });
    *trace_out = session.resolved_biome_trace().cloned();
    if session.map_id != target.map {
        return Err("The selected mission layout did not reach the match".into());
    }

    let house_count = mission.scenario.houses.len();
    let mut sample_warnings = Vec::new();
    let (
        start,
        credits_setting,
        house_starting_credits,
        house_starting_units,
        house_starting_buildings,
    ) = {
        let game = &session.play.game;
        if game.gameplay_script_count() != 1 {
            return Err("Mission game must run strictly one isolated mission controller".into());
        }
        if game.replay().mission.as_ref() != Some(&key) {
            return Err("Mission identity missing from started mission game".into());
        }
        let start = game.state_hash();
        let credits_setting = credits_setting(&game.world);
        let mut house_credits = Vec::with_capacity(house_count);
        let mut house_units = vec![0usize; house_count];
        let mut house_buildings = vec![0usize; house_count];
        for (i, authored) in mission.scenario.houses.iter().enumerate() {
            let h = HouseId(i as u8);
            let actual_credits = available_credits(&game.world, h);
            if actual_credits != authored.credits {
                return Err(format!(
                    "house '{}' starting credits {} disagree with scenario credits {}",
                    authored.id, actual_credits, authored.credits
                ));
            }
            house_credits.push(actual_credits);
        }
        for obj in game.world.objects.values() {
            if obj.on_map
                && let Some(owner) = obj.owner
                && usize::from(owner.0) < house_count
            {
                let seat = usize::from(owner.0);
                match obj.kind {
                    Kind::Vehicle | Kind::Infantry | Kind::Aircraft => house_units[seat] += 1,
                    Kind::Building => house_buildings[seat] += 1,
                    _ => {}
                }
            }
        }
        for (i, authored) in mission.scenario.houses.iter().enumerate() {
            if house_units[i] == 0 && house_buildings[i] == 0 {
                return Err(format!(
                    "house '{}' has no placed units or buildings after mission opening",
                    authored.id
                ));
            }
            let h = HouseId(i as u8);
            if !victory::passes(&game.world, h) {
                if override_victory {
                    let diag = format!(
                        "mission {}/{}: house '{}' has only uncounted opening forces under override_victory; controller is responsible for match outcome.",
                        mission_ref.owner_id, mission_ref.mission_id, authored.id
                    );
                    sample_warnings.push(diag.clone());
                    report_warnings.push(diag);
                } else {
                    return Err(format!(
                        "house '{}' fails post-placement victory::passes without override_victory",
                        authored.id
                    ));
                }
            }
        }
        (
            start,
            credits_setting,
            house_credits,
            house_units,
            house_buildings,
        )
    };

    let has_presentation =
        !package.art.is_empty() || package.vfx().is_some() || package.tilesets().is_some();
    let mut logs = Vec::new();
    let mut diagnostics = Vec::new();
    let tick_failure = sample_session(
        &mut session,
        options.ticks,
        None,
        &mut logs,
        has_presentation.then_some(&mut diagnostics),
    )
    .err();
    let (rules_hash, seed, script_activations, ticks, state) = {
        let game = &session.play.game;
        (
            game.world.rules().hash.clone(),
            game.replay().setup.seed,
            game.gameplay_activations().to_vec(),
            game.replay().ticks,
            game.state_hash(),
        )
    };
    let art_errors = diagnostics
        .iter()
        .filter(|diag| diag.art.severity == ArtSeverity::Error)
        .map(ToString::to_string);
    let errors: Vec<_> = tick_failure.into_iter().chain(art_errors).collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    let starting_credits = [
        house_starting_credits.first().copied().unwrap_or(0),
        house_starting_credits.get(1).copied().unwrap_or(0),
    ];
    let starting_units = [
        house_starting_units.first().copied().unwrap_or(0),
        house_starting_units.get(1).copied().unwrap_or(0),
    ];
    let starting_buildings = [
        house_starting_buildings.first().copied().unwrap_or(0),
        house_starting_buildings.get(1).copied().unwrap_or(0),
    ];
    Ok(Sample {
        target,
        rules_hash,
        seed,
        lua: !used_named_ais.is_empty(),
        named_ais: used_named_ais,
        scripts: 1,
        script_activations,
        credits_setting,
        starting_credits,
        starting_units,
        starting_buildings,
        house_starting_credits,
        house_starting_units,
        house_starting_buildings,
        start,
        ticks,
        state,
        logs,
        warnings: sample_warnings,
        diagnostics,
    })
}

fn play_skirmish(
    c: &mut Client,
    mut target: Target,
    options: Options<'_>,
    trace_out: &mut Option<ResolvedBiomeTrace>,
) -> Result<VisitStep<Sample>, String> {
    let install = c.install.as_ref().ok_or("Missing base game")?;
    let mut seats = [None; 2];
    if let Some(names) = options.countries {
        for (i, name) in names.into_iter().enumerate() {
            let at = install.setup.countries.iter().position(|id| id == name)
                .ok_or_else(|| format!("Country for seat {} is not offered. Check the ID, registration order and multiplay.", i + 1))?;
            seats[i] = Some(at);
        }
    }

    let package = c.active_mod().ok_or("Mod lost during start")?;
    let has_legacy_ai = package.ai.is_some();
    let named_ais = package.ai_names();
    let primary_script = if has_legacy_ai {
        glasnost_ai::lua::ID
    } else if !named_ais.is_empty() {
        glasnost_ai::scripts::MOD_ID_BASE
    } else {
        glasnost_sim::world::AiSeat::DEFAULT_SCRIPT
    };
    let setup = c.shell.setup.as_mut().ok_or("Cannot open setup")?;
    for (slot, country) in setup.slots.iter_mut().zip(seats) {
        slot.country = country;
    }
    setup.slots[1].ai.script = primary_script;
    c.next_seed = options.seed;
    c.setup_press(SetupHit::Start_);
    finish(c);
    let package = c.active_mod().ok_or("Mod lost during start")?;
    let campaign_only_actions = package.has_campaign_only_action_listener();
    let lua = package.ai.is_some() || !package.ais.is_empty();
    let has_presentation =
        !package.art.is_empty() || package.vfx().is_some() || package.tilesets().is_some();
    let scripts = package.scripts.len();
    let Some(session) = c.session.as_mut() else {
        // R7 P1.1: in default combined check, classify an ordinary skirmish refusal
        // caused solely by custom `#632` `mod_actions` whose listener exists only
        // in a campaign `mission: true` controller as a non-fatal skirmish warning.
        if campaign_only_actions
            && c.status
                .contains("Custom actions require a Gameplay Lua script subscribed to mod_action")
        {
            if c.shell.setup.is_some() {
                c.setup_press(SetupHit::Back);
            }
            return Ok(VisitStep::SkipWarning(format!(
                "{} {}: Skirmish warning: custom mod_actions are handled only by a campaign mission controller; ordinary skirmish launch is refused as expected.",
                target.source, target.index
            )));
        }
        return Err(c.status.clone());
    };
    *trace_out = session.resolved_biome_trace().cloned();
    if session.map_id != target.map {
        return Err("The selected layout did not reach the match".into());
    }
    let game = &session.play.game;
    if game.gameplay_script_count() != scripts {
        return Err("Gameplay scripts missing from the skirmish".into());
    }
    if lua
        && !game
            .seats()
            .iter()
            .any(|s| glasnost_ai::scripts::is_lua_script(s.choice().script))
    {
        return Err("No Lua seat in the skirmish".into());
    }
    let start = game.state_hash();
    // spec: S-0009 and S-0412. Count the two seats' on-map mobile units at spawn.
    let mut starting_units = [0; 2];
    let mut starting_buildings = [0; 2];
    // spec: S-0404 claim 4, S-0412 claim 2. Balances can include unspent unit budget.
    let credits_setting = credits_setting(&game.world);
    let starting_credits = [0, 1].map(|seat| available_credits(&game.world, HouseId(seat)));
    for obj in game.world.objects.values() {
        if obj.on_map
            && let Some(owner) = obj.owner
            && usize::from(owner.0) < starting_units.len()
        {
            let seat = usize::from(owner.0);
            match obj.kind {
                Kind::Vehicle | Kind::Infantry | Kind::Aircraft => starting_units[seat] += 1,
                Kind::Building => starting_buildings[seat] += 1,
                _ => {}
            }
        }
    }
    // With no starting force a game can end before the opponent acts.
    for (i, &units) in starting_units.iter().enumerate() {
        if units == 0 && starting_buildings[i] == 0 {
            if target.is_mission_map {
                c.session_event(SessionEvent::Leave);
                return Ok(VisitStep::SkipWarning(format!(
                    "{} {}: Skirmish warning: Seat {} has no starting units or buildings on this campaign mission map (mission opening validated separately).",
                    target.source,
                    target.index,
                    i + 1
                )));
            }
            return Err(format!(
                "Seat {} has no starting units or buildings. Check owners, base_unit, costs and passable ground.",
                i + 1
            ));
        }
    }
    let mut logs = std::mem::take(&mut target.preview_logs);
    let mut diagnostics = Vec::new();
    let primary_name = if has_legacy_ai {
        None
    } else {
        named_ais.first().map(String::as_str)
    };
    let mut tick_failure = sample_session(
        session,
        options.ticks,
        primary_name,
        &mut logs,
        has_presentation.then_some(&mut diagnostics),
    )
    .err();
    let (rules_hash, seed, script_activations, ticks, state) = {
        let game = &session.play.game;
        (
            game.world.rules().hash.clone(),
            game.replay().setup.seed,
            game.gameplay_activations().to_vec(),
            game.replay().ticks,
            game.state_hash(),
        )
    };
    let mut sample = Sample {
        target,
        rules_hash,
        seed,
        lua,
        named_ais: named_ais.clone(),
        scripts,
        script_activations,
        credits_setting,
        starting_credits,
        starting_units,
        starting_buildings,
        house_starting_credits: Vec::new(),
        house_starting_units: Vec::new(),
        house_starting_buildings: Vec::new(),
        start,
        ticks,
        state,
        logs,
        warnings: Vec::new(),
        diagnostics,
    };
    c.session_event(SessionEvent::Leave);
    let extra_start = usize::from(!has_legacy_ai);
    for (idx, name) in named_ais.iter().enumerate().skip(extra_start) {
        if tick_failure.is_some() {
            break;
        }
        let script_id = glasnost_ai::scripts::MOD_ID_BASE + idx as u8;
        c.menu_press(MenuHit::Skirmish);
        let setup = c.shell.setup.as_mut().ok_or("Cannot open setup")?;
        setup.slots[1].ai.script = script_id;
        c.next_seed = options.seed;
        c.setup_press(SetupHit::Start_);
        finish(c);
        let session = c.session.as_mut().ok_or_else(|| c.status.clone())?;
        if session.map_id != sample.target.map {
            c.session_event(SessionEvent::Leave);
            return Err("The selected layout did not reach the match".into());
        }
        if !session
            .play
            .game
            .seats()
            .iter()
            .any(|s| s.choice().script == script_id)
        {
            c.session_event(SessionEvent::Leave);
            return Err(format!("Named AI {name} did not reach the skirmish"));
        }
        let res = sample_session(
            session,
            options.ticks,
            Some(name),
            &mut sample.logs,
            has_presentation.then_some(&mut sample.diagnostics),
        );
        c.session_event(SessionEvent::Leave);
        tick_failure = res.err().map(|why| format!("Named AI {name}: {why}"));
    }
    let art_errors = sample
        .diagnostics
        .iter()
        .filter(|diag| diag.art.severity == ArtSeverity::Error)
        .map(ToString::to_string);
    let errors: Vec<_> = tick_failure.into_iter().chain(art_errors).collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(VisitStep::Keep(sample))
}

fn sample_session(
    session: &mut Session,
    ticks: u32,
    named_ai: Option<&str>,
    logs: &mut Vec<String>,
    diagnostics: Option<&mut Vec<CheckDiagnostic>>,
) -> Result<(), String> {
    session
        .play
        .capture_script_logs(MAX_SAMPLE_LOGS.saturating_sub(logs.len()));
    let result = sample_ticks(session, ticks);
    logs.extend(session.play.take_captured_script_logs());
    // Loader diagnostics persist for the session. Read them once alongside any
    // live errors, before Leave tears down this primary or named-AI game.
    if let Some(diagnostics) = diagnostics {
        diagnostics.extend(session.art_diagnostics().map(|art| CheckDiagnostic {
            named_ai: named_ai.map(str::to_owned),
            art,
        }));
    }
    result
}

fn sample_ticks(session: &mut Session, ticks: u32) -> Result<(), String> {
    for tick in 1..=ticks {
        if session.play.game.outcome().is_some() {
            break;
        }
        session.step();
        // A guarded tick can stop play without ending the match. Keep the
        // underlying error private, as it may include installed game data.
        if session.play.failed.is_some() {
            return Err(format!(
                "Simulation failed at tick {tick}. Check the rules and map."
            ));
        }
        if let Some((house, fault)) = session.play.game.lua_faults().next() {
            let fault = fault_text(
                fault,
                session.play.game.lua_fault_location(house).as_deref(),
            );
            return Err(format!("Lua AI: {fault}"));
        }
        if let Some((index, at, fault)) = session.play.game.gameplay_faults().next() {
            let fault = fault_text(
                fault,
                session.play.game.gameplay_fault_location(index).as_deref(),
            );
            let source = session
                .play
                .script_sources
                .get(index - 1)
                .map(|(name, local)| format!("{name} / script {local}: "))
                .unwrap_or_default();
            let detail = session
                .play
                .game
                .gameplay_fault_detail(index)
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            return Err(format!(
                "{source}Gameplay script {index} at tick {at}: {fault}{detail}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{
        client::generation_tests::files_with_rules,
        mod_package::tests::{tiny, zip},
    };
    use serde_json::json;

    // spec: S-0009, S-0412. A base vehicle keeps both seats in the game.
    const BASE: &str = "[General]\nBaseUnit=Cart\n[VehicleTypes]\n0=Cart\n[Cart]\nOwner=East,West\nStrength=50\nCost=100\n[MultiplayerDialogSettings]\nBases=yes\n";

    fn client() -> Client {
        let mut c = Client::new();
        c.resize((960, 600));
        c.mount(files_with_rules(BASE));
        finish(&mut c);
        c
    }

    fn package(files: &[(&str, &[u8])]) -> Arc<ModPackage> {
        Arc::new(ModPackage::parse(&zip(files)).unwrap())
    }

    fn tileset(name: &str, bindings: serde_json::Value) -> Arc<ModPackage> {
        let manifest =
            json!({"schema":1,"name":name,"client_only":true,"tilesets":"tilesets.json"});
        let mut tiles = bindings;
        tiles["schema"] = json!(1);
        tiles["biomes"] = json!([{"id":"ash","name":name}]);
        package(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("tilesets.json", tiles.to_string().as_bytes()),
        ])
    }

    fn sample(files_in_zip: &[(&str, &[u8])]) -> Result<Vec<Sample>, String> {
        let package = ModPackage::parse(&zip(files_in_zip)).unwrap();
        let mut c = client();
        let report = Selection::resolve(&ModLibrary::single(Arc::new(package)))?.run(
            &mut c,
            Options {
                countries: Some(["West", "East"]),
                ..Options::default()
            },
        )?;
        assert!(c.idle_menu() && c.active_mod().is_none());
        Ok(report.samples)
    }

    fn patch(name: &str, sim: serde_json::Value) -> Arc<ModPackage> {
        let manifest = json!({"schema":1,"name":name,"rules":["p.jsonc"]});
        let rules = json!({"schema":1,"mode":"patch","sim":sim});
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("p.jsonc", rules.to_string().as_bytes()),
            ]))
            .unwrap(),
        )
    }

    #[test]
    fn explanations_identify_same_named_templates_from_distinct_providers() {
        let mut library = ModLibrary::default();
        for (id, money) in [("early", 5000), ("late", 7000)] {
            let manifest = json!({"schema":1,"id":id,"name":id,"version":"1",
                "exports":{"rules":[{"name":"setup","file":"setup.jsonc"}]}});
            let patch =
                json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":money}}}});
            library
                .add(Arc::new(
                    ModPackage::parse(&zip(&[
                        ("mod.json", manifest.to_string().as_bytes()),
                        ("setup.jsonc", patch.to_string().as_bytes()),
                    ]))
                    .unwrap(),
                ))
                .unwrap();
        }
        let manifest = json!({"schema":1,"name":"Combined",
            "dependencies":[{"id":"early","version":"1"},{"id":"late","version":"1"}],
            "imports":{"rules":[{"from":"early","name":"setup"},{"from":"late","name":"setup"}]}});
        library
            .add(Arc::new(
                ModPackage::parse(&zip(&[("mod.json", manifest.to_string().as_bytes())])).unwrap(),
            ))
            .unwrap();
        let selection = Selection::resolve(&library).unwrap();
        let explanations = selection
            .explain_with(&mut client(), "sim.general.economy.money")
            .unwrap();
        let explanation = json!(explanations[0]);
        assert_eq!(explanation["history"][0]["layer"], "early:setup");
        assert_eq!(explanation["history"][1]["layer"], "late:setup");
        assert_eq!(explanation["value"], 7000);
    }

    #[test]
    fn checks_and_explanations_agree_in_both_load_orders() {
        // spec: S-0412, S-0404. Observe both the option and actual house balances.
        let money = |name, n| {
            patch(
                name,
                json!({"general":{"economy":{
                    "money":n, "min_money":1000, "max_money":20000, "money_increment":500
                }}}),
            )
        };
        let mut library = ModLibrary::single(money("Low", 5000));
        library.add(money("High", 7000)).unwrap();
        let mut hashes = Vec::new();
        for (first, last, expected) in [("Low", "High", 7000), ("High", "Low", 5000)] {
            let mods = Selection::resolve(&library).unwrap();
            assert_eq!(mods.names(), [first, last]);
            let mut c = client();
            let query = "sim.general.economy.money";
            let explanations = mods.explain_with(&mut c, query).unwrap();
            assert!(c.idle_menu() && c.active_mod().is_none());
            let explanation = json!(explanations[0]);
            assert_eq!(explanation["value"], expected);
            assert_eq!(
                explanation["history"][0]["layer"],
                format!("{first} - Rules 1 p.jsonc")
            );
            assert_eq!(explanation["history"][0]["effective"], false);
            assert_eq!(
                explanation["history"][1]["layer"],
                format!("{last} - Rules 1 p.jsonc")
            );
            assert_eq!(explanation["history"][1]["effective"], true);
            let options = Options {
                seed: u32::MAX,
                ticks: 3,
                countries: Some(["West", "East"]),
            };
            let samples = mods.run(&mut c, options).unwrap().samples;
            assert_eq!(samples[0].seed, u32::MAX);
            assert_eq!(samples[0].ticks, 3);
            assert_eq!(samples[0].credits_setting, expected);
            assert_eq!(samples[0].starting_credits, [expected; 2]);
            assert_eq!(samples[0].rules_hash, explanation["rules_hash"]);
            assert_eq!(samples[0].target.map, explanation["map"]);
            hashes.push(samples[0].rules_hash.clone());
            assert!(c.idle_menu() && c.active_mod().is_none());
            library.entries.swap(0, 1);
        }
        assert_ne!(hashes[0], hashes[1]);
    }

    #[test]
    fn explains_a_field_removed_with_its_parent_and_then_restored() {
        let beach = |name, value| patch(name, json!({"land_types":{"beach":value}}));
        let query = "sim.land_types.beach.track";
        let mut library = ModLibrary::single(beach("Initial", json!({"track":"90%"})));
        library.add(beach("Clear", json!(null))).unwrap();
        let explain = |library: &ModLibrary| {
            let mods = Selection::resolve(library).unwrap();
            json!(mods.explain_with(&mut client(), query).unwrap()[0])
        };
        let removed = explain(&library);
        assert!(removed["value"].is_null());
        assert_eq!(removed["history"][1]["action"], "removed");
        assert_eq!(removed["history"][1]["effective"], true);
        library
            .add(beach("Restore", json!({"track":"88%"})))
            .unwrap();
        let restored = explain(&library);
        assert_eq!(restored["value"], "88%");
        assert_eq!(restored["history"][0]["value"], "90%");
        assert_eq!(restored["history"][1]["action"], "removed");
        assert_eq!(restored["history"][1]["effective"], false);
        assert_eq!(restored["history"][2]["effective"], true);
    }

    #[test]
    fn explains_dotted_ids_and_field_removals_without_dumping_sections() {
        let mut library = ModLibrary::single(patch(
            "Copy",
            json!({
                "vehicles":{"New.Cart":{"$copy":"Cart","sight":8}}
            }),
        ));
        library
            .add(patch(
                "Clear",
                json!({"vehicles":{"New.Cart":{"sight":null}}}),
            ))
            .unwrap();
        let mods = Selection::resolve(&library).unwrap();
        let explain = |query| mods.explain_with(&mut client(), query);
        let answers = explain("sim.vehicles.New.Cart.sight").unwrap();
        let removed = json!(answers[0]);
        assert_eq!(
            removed["path"],
            json!(["sim", "vehicles", "New.Cart", "sight"])
        );
        assert!(removed["value"].is_null());
        let last = removed["history"].as_array().unwrap().last().unwrap();
        assert_eq!(last["action"], "removed");
        assert_eq!(last["effective"], true);
        assert!(last["layer"].as_str().unwrap().starts_with("Clear"));
        let inherited = explain("sim.vehicles.New.Cart.cost").unwrap();
        assert_eq!(json!(inherited[0])["value"], 100);
        let base = explain("sim.vehicles.Cart.cost").unwrap();
        assert_eq!(
            json!(base[0])["history"],
            json!([{"layer": "Base game or map", "action": "base", "effective": true, "value": 100}])
        );
        for query in [
            "sim.vehicles.New.Cart",
            "sim.vehicles.New.Cart.oops",
            "sim.",
            "types.vehicles.Cart",
        ] {
            assert!(explain(query).is_err(), "{query}");
        }
    }

    #[test]
    fn a_late_timer_is_idle_in_the_default_sample_and_faults_on_request() {
        let zip = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Late","scripts":[{"file":"late.lua","every":91}]}"#,
            ),
            ("late.lua", b"missing()"),
        ]);
        let mut library =
            ModLibrary::single(patch("Base", json!({"vehicles":{"Cart":{"sight":8}}})));
        library
            .add(Arc::new(ModPackage::parse(&zip).unwrap()))
            .unwrap();
        let selection = Selection::resolve(&library).unwrap();
        let mut c = client();
        let short = selection.run(&mut c, Options::default()).unwrap();
        assert_eq!(short.samples[0].script_activations, [0]);
        let error = selection
            .run(
                &mut c,
                Options {
                    ticks: 91,
                    ..Options::default()
                },
            )
            .unwrap_err();
        assert!(
            error.contains("Late / script 1") && error.contains("at tick 91"),
            "{error}"
        );
    }

    #[test]
    fn merged_lists_sample_only_the_last_map_or_design_of_each_title() {
        let mut library = ModLibrary::default();
        let mut expected = String::new();
        for (name, title, pixel) in [("First", "Quartz", 10), ("Last", "quartz", 20)] {
            let mut map = tiny();
            map.preview = Some(vec![pixel; 12]);
            let text = map.text();
            expected = content_hash(text.as_bytes());
            let manifest = json!({"schema":1, "name":name,
                "maps":[{"name":title,"file":"a.map"}],
                "generators":[{"name":title,"file":"a.lua"}]});
            let script = if pixel == 10 {
                "return"
            } else {
                "map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"
            };
            library
                .add(Arc::new(
                    ModPackage::parse(&zip(&[
                        ("mod.json", manifest.to_string().as_bytes()),
                        ("a.map", text.as_bytes()),
                        ("a.lua", script.as_bytes()),
                    ]))
                    .unwrap(),
                ))
                .unwrap();
        }
        let mods = Selection::resolve(&library).unwrap();
        assert_eq!(mods.notices().len(), 2);
        let result = mods
            .run(
                &mut client(),
                Options {
                    ticks: 1,
                    ..Options::default()
                },
            )
            .unwrap()
            .samples;
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].target.map, expected);
        assert_eq!(result[1].target.source, "generators");
        let matches = mods
            .explain_with(&mut client(), "sim.vehicles.Cart.cost")
            .unwrap();
        assert_eq!(matches.len(), 2);
        for (e, s) in matches.iter().zip(result) {
            assert_eq!(json!(e)["map"], s.target.map);
            assert_eq!(json!(e)["rules_hash"], s.rules_hash);
        }
    }

    #[test]
    fn a_failed_tick_cannot_pass_as_a_short_match() {
        let mut c = client();
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        let session = c.session.as_mut().unwrap();
        session.play.failed = Some("private failure detail".into());
        let error = sample_ticks(session, 90).unwrap_err();
        assert!(error.contains("Simulation failed"), "{error}");
        assert!(!error.contains("private"));
    }

    #[test]
    fn option_defaults_reach_the_checked_generators_and_all_skirmishes() {
        let samples = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Tide","options":[
                {"type":"bool","key":"waves","label":"Enable waves","default":true},
                {"type":"int","key":"count","label":"Count","min":-9,"max":9,"step":3,"default":-3},
                {"type":"enum","key":"sky","label":"Sky","choices":[{"id":"dry","label":"Sun"},{"id":"wet","label":"Rain"}],"default":"wet"}
            ],"generators":[{"name":"Bay","file":"bay.lua"}],
            "scripts":[{"file":"game.lua","events":["start"]}]}"#),
            ("bay.lua",br#"map.require_version(1)
                local o=map.options
                if not o.waves or o.count~=-3 or o.sky~="wet" then missing() end
                for _,p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"#),
            ("game.lua",br#"local o=game.options
                if not o.waves or o.count~=-3 or o.sky~="wet" then missing() end"#),
        ]).unwrap();
        assert_eq!(samples.len(), 2);
        for sample in samples {
            assert_eq!(sample.script_activations, [1]);
        }
    }

    #[test]
    fn checks_each_map_and_each_design_in_manifest_order() {
        let manifest = json!({"schema":1,"name":"Sound",
            "maps":[{"name":"Quartz","file":"a.map"},{"name":"Amber","file":"b.map"}],
            "generators":[{"name":"Bay","file":"a.lua"},{"name":"Inlet","file":"b.lua"}]});
        let a = tiny().text();
        let mut b = tiny();
        b.preview = Some(vec![40; 12]);
        let b = b.text();
        let samples = sample(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("a.map", a.as_bytes()),
            ("b.map", b.as_bytes()),
            ("a.lua", include_bytes!("../../examples/signal_reach/content/crosscurrent.lua")),
            ("b.lua", b"map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
        ]).unwrap();
        assert_eq!(samples.len(), 4);
        assert_eq!(samples[0].target.map, content_hash(a.as_bytes()));
        assert_eq!(samples[1].target.map, content_hash(b.as_bytes()));
        assert_ne!(samples[2].target.map, samples[3].target.map);
        assert_eq!(samples[3].target.source, "generators");
        assert_eq!(samples[3].target.index, 2);
        assert!(samples.iter().all(|s| s.seed == 193 && !s.lua));
    }

    #[test]
    fn empty_seats_and_skipped_package_art_need_attention() {
        let why = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Empty","rules":["r.jsonc"]}"#),
            ("r.jsonc", br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"bases":false,"min_unit_count":0,"unit_count":0}}}}"#),
        ]).unwrap_err();
        assert!(why.contains("no starting units"), "{why}");

        let why = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Art","art":"glasnost-art/pack.json"}"#,
            ),
            (
                "glasnost-art/pack.json",
                br#"{"version":1,"entries":[{"model":"Cart","file":"a.obj"}]}"#,
            ),
            ("glasnost-art/a.obj", b"mtllib missing.mtl"),
        ])
        .unwrap_err();
        assert!(why.contains("glasnost-art entry 1"), "{why}");
    }

    #[test]
    fn gameplay_programs_are_counted_separately_and_reach_live_units() {
        let report = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Tide","scripts":[
                {"file":"a.lua","events":["start"],"units":true},
                {"file":"b.lua","every":1,"units":true}]}"#,
            ),
            ("a.lua", b"unit.set_health(game.units[1], 40)"),
            ("b.lua", b"if game.units[1].health ~= 40 then missing() end"),
        ])
        .unwrap();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].scripts, 2);
        assert_eq!(report[0].script_activations, [1, 90]);
        assert_eq!(report[0].starting_buildings, [0, 0]);
        assert_eq!(report[0].rules_hash.len(), 64);
        assert!(!report[0].lua);
        assert_eq!(report[0].ticks, 90);
    }

    #[test]
    fn a_valid_archive_can_fail_during_preview_or_play() {
        for (field, input, expected) in [
            (json!({"ai":"a.lua"}), "memory.x = {}", "Lua AI"),
            (
                json!({"scripts":[{"file":"a.lua","events":["start"],"every":1}]}),
                "missing()",
                "Gameplay script 1 at tick 0: Lua runtime error at line 1",
            ),
            (
                json!({"scripts":[{"file":"a.lua","every":90}]}),
                "missing()",
                "Gameplay script 1 at tick 90: Lua runtime error at line 1",
            ),
            (
                json!({"generators":[{"name":"Bay","file":"a.lua"}]}),
                "return",
                "Mod Bay",
            ),
        ] {
            let mut manifest = field;
            manifest["schema"] = json!(1);
            manifest["name"] = json!("Sound");
            let why = sample(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("a.lua", input.as_bytes()),
            ])
            .unwrap_err();
            assert!(why.contains(expected), "{why}");
        }
    }

    #[test]
    fn shared_module_runs_in_every_host_and_reports_the_original_failing_line() {
        let manifest = json!({
            "schema":1, "name":"Consumer",
            "dependencies":[{"id":"base","version":"1"}],
            "imports":{"modules":[{"from":"base","name":"tools.probe","as":"probe"}]},
            "ai":"ai.lua", "ais":[{"name":"Sidekick","file":"side.lua"}],
            "scripts":[{"file":"first.lua","events":["start"]},{"file":"second.lua","events":["start"],"api_version":2}],
            "generators":[{"name":"Bay","file":"bay.lua"}]
        });
        let consumer = Arc::new(ModPackage::parse(&zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("ai.lua", b"local f = require('probe') f('legacy')"),
            ("side.lua", b"local f = require('probe') f('named')"),
            ("first.lua", b"local f = require('probe') f('first')"),
            ("second.lua", b"local f = require('probe') f('second')"),
            ("bay.lua", b"map.require_version(1) local f = require('probe') f('design') for _,p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
        ])).unwrap());
        let check = |fail: &str| {
            let module = format!(
                r#"return function(role)
                    if role == '{fail}' then
                        missing()
                    end
                    if map then
                        if not map.options.enabled then missing() end
                        map.log(role)
                    else
                        if (role == 'first' or role == 'second') and not game.options.enabled then
                            missing()
                        end
                        game.log(role)
                    end
                end"#
            );
            let provider = ModPackage::parse(&zip(&[
                (
                    "mod.json",
                    br#"{"schema":1,"id":"base","name":"Library","version":"1",
                    "options":[{"type":"bool","key":"enabled","label":"Enable","default":true}],
                    "modules":[{"name":"tools.probe","file":"probe.lua"}],
                    "exports":{"modules":["tools.probe"]}}"#,
                ),
                ("probe.lua", module.as_bytes()),
            ]))
            .unwrap();
            let mut library = ModLibrary::single(Arc::new(provider));
            library.add(consumer.clone()).unwrap();
            Selection::resolve(&library).unwrap().run(
                &mut client(),
                Options {
                    ticks: 20,
                    ..Options::default()
                },
            )
        };
        let samples = check("none").unwrap().samples;
        assert_eq!(samples.len(), 2);
        for role in ["legacy", "named", "first", "second", "design"] {
            assert!(
                samples[1].logs.iter().any(|line| line.ends_with(role)),
                "{role}"
            );
        }
        for (role, label) in [
            ("legacy", "Lua AI"),
            ("named", "Sidekick"),
            ("second", "Gameplay script 2"),
            ("design", "Bay"),
        ] {
            let err = check(role).unwrap_err();
            assert!(
                err.contains(label) && err.contains("base:tools.probe line 3"),
                "{err}"
            );
        }
    }

    #[test]
    fn check_rejects_mismatched_target_game_and_exposes_metadata() {
        let free_only = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Free Pack Mod","id":"fp-mod","version":"1.0.0","target_game":"free","rules":["p.jsonc"]}"#,
            ),
            (
                "p.jsonc",
                br#"{"schema":1,"mode":"patch","sim":{"vehicles":{"Cart":{"sight":8}}}}"#,
            ),
        ]);
        let pkg = Arc::new(ModPackage::parse(&free_only).unwrap());
        let selection = Selection::resolve(&ModLibrary::single(pkg)).unwrap();
        let meta = selection.metadata().unwrap();
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].name, "Free Pack Mod");
        assert_eq!(meta[0].metadata.id.as_deref(), Some("fp-mod"));
        assert_eq!(meta[0].metadata.version.as_deref(), Some("1.0.0"));
        assert_eq!(
            meta[0].metadata.target_game,
            crate::game::mod_package::TargetGame::Free
        );

        // Synthetic client() install is Yuri's Revenge, so a Free Pack mod is refused.
        let mut c = client();
        let err = selection.run(&mut c, Options::default()).unwrap_err();
        assert!(
            err.contains("Free Pack Mod targets Free Pack, not Yuri's Revenge."),
            "{err}"
        );
        assert!(c.idle_menu() && c.active_mod().is_none());

        // A legacy mod with no metadata returns None from Selection::metadata().
        let legacy = Selection::resolve(&ModLibrary::single(patch(
            "Plain",
            json!({"vehicles":{"Cart":{"sight":8}}}),
        )))
        .unwrap();
        assert!(legacy.metadata().is_none());
    }

    #[test]
    fn check_exercises_every_declared_named_ai_and_preserves_legacy_json() {
        // Legacy mod without `ais` omits `named_ais` from JSON output.
        let legacy = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Legacy","ai":"a.lua"}"#),
            ("a.lua", b"memory.n = (memory.n or 0) + 1"),
        ])
        .unwrap();
        assert!(legacy[0].lua);
        assert!(legacy[0].named_ais.is_empty());
        assert!(json!(legacy[0]).get("named_ais").is_none());

        // Multiple named AIs (with a generator as well): all pass and are listed.
        let multi = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Duo","ais":[{"name":"Alpha","file":"a.lua"},{"name":"Beta","file":"b.lua"}],"generators":[{"name":"Bay","file":"g.lua"}]}"#,
            ),
            ("a.lua", b"memory.tag = 'a'"),
            ("b.lua", b"memory.tag = 'b'"),
            (
                "g.lua",
                b"map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end",
            ),
        ])
        .unwrap();
        assert_eq!(multi.len(), 2);
        assert!(
            multi
                .iter()
                .all(|s| s.lua && s.named_ais == ["Alpha", "Beta"])
        );

        // Runtime fault in `ais[1]` (second named AI) is caught by `mod_tool check`.
        let err_second = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"SecondFault","ais":[{"name":"Good","file":"ok.lua"},{"name":"Broken","file":"bad.lua"}]}"#,
            ),
            ("ok.lua", b"memory.ok = 1"),
            ("bad.lua", b"memory.bad = {}"),
        ])
        .unwrap_err();
        assert!(
            err_second.contains("Broken") && err_second.contains("Lua AI"),
            "{err_second}"
        );

        // Runtime fault in `ais[0]` is ALSO caught when legacy `ai` is present alongside `ais`.
        let err_alongside = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Both","ai":"legacy.lua","ais":[{"name":"Sidekick","file":"bad.lua"}]}"#,
            ),
            ("legacy.lua", b"memory.ok = 1"),
            ("bad.lua", b"missing()"),
        ])
        .unwrap_err();
        assert!(
            err_alongside.contains("Sidekick") && err_alongside.contains("Lua AI"),
            "{err_alongside}"
        );
    }

    #[test]
    fn check_surfaces_logs_only_when_non_empty_and_accepts_unpacked_mod_dir() {
        // Silent mod omits `logs` from serialized JSON.
        let silent = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Quiet","ai":"a.lua"}"#),
            ("a.lua", b"memory.n = (memory.n or 0) + 1"),
        ])
        .unwrap();
        assert!(silent[0].logs.is_empty());
        assert!(json!(silent[0]).get("logs").is_none());

        // Loud unpacked mod folder (`ModInput::Dir`) emits gameplay, AI, and mapgen logs.
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("loud_mod");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("mod.json"),
            json!({
                "schema": 1,
                "name": "LoudDir",
                "ai": "ai.lua",
                "scripts": [{"file": "gp.lua", "events": ["start"]}],
                "generators": [{"name": "Bay", "file": "gen.lua"}]
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("ai.lua"),
            "if not memory.seen then memory.seen = true game.log('ai-ready') end",
        )
        .unwrap();
        std::fs::write(dir.join("gp.lua"), "game.log('gp-start')").unwrap();
        std::fs::write(
            dir.join("gen.lua"),
            "map.require_version(1) map.log('gen-ring') for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end",
        )
        .unwrap();

        let selection = Selection::read_inputs(&[ModInput::Dir(dir)]).unwrap();
        let samples = selection
            .run(
                &mut client(),
                Options {
                    countries: Some(["West", "East"]),
                    ticks: 20,
                    ..Options::default()
                },
            )
            .unwrap()
            .samples;
        assert_eq!(samples.len(), 2);
        // Sample 0: installed map with gameplay + AI logs.
        let s0 = json!(samples[0]);
        let logs0: Vec<&str> = s0["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(logs0.iter().any(|l| l.contains("gp-start")), "{logs0:?}");
        assert!(logs0.iter().any(|l| l.contains("ai-ready")), "{logs0:?}");
        // Sample 1: generator preview includes mapgen log + gameplay + AI logs.
        let s1 = json!(samples[1]);
        let logs1: Vec<&str> = s1["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(logs1.iter().any(|l| l.contains("gen-ring")), "{logs1:?}");
        assert!(logs1.iter().any(|l| l.contains("gp-start")), "{logs1:?}");
    }

    #[test]
    fn mod_action_packages_require_a_matching_listener_and_valid_tree() {
        let manifest = json!({
            "schema": 1, "name": "Field Survey", "rules": ["survey.jsonc"],
            "scripts": [{"file":"survey.lua","events":["mod_action"]}]
        });
        let mut rules = json!({
            "schema":1,"mode":"patch","sim":{"general":{"mod_actions":{
                "resources":[{"id":"ink","label":"Ink","cap":5}],
                "actions":[
                    {"id":"chart","label":"Chart","kind":"doctrine","target":"none",
                     "effect":{"grant":{"id":"ink","amount":2}}},
                    {"id":"report","label":"Report","kind":"ability","target":"none",
                     "requires":["chart"],"cost":{"resource":{"id":"ink","amount":1}},
                     "effect":"custom"}
                ]
            }}}
        });
        let run = |manifest: &serde_json::Value, rules: &serde_json::Value| {
            sample(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("survey.jsonc", rules.to_string().as_bytes()),
                ("survey.lua", b"game.notify(game.events[1].action_id)"),
            ])
        };
        let report = run(&manifest, &rules).unwrap();
        assert_eq!(report[0].scripts, 1);
        assert_eq!(report[0].script_activations, [0]);
        let mut wrong = manifest.clone();
        wrong["scripts"][0]["events"][0] = json!("entered");
        let err = run(&wrong, &rules).unwrap_err();
        assert!(err.contains("mod_action"), "{err}");
        rules["sim"]["general"]["mod_actions"]["actions"][1]["requires"] = json!(["absent"]);
        let err = run(&manifest, &rules).unwrap_err();
        assert!(err.contains("mod_actions"), "{err}");
    }

    #[test]
    fn animation_fallbacks_warn_and_all_invalid_entries_fail_in_primary_and_named_games() {
        let ai = package(&[
            ("mod.json", br#"{"schema":1,"name":"Players","ai":"main.lua","ais":[{"name":"Scout","file":"scout.lua"}]}"#),
            ("main.lua", b"memory.n = 1"),
            ("scout.lua", b"memory.n = 2"),
        ]);
        let (doc, data) = crate::art::tests::triangle(2);
        let glb = crate::art::tests::glb(doc, data);
        let obj = b"v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
        for (file, bytes, reason) in [
            ("cart.glb", glb.as_slice(), "clip not found"),
            ("cart.obj", obj.as_slice(), "unsupported on OBJ"),
        ] {
            // The unique suffix is beyond the menu's 36-character label limit.
            let missing = |i: usize| format!("MissingVehicleFromSyntheticCheckerFixture{i}");
            let check = |invalid: usize| {
                let mut entries =
                    vec![json!({"model":"Cart","file":file,"animations":{"idle":"absent"}})];
                entries.extend((1..=invalid).map(|i| json!({"model":missing(i),"file":file})));
                let manifest = json!({"version":2,"entries":entries});
                let art = package(&[
                    ("mod.json", br#"{"schema":1,"name":"Models","client_only":true,"art":"glasnost-art/pack.json"}"#),
                    ("glasnost-art/pack.json", manifest.to_string().as_bytes()),
                    (&format!("glasnost-art/{file}"), bytes),
                ]);
                let mut library = ModLibrary::single(ai.clone());
                library.add(art).unwrap();
                Selection::resolve(&library).unwrap().run(
                    &mut client(),
                    Options {
                        ticks: 1,
                        ..Options::default()
                    },
                )
            };
            let report = check(0).unwrap();
            let diagnostics = &report.samples[0].diagnostics;
            assert_eq!(diagnostics.len(), 2);
            assert_eq!(diagnostics[0].named_ai, None);
            assert_eq!(diagnostics[1].named_ai.as_deref(), Some("Scout"));
            for d in diagnostics {
                assert_eq!(d.art.severity, ArtSeverity::Warning);
                assert_eq!(d.art.entry, Some(1));
                assert_eq!(d.art.provider.as_deref(), Some("Models"));
                assert!(d.art.message.contains(reason));
            }
            let serialized = json!(report);
            assert_eq!(
                serialized["matches"][0]["diagnostics"][1]["severity"],
                "warning"
            );
            assert!(serialized.get("tileset_coverage").is_none());

            let error = check(30).unwrap_err();
            assert_eq!(error.lines().count(), 60, "{error}");
            for i in 1..=30 {
                let entry = format!("Models: glasnost-art entry {} skipped", i + 1);
                assert_eq!(error.matches(&entry).count(), 2, "{error}");
                assert_eq!(
                    error.matches(&format!("Named AI Scout: {entry}")).count(),
                    1
                );
                assert_eq!(
                    error
                        .matches(&format!("model {}, {file}", missing(i)))
                        .count(),
                    2
                );
            }
        }
    }

    #[test]
    fn imported_sheet_reaches_checker_and_skirmish_sessions() {
        fn start(c: &mut Client) -> bool {
            c.setup_press(SetupHit::Start_);
            finish(c);
            let session = c.session.as_ref().unwrap();
            let hd = session
                .loaded
                .live
                .as_ref()
                .unwrap()
                .has_hd_vehicle_effect();
            c.session_event(SessionEvent::Leave);
            hd
        }

        let library = crate::game::mod_package::tests::libraries::chain(b"return {n=7}");
        let selection = Selection::resolve(&library).unwrap();
        let mut c = client();
        let checked = selection.visit(&mut c, |c, _| Ok(start(c))).unwrap();
        assert_eq!(checked, [true, true]);

        c.open_mod_manager(library);
        c.apply_mods();
        finish(&mut c);
        c.menu_press(MenuHit::Skirmish);
        assert!(start(&mut c));
    }

    #[test]
    fn interleaved_cosmetics_warn_and_keep_checker_and_match_order_distinct() {
        fn names(name: &str, cosmetic: bool) -> Arc<ModPackage> {
            let manifest =
                json!({"schema":1,"name":name,"client_only":cosmetic,"strings":"strings.json"});
            let strings = json!({"schema":1,"countries":{"East":name}});
            package(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("strings.json", strings.to_string().as_bytes()),
            ])
        }

        fn winner(c: &mut Client) -> String {
            c.setup_press(SetupHit::Start_);
            finish(c);
            let session = c.session.as_ref().unwrap();
            let name = session
                .strings
                .as_ref()
                .unwrap()
                .find_country("East")
                .unwrap()
                .to_owned();
            c.session_event(SessionEvent::Leave);
            name
        }

        let mut library = ModLibrary::single(names("Cosmetic", true));
        library.add(names("Shared", false)).unwrap();
        let selection = Selection::resolve(&library).unwrap();
        let hint = "Move client-only cosmetics to the end";
        assert_eq!(selection.names(), ["Cosmetic", "Shared"]);
        assert_eq!(
            selection
                .notices()
                .iter()
                .filter(|n| n.contains(hint))
                .count(),
            1
        );
        let mut c = client();
        let checked = selection.visit(&mut c, |c, _| Ok(winner(c))).unwrap();
        assert_eq!(checked, ["Shared"]);

        c.open_mod_manager(library.clone());
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains(hint), "{text}");
        c.apply_mods();
        finish(&mut c);
        c.menu_press(MenuHit::Skirmish);
        assert_eq!(winner(&mut c), "Cosmetic");

        assert!(library.sort_by_dependencies().unwrap());
        let sorted = Selection::resolve(&library).unwrap();
        assert_eq!(sorted.names(), ["Shared", "Cosmetic"]);
        assert!(!sorted.notices().iter().any(|n| n.contains(hint)));
    }

    #[test]
    fn hash_shaped_map_labels_win_on_default_and_extra_installed_rows() {
        use crate::game::client::generation_tests::files_with_titles;

        const LABEL: &str = "map-0000000000000000";
        for (row, first, last) in [(0, LABEL, None), (1, "North", Some(LABEL))] {
            let mut c = Client::new();
            c.resize((960, 600));
            c.mount(files_with_titles(BASE, false, first, last));
            finish(&mut c);
            let hash = &c.install.as_ref().unwrap().map_hashes[row];
            assert_ne!(hash, LABEL);
            let mut bindings = json!({"map_bindings":{"MAP-0000000000000000":"ash"}});
            if row == 0 {
                // Same provider and slug, but the hash loses to the label.
                // Leave this out on the later row so only the label can trigger sampling.
                bindings["map_bindings"][hash] = json!("ash");
            }
            let library = ModLibrary::single(tileset("Ash", bindings));
            let report = Selection::resolve(&library)
                .unwrap()
                .run(
                    &mut c,
                    Options {
                        ticks: 1,
                        ..Options::default()
                    },
                )
                .unwrap();
            assert_eq!(report.samples.len(), row + 1);
            let entries = &report.tileset_coverage;
            assert_eq!(
                entries
                    .iter()
                    .filter(|e| e.status == BiomeCoverageStatus::Won)
                    .count(),
                1
            );
            let label = entries.iter().find(|e| e.binding_key == LABEL).unwrap();
            assert_eq!(label.status, BiomeCoverageStatus::Won);
            assert_eq!(label.binding_kind, "map_label");
            assert_eq!(label.row, Some(row));
            if row == 0 {
                let other = entries.iter().find(|e| e.binding_key != LABEL).unwrap();
                assert_eq!(other.status, BiomeCoverageStatus::Shadowed);
            }
        }
    }

    #[test]
    fn public_check_reports_tileset_providers_and_unmatched_once_with_full_logs() {
        let mut library = ModLibrary::single(tileset(
            "First",
            json!({
                "map_bindings":{"North":"ash","Unseen":"ash"}
            }),
        ));
        library.add(tileset("Last", json!({}))).unwrap();
        library
            .add(package(&[
                (
                    "mod.json",
                    br#"{"schema":1,"name":"Logs","scripts":[{"file":"log.lua","every":1}]}"#,
                ),
                ("log.lua", b"game.log('step')"),
            ]))
            .unwrap();
        let folder = tempfile::tempdir().unwrap();
        for file in files_with_rules(BASE) {
            let bytes =
                pollster::block_on(file.source.read_at(0, file.source.len() as usize)).unwrap();
            std::fs::write(folder.path().join(file.path), bytes).unwrap();
        }
        let report = Selection::resolve(&library)
            .unwrap()
            .check(folder.path().to_owned(), Options::default())
            .unwrap();
        assert_eq!(report.samples.len(), 1);
        assert_eq!(report.samples[0].logs.len(), MAX_SAMPLE_LOGS);
        assert!(report.samples[0].logs.iter().all(|l| l.contains("step")));
        let serialized = json!(report);
        let entries = serialized["tileset_coverage"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["status"], "won");
        assert_eq!(entries[0]["declaring_provider"], 0);
        assert_eq!(entries[0]["winning_provider"], 1);
        assert_eq!(entries[0]["binding_kind"], "map_label");
        assert_eq!(entries[0]["binding_key"], "north");
        assert_eq!(entries[0]["row"], 0);
        assert_eq!(entries[1]["status"], "unmatched");
        assert_eq!(entries[1]["binding_key"], "unseen");
        assert_eq!(entries[1]["reason"], "no_matching_map_or_generator");
        assert_eq!(serialized.to_string().matches("unseen").count(), 1);
    }

    #[test]
    fn generator_coverage_credits_only_the_winning_exact_or_alias_binding() {
        let design = package(&[
            ("mod.json", br#"{"schema":1,"name":"Maps","generators":[{"name":"River","file":"river.lua"}]}"#),
            ("river.lua", b"map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
        ]);
        for exact in [true, false] {
            let mut library = ModLibrary::single(tileset(
                "Alias",
                json!({"generator_bindings":{"river":"ash"}}),
            ));
            let bindings = if exact {
                json!({"generator_bindings":{"mod river":"ash"}})
            } else {
                json!({})
            };
            library.add(tileset("Exact", bindings)).unwrap();
            library.add(design.clone()).unwrap();
            let report = Selection::resolve(&library)
                .unwrap()
                .run(
                    &mut client(),
                    Options {
                        ticks: 1,
                        ..Options::default()
                    },
                )
                .unwrap();
            let entries = &report.tileset_coverage;
            let winners: Vec<_> = entries
                .iter()
                .filter(|e| e.status == BiomeCoverageStatus::Won)
                .collect();
            assert_eq!(winners.len(), 1, "{entries:?}");
            assert_eq!(
                winners[0].binding_key,
                if exact { "mod river" } else { "river" }
            );
            assert_eq!(winners[0].declaring_provider, usize::from(exact));
            assert_eq!(winners[0].winning_provider, Some(1));
            assert_eq!(winners[0].row, Some(1));
            if exact {
                assert_eq!(entries[0].binding_key, "river");
                assert_eq!(entries[0].status, BiomeCoverageStatus::Shadowed);
                assert_eq!(entries[0].reason, Some("superseded_by_binding"));
            }
        }
    }

    #[test]
    fn tileset_coverage_classification_obeys_strict_disjoint_precedence() {
        use glasnost_mapgen::BiomeSlug;
        let slug = |s: &str| BiomeSlug::parse(s).unwrap();

        let declared = vec![
            // 1. Won: provider 0 declared map_label binding, provider 1 overrode biome def.
            DeclaredBiomeBinding {
                declaring_provider: ProviderId::Package(0),
                biome_id: slug("ash"),
                kind: BiomeBindingKind::MapLabel,
                key: "north".into(),
                superseded_by_provider: None,
            },
            // 2. Shadowed (superseded_by_binding) AND also matched 2 unsampled rows.
            DeclaredBiomeBinding {
                declaring_provider: ProviderId::Package(0),
                biome_id: slug("ash"),
                kind: BiomeBindingKind::AutoApplyTheater,
                key: "temperate".into(),
                superseded_by_provider: None,
            },
            // 3. Shadowed (superseded_to_stock): provider 1 redefined biome without snow,
            //    so the sampled snow map resolved to stock (`trace == None`).
            DeclaredBiomeBinding {
                declaring_provider: ProviderId::Package(0),
                biome_id: slug("frost"),
                kind: BiomeBindingKind::AutoApplyTheater,
                key: "snow".into(),
                superseded_by_provider: Some(ProviderId::Package(1)),
            },
            // 4. BudgetSkipped: matched no sampled map, matched 1 unsampled urban map.
            DeclaredBiomeBinding {
                declaring_provider: ProviderId::Package(1),
                biome_id: slug("neon"),
                kind: BiomeBindingKind::AutoApplyTheater,
                key: "urban".into(),
                superseded_by_provider: None,
            },
            // 5. Unmatched: matched neither sampled nor unsampled maps.
            DeclaredBiomeBinding {
                declaring_provider: ProviderId::Package(1),
                biome_id: slug("crater"),
                kind: BiomeBindingKind::AutoApplyTheater,
                key: "lunar".into(),
                superseded_by_provider: None,
            },
        ];

        let sampled = vec![
            SampledMapMeta {
                hash: "map-0001".into(),
                label: "North".into(),
                theater: "temperate".into(),
                design_name: None,
                trace: Some(ResolvedBiomeTrace {
                    declaring_provider: Some(ProviderId::Package(0)),
                    final_biome_provider: ProviderId::Package(1),
                    binding_kind_and_key: (BiomeBindingKind::MapLabel, "north".into()),
                    biome_id: slug("ash"),
                    sampled_row: Some(0),
                }),
            },
            SampledMapMeta {
                hash: "map-0002".into(),
                label: "Tundra".into(),
                theater: "snow".into(),
                design_name: None,
                trace: None,
            },
        ];

        let unsampled = vec![
            (
                5,
                "map-0005".into(),
                "TempExtra1".into(),
                "temperate".into(),
            ),
            (
                6,
                "map-0006".into(),
                "TempExtra2".into(),
                "temperate".into(),
            ),
            (7, "map-0007".into(), "CityExtra".into(), "urban".into()),
        ];

        let out = classify_biome_coverage(&declared, &sampled, &unsampled);
        assert_eq!(out.len(), 5);

        assert_eq!(out[0].status, BiomeCoverageStatus::Won);
        assert_eq!(out[0].declaring_provider, 0);
        assert_eq!(out[0].winning_provider, Some(1));

        assert_eq!(out[1].status, BiomeCoverageStatus::Shadowed);
        assert_eq!(out[1].reason, Some("superseded_by_binding"));
        assert_eq!(out[1].also_matched_unsampled_rows, 2);

        assert_eq!(out[2].status, BiomeCoverageStatus::Shadowed);
        assert_eq!(out[2].reason, Some("superseded_to_stock"));
        assert_eq!(out[2].superseded_by_provider, Some(1));

        assert_eq!(out[3].status, BiomeCoverageStatus::BudgetSkipped);
        assert_eq!(out[3].also_matched_unsampled_rows, 1);

        assert_eq!(out[4].status, BiomeCoverageStatus::Unmatched);
        assert_eq!(out[4].also_matched_unsampled_rows, 0);

        // CheckModeGuard restores check_mode = false on exit.
        let mut c = client();
        assert!(!c.check_mode);
        {
            let guard = CheckModeGuard::enter(&mut c);
            assert!(guard.check_mode);
        }
        assert!(!c.check_mode);
    }

    #[test]
    fn custom_koth_game_mode_mod_passes_mod_tool_check_cleanly() {
        let manifest = json!({
            "schema": 1,
            "name": "KOTH Mode",
            "scripts": [{
                "file": "koth.lua",
                "events": ["start", "victory"],
                "every": 5,
                "units": true,
                "buildings": true,
                "houses": true,
                "override_victory": true
            }]
        });
        let script = r#"
            if game.tick == 0 then
                memory.scores = { [0] = 0, [1] = 0 }
                local r = game.rand_int(1, 10)
                memory.seed_roll = r
                local u = game.units[1]
                unit.set_tag(u, "captain", true)
                house.add_credits(0, 500)
                game.notify("KOTH active")
                return
            end
            local caps = game.units_with_tag("captain", true)
            if #caps == 1 then
                memory.scores[0] = memory.scores[0] + 1
                if memory.scores[0] >= 3 then
                    game.declare_winner(0)
                end
            end
        "#;
        let manifest = manifest.to_string();
        let files = [
            ("mod.json", manifest.as_bytes()),
            ("koth.lua", script.as_bytes()),
        ];
        let report = sample(&files).unwrap();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].scripts, 1);
        // start + 3 timer ticks (5, 10, 15) = 4 activations;
        // match ends early at tick 16 via declare_winner(0) well before 90 ticks.
        assert!(
            report[0].ticks < 90,
            "expected early KOTH finish: {:?}",
            report[0]
        );
        assert_eq!(report[0].script_activations, [4]);

        // A winning local biome must leave the shared Lua v2 match intact.
        let mut library = ModLibrary::single(package(&files));
        library
            .add(tileset("Ash", json!({"map_bindings":{"North":"ash"}})))
            .unwrap();
        let styled = Selection::resolve(&library)
            .unwrap()
            .run(
                &mut client(),
                Options {
                    countries: Some(["West", "East"]),
                    ..Options::default()
                },
            )
            .unwrap();
        assert_eq!(styled.tileset_coverage.len(), 1);
        assert_eq!(styled.tileset_coverage[0].status, BiomeCoverageStatus::Won);
        assert_eq!(styled.samples.len(), 1);
        let with_biome = &styled.samples[0];
        assert_eq!(with_biome.start, report[0].start);
        assert_eq!(with_biome.script_activations, report[0].script_activations);
        assert_eq!(with_biome.ticks, report[0].ticks);
        assert_eq!(with_biome.state, report[0].state);
    }

    fn tiny_3_starts_map() -> String {
        use glasnost_convert::map::synth::{MapText, Record, record_bytes};
        use glasnost_map::Footprint;

        let cells = Footprint::new(12, 12, [0, 0, 12, 12]).visiting_order(false);
        let records = cells
            .iter()
            .map(|p| Record {
                x: p.x as u16,
                y: p.y as u16,
                tile: 0,
                sub_tile: 0,
                level: 0,
                ice: 0,
            })
            .collect::<Vec<_>>();
        MapText {
            ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,12,12\nLocalSize=0,0,12,12\nTheater=TEMPERATE\n\
                [Waypoints]\n0=9010\n1=12012\n2=14015\n\
                [Header]\nNumberStartingPoints=3\nStartX=0\nStartY=0\nWidth=24\nHeight=24\n\
                Waypoint1=13,7\nWaypoint2=13,12\nWaypoint3=13,17\n\
                [Preview]\nSize=0,0,2,2\n"
                .into(),
            terrain: Some(record_bytes(&records)),
            preview: Some(vec![111; 12]),
            ..Default::default()
        }
        .text()
    }

    fn campaign_solo_scenario() -> String {
        json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 500},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 300, "ai": "Scout"}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9, "facing": 64},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14, "facing": 128}
            ],
            "waypoints": [{"id": "rally", "x": 11, "y": 10}],
            "zones": [{"id": "dock", "x1": 10, "y1": 10, "x2": 11, "y2": 11}]
        })
        .to_string()
    }

    fn campaign_coop_scenario() -> String {
        json!({
            "houses": [
                {"id": "alpha", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 750},
                {"id": "bravo", "role": "human", "country": "East", "team": 1, "start": 1, "credits": 750},
                {"id": "fort", "role": "ai", "country": "East", "team": 2, "start": 2, "credits": 1000, "ai": "Scout"}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "alpha", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "bravo", "x": 12, "y": 12, "facing": 64},
                {"kind": "unit", "type": "Cart", "owner": "fort", "x": 15, "y": 14, "facing": 192}
            ],
            "waypoints": [{"id": "drop", "x": 11, "y": 11}],
            "zones": [{"id": "gate", "x1": 10, "y1": 10, "x2": 11, "y2": 11}]
        })
        .to_string()
    }

    #[test]
    fn campaign_multi_mission_solo_and_coop_check_and_explain_isolate_controller() {
        let map_text = tiny_3_starts_map();
        let map_hash = content_hash(map_text.as_bytes());
        let manifest = json!({
            "schema": 1,
            "id": "frontline",
            "version": "1.0.0",
            "name": "Frontline Campaign",
            "rules": ["tune.jsonc"],
            "maps": [{"name": "Harbor", "file": "harbor.map"}],
            "ais": [{"name": "Scout", "file": "scout.lua"}],
            "scripts": [
                {"file": "ordinary.lua", "events": ["start"]},
                {
                    "file": "mission.lua",
                    "api_version": 2,
                    "hud": true,
                    "events": ["start"],
                    "every": 5,
                    "mission": true
                }
            ],
            "campaign": {
                "title": "story",
                "default_locale": "en",
                "locales": [
                    {"id": "en", "file": "en.json"},
                    {"id": "es", "file": "es.json"}
                ],
                "missions": [
                    {
                        "id": "bay",
                        "mode": "solo",
                        "map": "Harbor",
                        "scenario": "solo.json",
                        "title": "m1_title",
                        "intel": "m1_intel",
                        "objectives": [{"id": "hold", "text": "obj_hold"}],
                        "transmissions": [{"id": "found", "text": "tx_found"}]
                    },
                    {
                        "id": "crossing",
                        "mode": "coop",
                        "map": "Harbor",
                        "scenario": "coop.json",
                        "title": "m2_title",
                        "intel": "m2_intel",
                        "objectives": [{"id": "clear", "text": "obj_clear"}]
                    }
                ]
            }
        });
        let rules =
            json!({"schema": 1, "mode": "patch", "sim": {"vehicles": {"Cart": {"sight": 7}}}});
        let en = json!({
            "story": "Frontline",
            "m1_title": "Harbor Dawn",
            "m1_intel": "Hold the harbor.",
            "obj_hold": "Hold Harbor",
            "tx_found": "Scout report received.",
            "m2_title": "Twin Crossing",
            "m2_intel": "Advance together.",
            "obj_clear": "Clear Crossing"
        });
        let es = json!({
            "story": "Frente",
            "m1_title": "Alba"
        });
        let mission_lua = r#"
            if game.tick == 0 then
                game.log("mission:" .. game.mission.id)
                if game.mission.id == "bay" then
                    game.mission.objective("hold", "active")
                    game.mission.transmit("found", 30)
                else
                    game.mission.objective("clear", "active")
                end
            end
        "#;
        let pkg = package(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("tune.jsonc", rules.to_string().as_bytes()),
            ("harbor.map", map_text.as_bytes()),
            ("scout.lua", b"memory.n = (memory.n or 0) + 1"),
            ("ordinary.lua", b"game.log('ordinary-script')"),
            ("mission.lua", mission_lua.as_bytes()),
            ("en.json", en.to_string().as_bytes()),
            ("es.json", es.to_string().as_bytes()),
            ("solo.json", campaign_solo_scenario().as_bytes()),
            ("coop.json", campaign_coop_scenario().as_bytes()),
        ]);
        let selection = Selection::resolve(&ModLibrary::single(pkg)).unwrap();
        let campaigns = selection.campaigns().unwrap();
        assert_eq!(campaigns.len(), 1);
        assert_eq!(campaigns[0].owner_id, "frontline");
        assert_eq!(campaigns[0].mission_count, 2);
        assert_eq!(campaigns[0].solo_missions, 1);
        assert_eq!(campaigns[0].coop_missions, 1);
        assert_eq!(campaigns[0].locales, ["en", "es"]);

        let mut c = client();
        let opts = Options {
            countries: Some(["East", "West"]),
            seed: 42,
            ticks: 10,
        };
        // Default combined check runs BOTH mission samples FIRST (even on the same map),
        // then the ordinary skirmish sample.
        let combined = selection
            .run_with_options(
                &mut c,
                opts,
                CheckOptions {
                    missions_only: false,
                },
            )
            .unwrap();
        assert!(c.idle_menu() && c.active_mod().is_none());
        assert!(combined.warnings.is_empty(), "{:?}", combined.warnings);
        assert_eq!(combined.samples.len(), 3);

        let m1 = &combined.samples[0];
        let m2 = &combined.samples[1];
        let sk = &combined.samples[2];
        assert_eq!(m1.target.source, "mission");
        assert_eq!(m1.target.index, 1);
        assert_eq!(m1.target.map, map_hash);
        assert_eq!(m1.scripts, 1);
        assert!(m1.lua);
        assert_eq!(m1.named_ais, ["Scout"]);
        assert_eq!(m1.house_starting_credits, [500, 300]);
        assert_eq!(m1.house_starting_units, [1, 1]);
        assert_eq!(m1.house_starting_buildings, [0, 0]);
        assert!(m1.logs.iter().any(|l| l.contains("mission:bay")));
        assert!(!m1.logs.iter().any(|l| l.contains("ordinary-script")));
        let m1_info = m1.target.mission.as_ref().unwrap();
        assert_eq!(m1_info.owner_id, "frontline");
        assert_eq!(m1_info.mission_id, "bay");
        assert_eq!(m1_info.mode, "solo");
        assert_eq!(m1_info.controller_script, 2);
        assert!(m1_info.isolated_controller);
        // Mission ignores CLI country override (authored crew=West, guard=East).
        assert_eq!(m1_info.players[0].country, "West");
        assert_eq!(m1_info.players[1].country, "East");

        assert_eq!(m2.target.source, "mission");
        assert_eq!(m2.target.index, 2);
        assert_eq!(m2.target.map, map_hash);
        assert_eq!(m2.scripts, 1);
        assert_eq!(m2.house_starting_credits, [750, 750, 1000]);
        assert_eq!(m2.house_starting_units, [1, 1, 1]);
        assert!(m2.logs.iter().any(|l| l.contains("mission:crossing")));
        assert!(!m2.logs.iter().any(|l| l.contains("ordinary-script")));
        let m2_info = m2.target.mission.as_ref().unwrap();
        assert_eq!(m2_info.mode, "coop");
        assert_eq!(m2_info.players.len(), 3);

        // Ordinary skirmish sample runs only ordinary script (not mission controller).
        assert_eq!(sk.target.source, "maps");
        assert_eq!(sk.scripts, 1);
        assert!(sk.logs.iter().any(|l| l.contains("ordinary-script")));
        assert!(!sk.logs.iter().any(|l| l.contains("mission:")));

        // --missions-only skips ordinary skirmish completely.
        let missions_only = selection
            .run_with_options(
                &mut c,
                opts,
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(missions_only.samples.len(), 2);
        assert!(
            missions_only
                .samples
                .iter()
                .all(|s| s.target.source == "mission")
        );

        // Explain renders mission samples cleanly in both modes.
        let ex_missions = selection
            .explain_with_options_client(
                &mut c,
                "sim.vehicles.Cart.sight",
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(ex_missions.len(), 2);
        for (ex, sample) in ex_missions.iter().zip(&missions_only.samples) {
            let v = json!(ex);
            assert_eq!(v["source"], "mission");
            assert_eq!(v["map"], sample.target.map);
            assert_eq!(v["rules_hash"], sample.rules_hash);
            assert_eq!(v["value"], 7);
            assert_eq!(v["mission"]["isolated_controller"], true);
        }
        let ex_all = selection
            .explain_with(&mut c, "sim.vehicles.Cart.sight")
            .unwrap();
        assert_eq!(ex_all.len(), 3);

        // Also verify uncounted forces under override_victory produce a non-fatal diagnostic warning.
        let override_manifest = json!({
            "schema": 1,
            "id": "override-camp",
            "version": "1.0",
            "name": "Override Camp",
            "rules": ["ghost.jsonc"],
            "maps": [{"name": "Harbor", "file": "harbor.map"}],
            "scripts": [{
                "file": "ctrl.lua",
                "api_version": 2,
                "hud": true,
                "events": ["start"],
                "override_victory": true,
                "mission": true
            }],
            "campaign": {
                "title": "story",
                "default_locale": "en",
                "locales": [{"id": "en", "file": "en.json"}],
                "missions": [{
                    "id": "stealth",
                    "mode": "solo",
                    "map": "Harbor",
                    "scenario": "stealth.json",
                    "title": "m1_title",
                    "intel": "m1_intel",
                    "objectives": [{"id": "hold", "text": "obj_hold"}]
                }]
            }
        });
        let ghost_rules = json!({
            "schema": 1,
            "mode": "patch",
            "sim": {
                "buildings": {
                    "Ghost": {
                        "$copy": "Shed",
                        "combat": {"insignificant": true}
                    }
                }
            }
        });
        let stealth_scen = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 200},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 200}
            ],
            "forces": [
                {"kind": "building", "type": "Ghost", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let override_pkg = package(&[
            ("mod.json", override_manifest.to_string().as_bytes()),
            ("ghost.jsonc", ghost_rules.to_string().as_bytes()),
            ("harbor.map", map_text.as_bytes()),
            ("ctrl.lua", b"memory.ok = true"),
            ("en.json", en.to_string().as_bytes()),
            ("stealth.json", stealth_scen.to_string().as_bytes()),
        ]);
        let override_sel = Selection::resolve(&ModLibrary::single(override_pkg)).unwrap();
        let mut c_bldg = Client::new();
        c_bldg.resize((960, 600));
        c_bldg.mount(files_with_rules(concat!(
            "[General]\nBaseUnit=Cart\n[VehicleTypes]\n0=Cart\n[Cart]\nOwner=East,West\nStrength=50\nCost=100\n",
            "[BuildingTypes]\n0=Shed\n[Shed]\nOwner=East,West\nStrength=100\nCost=100\n",
            "[MultiplayerDialogSettings]\nBases=yes\n"
        )));
        finish(&mut c_bldg);
        let ov_report = override_sel
            .run_with_options(
                &mut c_bldg,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(ov_report.samples.len(), 1);
        assert!(
            ov_report.samples[0]
                .warnings
                .iter()
                .any(|w| w.contains("uncounted") && w.contains("override_victory")),
            "{:?}",
            ov_report.samples[0].warnings
        );
        assert_eq!(ov_report.warnings.len(), 1);
    }

    #[test]
    fn campaign_mission_with_empty_skirmish_starters_warns_without_invalidating_mission() {
        let map_text = tiny_3_starts_map();
        let empty_rules = json!({
            "schema": 1,
            "mode": "patch",
            "sim": {
                "general": {
                    "economy": {
                        "bases": false,
                        "min_unit_count": 0,
                        "unit_count": 0
                    }
                }
            }
        });
        let en = json!({
            "story": "No Starters",
            "m1_title": "Landing",
            "m1_intel": "Mission supplies all units.",
            "obj_hold": "Survive"
        });
        let scen = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 400},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 400}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let manifest = json!({
            "schema": 1,
            "id": "no-starters",
            "version": "1.0",
            "name": "No Starters Campaign",
            "rules": ["empty.jsonc"],
            "maps": [{"name": "Harbor", "file": "harbor.map"}],
            "scripts": [{
                "file": "ctrl.lua",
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
                    "id": "landing",
                    "mode": "solo",
                    "map": "Harbor",
                    "scenario": "landing.json",
                    "title": "m1_title",
                    "intel": "m1_intel",
                    "objectives": [{"id": "hold", "text": "obj_hold"}]
                }]
            }
        });
        let pkg = package(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("empty.jsonc", empty_rules.to_string().as_bytes()),
            ("harbor.map", map_text.as_bytes()),
            ("ctrl.lua", b"memory.ok = true"),
            ("en.json", en.to_string().as_bytes()),
            ("landing.json", scen.to_string().as_bytes()),
        ]);
        let selection = Selection::resolve(&ModLibrary::single(pkg)).unwrap();
        let mut c = client();
        let combined = selection
            .run_with_options(
                &mut c,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: false,
                },
            )
            .unwrap();
        assert!(c.idle_menu() && c.active_mod().is_none());
        assert_eq!(combined.samples.len(), 1);
        assert_eq!(combined.samples[0].target.source, "mission");
        assert_eq!(combined.samples[0].house_starting_units, [1, 1]);
        assert_eq!(combined.warnings.len(), 1, "{:?}", combined.warnings);
        assert!(
            combined.warnings[0].contains("Skirmish warning")
                && combined.warnings[0].contains("no starting units"),
            "{:?}",
            combined.warnings
        );

        let missions_only = selection
            .run_with_options(
                &mut c,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(missions_only.samples.len(), 1);
        assert!(missions_only.warnings.is_empty());
    }

    #[test]
    fn campaign_only_mod_action_listener_passes_apply_and_check_while_ordinary_skirmish_refuses() {
        let map_text = tiny_3_starts_map();
        let action_rules = json!({
            "schema": 1,
            "mode": "patch",
            "sim": {
                "general": {
                    "mod_actions": {
                        "resources": [{"id": "intel", "label": "Intel", "cap": 5}],
                        "actions": [{
                            "id": "ping_hq",
                            "label": "Ping HQ",
                            "kind": "ability",
                            "target": "none",
                            "effect": "custom"
                        }]
                    }
                }
            }
        });
        let en = json!({
            "story": "Signal Ops",
            "m1_title": "Relay Run",
            "m1_intel": "Use custom mission actions.",
            "obj_hold": "Ping HQ"
        });
        let scen = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 400},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 400}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let make_pkg = |events: serde_json::Value| {
            let manifest = json!({
                "schema": 1,
                "id": "signal-ops",
                "version": "1.0",
                "name": "Signal Ops",
                "rules": ["actions.jsonc"],
                "maps": [{"name": "Harbor", "file": "harbor.map"}],
                "scripts": [{
                    "file": "ctrl.lua",
                    "api_version": 2,
                    "hud": true,
                    "events": events,
                    "mission": true
                }],
                "campaign": {
                    "title": "story",
                    "default_locale": "en",
                    "locales": [{"id": "en", "file": "en.json"}],
                    "missions": [{
                        "id": "relay",
                        "mode": "solo",
                        "map": "Harbor",
                        "scenario": "relay.json",
                        "title": "m1_title",
                        "intel": "m1_intel",
                        "objectives": [{"id": "hold", "text": "obj_hold"}]
                    }]
                }
            });
            package(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("actions.jsonc", action_rules.to_string().as_bytes()),
                ("harbor.map", map_text.as_bytes()),
                ("ctrl.lua", b"memory.ready = true"),
                ("en.json", en.to_string().as_bytes()),
                ("relay.json", scen.to_string().as_bytes()),
            ])
        };

        // R7 P1.1: custom mod_actions handled solely by mission controller.
        let pkg = make_pkg(json!(["start", "mod_action"]));
        let selection = Selection::resolve(&ModLibrary::single(pkg)).unwrap();
        assert!(selection.0.has_any_action_listener());
        assert!(selection.0.has_campaign_only_action_listener());

        let mut c = client();
        // 1. Apply succeeds, and ordinary skirmish launch still refuses cleanly.
        c.select_mod(ModChoice::Apply(selection.0.clone()));
        finish(&mut c);
        assert!(
            c.active_mod().is_some(),
            "Apply should succeed: {}",
            c.status
        );
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        assert!(c.session.is_none(), "Ordinary skirmish must still refuse");
        assert!(
            c.status.contains("mod_action"),
            "Expected mod_action refusal, got: {}",
            c.status
        );
        c.setup_press(SetupHit::Back);
        c.select_mod(ModChoice::Remove);
        finish(&mut c);

        // 2. --missions-only check passes with no warnings.
        let missions_only = selection
            .run_with_options(
                &mut c,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(missions_only.samples.len(), 1);
        assert!(missions_only.warnings.is_empty());

        // 3. Default combined check passes with a non-fatal skirmish warning.
        let combined = selection
            .run_with_options(
                &mut c,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: false,
                },
            )
            .unwrap();
        assert!(c.idle_menu() && c.active_mod().is_none());
        assert_eq!(combined.samples.len(), 1);
        assert_eq!(combined.samples[0].target.source, "mission");
        assert_eq!(combined.warnings.len(), 1, "{:?}", combined.warnings);
        assert!(
            combined.warnings[0].contains("Skirmish warning")
                && combined.warnings[0].contains("mod_actions"),
            "{:?}",
            combined.warnings
        );

        // 4. Missing mod_action listener on the mission controller still hard-fails!
        let broken = make_pkg(json!(["start"]));
        let broken_sel = Selection::resolve(&ModLibrary::single(broken)).unwrap();
        assert!(!broken_sel.0.has_any_action_listener());
        let err = broken_sel
            .run_with_options(
                &mut c,
                Options {
                    ticks: 5,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap_err();
        assert!(err.contains("mod_action"), "{err}");
    }

    #[test]
    fn play_mission_uses_builtin_default_when_ai_omitted_and_runs_named_lua_ai() {
        let map_text = tiny_3_starts_map();
        let en = json!({
            "story": "Bot Ops",
            "m1_title": "Default Run",
            "m1_intel": "Opponent omits named ai.",
            "m2_title": "Named Run",
            "m2_intel": "Opponent uses named Lua ai.",
            "obj_hold": "Survive"
        });
        let default_scen = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 400},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 400}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let named_scen = json!({
            "houses": [
                {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 400},
                {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 400, "ai": "Guard"}
            ],
            "forces": [
                {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
                {"kind": "unit", "type": "Cart", "owner": "guard", "x": 15, "y": 14}
            ],
            "waypoints": [],
            "zones": []
        });
        let manifest = json!({
            "schema": 1,
            "id": "bot-ops-camp",
            "version": "1.0",
            "name": "Bot Ops Camp",
            "maps": [{"name": "Harbor", "file": "harbor.map"}],
            "ai": "ambient.lua",
            "ais": [{"name": "Guard", "file": "guard.lua"}],
            "scripts": [{
                "file": "ctrl.lua",
                "api_version": 2,
                "hud": true,
                "events": ["start"],
                "mission": true
            }],
            "campaign": {
                "title": "story",
                "default_locale": "en",
                "locales": [{"id": "en", "file": "en.json"}],
                "missions": [
                    {
                        "id": "builtin",
                        "mode": "solo",
                        "map": "Harbor",
                        "scenario": "default.json",
                        "title": "m1_title",
                        "intel": "m1_intel",
                        "objectives": [{"id": "hold", "text": "obj_hold"}]
                    },
                    {
                        "id": "named",
                        "mode": "solo",
                        "map": "Harbor",
                        "scenario": "named.json",
                        "title": "m2_title",
                        "intel": "m2_intel",
                        "objectives": [{"id": "hold", "text": "obj_hold"}]
                    }
                ]
            }
        });
        let build_sel = |guard_lua: &[u8]| {
            let pkg = package(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("harbor.map", map_text.as_bytes()),
                (
                    "ambient.lua",
                    b"missing_ambient_fn_must_not_run_for_omitted_ai()",
                ),
                ("guard.lua", guard_lua),
                ("ctrl.lua", b"memory.ready = true"),
                ("en.json", en.to_string().as_bytes()),
                ("default.json", default_scen.to_string().as_bytes()),
                ("named.json", named_scen.to_string().as_bytes()),
            ]);
            Selection::resolve(&ModLibrary::single(pkg)).unwrap()
        };

        let mut c = client();
        let good = build_sel(
            b"if not memory.logged then\nmemory.logged = true\ngame.log('guard-bot-ran')\nend",
        );
        let report = good
            .run_with_options(
                &mut c,
                Options {
                    ticks: 20,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap();
        assert_eq!(report.samples.len(), 2);
        // Mission 1 omits `ai`: stays on built-in default AI even when top-level `ai` exists.
        assert_eq!(report.samples[0].target.source, "mission");
        assert!(!report.samples[0].lua);
        assert!(report.samples[0].named_ais.is_empty());
        // Mission 2 references named `Guard`: runs Guard Lua AI.
        let s2 = &report.samples[1];
        assert_eq!(s2.target.source, "mission");
        assert!(s2.lua);
        assert_eq!(s2.named_ais, ["Guard"]);
        assert!(
            s2.logs.iter().any(|l| l.contains("guard-bot-ran")),
            "expected named guard ai log in {:?}",
            s2.logs
        );

        // A runtime fault in named guard.lua must fail play_mission.
        let faulty = build_sel(b"missing_guard_bot_fn()");
        let err = faulty
            .run_with_options(
                &mut c,
                Options {
                    ticks: 20,
                    ..Options::default()
                },
                CheckOptions {
                    missions_only: true,
                },
            )
            .unwrap_err();
        assert!(err.contains("Lua AI"), "{err}");
    }
}
