//! Resolve a file's inputs against the player's library without changing
//! its order, enabled flags or lifetime. Only the consent action expands
//! embedded archives. A supplied replacement gets its own disclosure.

use std::sync::Arc;

use bytes::Bytes;
use glasnost_net::lobby::{
    MapChoice,
    content::{MAX_MODS, ModInfo},
};
use glasnost_sim::mission::{MissionKey, shared_inputs_digest};

use super::{MatchFile, Origin, Roster};
use crate::game::{
    install::LocalMap,
    mod_package::{self, ModLibrary, ModPackage, ModSet, Work},
};

/// Held until results close. In particular a private or shared room may
/// not use the same files as the menu that preceded it.
#[derive(Clone)]
pub(in crate::game) struct Inputs {
    pub map: MapChoice,
    pub package: Option<Arc<ModSet>>,
    pub layout: Option<Arc<LocalMap>>,
    pub roster: Option<Roster>,
    pub loose_rules: bool,
    pub loose_ai: bool,
    pub origin: Origin,
}

const COSMETIC_ONLY_REJECT: &str =
    "Client-only visual mods apply locally and cannot fill required match mod slots.";

impl Inputs {
    pub fn mods(&self) -> Vec<ModInfo> {
        self.package
            .iter()
            .flat_map(|m| &m.packages)
            .filter(|p| p.is_shared_eligible())
            .map(|p| p.info())
            .collect()
    }

    pub fn zips(&self) -> Vec<Option<Bytes>> {
        self.package
            .iter()
            .flat_map(|m| &m.packages)
            .filter(|p| p.is_shared_eligible())
            .map(|p| Some(p.archive.clone()))
            .collect()
    }
}

#[derive(Clone)]
pub(in crate::game) enum Source {
    Library(Arc<ModPackage>),
    InUse(Arc<ModPackage>),
    Included,
    Located(Arc<ModPackage>),
    Changed {
        package: Arc<ModPackage>,
        selected: bool,
        local: bool,
    },
    Missing,
}

impl Source {
    fn skipped(library: &ModLibrary, name: &str) -> Self {
        match library
            .entries
            .iter()
            .find(|e| e.package.is_shared_eligible() && e.package.name().eq_ignore_ascii_case(name))
        {
            Some(e) => Self::Changed {
                package: e.package.clone(),
                selected: false,
                local: true,
            },
            None => Self::Missing,
        }
    }

    pub fn exact(&self) -> bool {
        !matches!(self, Self::Changed { .. } | Self::Missing)
    }

    fn skipped_pick(&self) -> Option<&ModPackage> {
        match self {
            Self::Changed {
                package,
                selected: false,
                local: false,
            } => Some(package),
            _ => None,
        }
    }

    pub fn alternative(&self) -> Option<(&ModPackage, bool)> {
        match self {
            Self::Changed {
                package, selected, ..
            } => Some((package, *selected)),
            _ => None,
        }
    }
}

/// An extra archive normally follows the originals. A renamed replacement
/// can occupy a missing position, retaining the relative order of patches.
#[derive(Clone)]
pub(in crate::game) struct Added {
    pub package: Arc<ModPackage>,
    pub slot: Option<usize>,
}

impl From<Arc<ModPackage>> for Added {
    fn from(package: Arc<ModPackage>) -> Self {
        Self {
            package,
            slot: None,
        }
    }
}

/// Carry the archive position through the loader. Never infer a repair
/// from the wording of a parser diagnostic.
#[derive(Debug)]
pub(in crate::game) enum InputError {
    Included(usize, String),
    Other(String),
}

impl From<String> for InputError {
    fn from(why: String) -> Self {
        Self::Other(why)
    }
}

/// One row for each original archive, in file order. Extra maps or loose
/// inputs may also be supplied by an explicitly chosen additional mod.
///
/// For raw campaign mission replays (`raw_source && requires_campaign()`),
/// `raw_candidates` holds the staged ordered list of local shared-eligible ZIPs
/// verified against `raw_mission`'s exact `shared_inputs_digest` and owner ZIP.
#[derive(Clone)]
pub(in crate::game) struct Dependencies {
    pub rows: Vec<Source>,
    pub extra: Vec<Added>,
    pub raw_candidates: Vec<Arc<ModPackage>>,
    raw_mission: Option<MissionKey>,
}

impl Dependencies {
    fn check_raw_candidates(
        candidates: &[Arc<ModPackage>],
        key: &MissionKey,
    ) -> Result<(), String> {
        if candidates.is_empty() {
            return Err(format!(
                "Add the exact shared mod ZIPs (in order) for campaign '{}' mission '{}'.",
                key.owner_id, key.mission_id
            ));
        }
        if candidates.len() > MAX_MODS {
            return Err(format!("Choose at most {MAX_MODS} mods for this match."));
        }
        let mut library = ModLibrary::default();
        let mut digests = Vec::with_capacity(candidates.len());
        let mut found_owner = false;
        for pkg in candidates {
            if !pkg.is_shared_eligible() {
                return Err(COSMETIC_ONLY_REJECT.into());
            }
            library.add(pkg.clone())?;
            digests.push(pkg.zip_sha256());
            if pkg.zip_sha256() == key.owner_zip_sha256 {
                if pkg.id() != Some(key.owner_id.as_str())
                    || pkg.version() != Some(key.owner_version.as_str())
                {
                    return Err(format!(
                        "Owner ZIP metadata disagrees with campaign '{}' version '{}'.",
                        key.owner_id, key.owner_version
                    ));
                }
                let Some(campaign) = pkg.campaign() else {
                    return Err(format!(
                        "Owner ZIP '{}' does not declare a campaign.",
                        pkg.name()
                    ));
                };
                if campaign.mission(&key.mission_id).is_none() {
                    return Err(format!(
                        "Campaign '{}' does not declare mission '{}'.",
                        key.owner_id, key.mission_id
                    ));
                }
                let Some((_, _, map_meta)) = pkg.find_mission_map(&key.map_name) else {
                    return Err(format!(
                        "Campaign '{}' does not contain mission map '{}'.",
                        key.owner_id, key.map_name
                    ));
                };
                if map_meta.sha256() != key.map_sha256 {
                    return Err(format!(
                        "Mission map '{}' digest disagrees with the recording.",
                        key.map_name
                    ));
                }
                found_owner = true;
            }
        }
        library.check_active_budget()?;
        if !found_owner {
            return Err(format!(
                "Missing campaign owner ZIP '{}' ({}) for mission '{}'.",
                key.owner_id, key.owner_version, key.mission_id
            ));
        }
        if shared_inputs_digest(&digests) != key.shared_inputs_digest {
            return Err(
                "The staged mod ZIPs or their order do not match the mission's recorded shared inputs."
                    .into(),
            );
        }
        Ok(())
    }

    fn verify_resolved_mission_set(
        set: &ModSet,
        key: &MissionKey,
        expected_map_hash: &str,
        options: &glasnost_sim::mod_options::ModOptions,
    ) -> Result<MapChoice, String> {
        if set.shared_inputs_digest() != key.shared_inputs_digest {
            return Err(
                "Resolved shared mod ZIPs disagree with the campaign mission's recorded input digest."
                    .into(),
            );
        }
        let Some(active) = set.campaign_by_owner(&key.owner_id) else {
            return Err(format!(
                "Campaign owner '{}' is missing from the resolved mod set.",
                key.owner_id
            ));
        };
        if active.campaign.owner_version() != key.owner_version
            || active.package.zip_sha256() != key.owner_zip_sha256
        {
            return Err(format!(
                "Campaign owner '{}' version or ZIP digest differs from the recording.",
                key.owner_id
            ));
        }
        if active.campaign.mission(&key.mission_id).is_none() {
            return Err(format!(
                "Campaign '{}' does not contain mission '{}'.",
                key.owner_id, key.mission_id
            ));
        }
        let Some((_, map, map_meta)) = set.mission_map_with_meta(&key.owner_id, &key.map_name)
        else {
            return Err(format!(
                "Campaign '{}' is missing mission map '{}'.",
                key.owner_id, key.map_name
            ));
        };
        if map_meta.sha256() != key.map_sha256 || map.hash != expected_map_hash {
            return Err(format!(
                "Mission map '{}' differs from the recorded mission map.",
                key.map_name
            ));
        }
        set.option_constraints().validate(options).map_err(|why| {
            format!("The recorded mission mod options do not match these ZIPs. {why}")
        })?;
        Ok(MapChoice {
            hash: map.hash.clone(),
            label: super::map_label(map.entry.label.clone()),
            starts: map.entry.starts,
        })
    }

    pub fn new(file: &MatchFile, library: &ModLibrary, active: Option<&ModSet>) -> Self {
        if file.core.raw_source && file.core.requires_campaign() {
            let suggested: Vec<Arc<ModPackage>> = if let Some(set) = active {
                set.packages
                    .iter()
                    .filter(|p| p.is_shared_eligible())
                    .cloned()
                    .collect()
            } else {
                library
                    .active()
                    .filter(|p| p.is_shared_eligible())
                    .cloned()
                    .collect()
            };
            let raw_candidates = if !suggested.is_empty() && suggested.len() <= MAX_MODS {
                let mut check_lib = ModLibrary::default();
                let fits = suggested.iter().all(|p| check_lib.add(p.clone()).is_ok())
                    && check_lib.check_active_budget().is_ok();
                if fits { suggested } else { Vec::new() }
            } else {
                Vec::new()
            };
            return Self {
                rows: Vec::new(),
                extra: Vec::new(),
                raw_candidates,
                raw_mission: file.core.journal.mission.clone(),
            };
        }
        let campaign = file.core.requires_campaign();
        let local = |name: &str| {
            library
                .entries
                .iter()
                .filter(|e| e.package.is_shared_eligible())
                .map(|e| e.package.clone())
                .find(|p| p.name().eq_ignore_ascii_case(name))
        };
        let rows = file
            .core
            .mods
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let found = local(&m.name);
                if let Some(p) = &found
                    && p.info() == *m
                {
                    Source::Library(p.clone())
                } else if let Some(p) = active.and_then(|set| {
                    set.packages
                        .iter()
                        .find(|p| p.is_shared_eligible() && p.info() == *m)
                }) {
                    // A previous file or a manual repair may have supplied
                    // this exact package for the still-open game only.
                    Source::InUse(p.clone())
                } else if file.zips[i].is_some() {
                    Source::Included
                } else if !campaign && let Some(p) = found {
                    Source::Changed {
                        package: p,
                        selected: true,
                        local: true,
                    }
                } else {
                    Source::Missing
                }
            })
            .collect();
        Self {
            rows,
            extra: Vec::new(),
            raw_candidates: Vec::new(),
            raw_mission: None,
        }
    }

    pub fn exact(&self) -> bool {
        if let Some(key) = &self.raw_mission {
            self.rows.is_empty()
                && self.extra.is_empty()
                && Self::check_raw_candidates(&self.raw_candidates, key).is_ok()
        } else {
            self.rows.iter().all(Source::exact) && self.extra.is_empty()
        }
    }

    /// Status of staged local ZIP candidates for a raw campaign mission replay
    /// (`None` for framed or non-mission recordings).
    pub fn raw_mission_status(&self) -> Option<Result<(), String>> {
        self.raw_mission
            .as_ref()
            .map(|key| Self::check_raw_candidates(&self.raw_candidates, key))
    }

    /// Append one shared-eligible ZIP to the ordered candidate list for a raw
    /// campaign mission replay (`#631` R2).
    pub fn add_raw_candidate(
        &mut self,
        file: &MatchFile,
        package: Arc<ModPackage>,
    ) -> Result<(), String> {
        if !(file.core.raw_source && file.core.requires_campaign()) {
            return Err(
                "Raw mission candidates apply only to raw campaign mission replays.".into(),
            );
        }
        if !package.is_shared_eligible() {
            return Err(COSMETIC_ONLY_REJECT.into());
        }
        if self.raw_candidates.len() >= MAX_MODS {
            return Err(format!("Choose at most {MAX_MODS} mods for this match."));
        }
        let mut next = self.raw_candidates.clone();
        next.push(package);
        let mut check_lib = ModLibrary::default();
        for p in &next {
            check_lib.add(p.clone())?;
        }
        check_lib.check_active_budget()?;
        self.raw_candidates = next;
        Ok(())
    }

    /// Remove the last staged candidate from a raw campaign mission replay.
    pub fn remove_last_raw_candidate(&mut self) -> bool {
        self.raw_candidates.pop().is_some()
    }

    /// Replace the staged candidate list for a raw campaign mission replay with
    /// an explicit ordered list (e.g. empty reset or active shared projection).
    pub fn reset_raw_candidates(
        &mut self,
        file: &MatchFile,
        candidates: Vec<Arc<ModPackage>>,
    ) -> Result<(), String> {
        if !(file.core.raw_source && file.core.requires_campaign()) {
            return Err(
                "Raw mission candidates apply only to raw campaign mission replays.".into(),
            );
        }
        if candidates.len() > MAX_MODS {
            return Err(format!("Choose at most {MAX_MODS} mods for this match."));
        }
        let mut check_lib = ModLibrary::default();
        for p in &candidates {
            if !p.is_shared_eligible() {
                return Err(COSMETIC_ONLY_REJECT.into());
            }
            check_lib.add(p.clone())?;
        }
        check_lib.check_active_budget()?;
        self.raw_candidates = candidates;
        Ok(())
    }

    pub fn at(&self, slot: usize) -> Option<&Arc<ModPackage>> {
        self.extra
            .iter()
            .find(|p| p.slot == Some(slot))
            .map(|p| &p.package)
    }

    pub fn has_skipped_picks(&self) -> bool {
        self.rows.iter().any(|row| row.skipped_pick().is_some())
    }

    /// Relinquish only the unused manual alternatives. Keep previously
    /// resolved rows and any replacements placed in those slots. A local
    /// alternative, if available again, stays switched off.
    pub fn forget_skipped(&mut self, library: &ModLibrary) {
        for row in &mut self.rows {
            let Some(pick) = row.skipped_pick() else {
                continue;
            };
            *row = Source::skipped(library, pick.name());
        }
    }

    /// The file digest matched but the importer could not use this mod.
    /// Offer a local alternative without silently opting into its scripts.
    pub fn skip_included(&mut self, file: &MatchFile, library: &ModLibrary, i: usize) {
        if let Some(row @ Source::Included) = self.rows.get_mut(i) {
            *row = if file.core.requires_campaign() {
                Source::Missing
            } else {
                Source::skipped(library, &file.core.mods[i].name)
            };
        }
    }

    /// A valid inclusion might have failed a combined budget check. Allow
    /// retrying it after a different choice without displacing other picks.
    pub fn retryable(&self, file: &MatchFile, i: usize) -> bool {
        matches!(
            self.rows[i],
            Source::Missing
                | Source::Changed {
                    local: true,
                    selected: false,
                    ..
                }
        ) && file.zips[i].is_some()
            && self.at(i).is_none()
    }

    pub fn retry_included(&mut self, file: &MatchFile) -> Result<(), String> {
        let mut next = self.clone();
        for i in 0..self.rows.len() {
            if self.retryable(file, i) {
                next.rows[i] = Source::Included;
            }
        }
        next.check_budget(file)?;
        *self = next;
        Ok(())
    }

    pub fn can_place(&self, slot: usize) -> bool {
        if self.raw_mission.is_some() {
            return false;
        }
        matches!(
            self.rows.get(slot),
            Some(
                Source::Missing
                    | Source::Changed {
                        selected: false,
                        ..
                    }
            )
        ) && self
            .extra
            .split_last()
            .is_some_and(|(_, earlier)| !earlier.iter().any(|p| p.slot == Some(slot)))
    }

    /// The last manual addition moves without changing the set of inputs
    /// or their budget. Undo can still remove it in one step.
    pub fn place(&mut self, slot: Option<usize>) {
        if slot.is_none_or(|i| self.can_place(i))
            && let Some(last) = self.extra.last_mut()
        {
            last.slot = slot;
        }
    }

    /// Check locally picked bytes using the ordinary archive validator.
    /// No trial code is installed in a game until the next confirmation.
    pub async fn locate(bytes: Bytes, work: &mut Work) -> Result<Arc<ModPackage>, String> {
        let mut library = ModLibrary::default();
        library.import(bytes, None, work).await?;
        let package = library.entries.remove(0).package;
        if !package.is_shared_eligible() {
            return Err(COSMETIC_ONLY_REJECT.into());
        }
        Ok(package)
    }

    pub fn accept(
        &mut self,
        file: &MatchFile,
        package: Arc<ModPackage>,
        extra: bool,
    ) -> Result<(), String> {
        if !package.is_shared_eligible() {
            return Err(COSMETIC_ONLY_REJECT.into());
        }
        if file.core.raw_source && file.core.requires_campaign() {
            return self.add_raw_candidate(file, package);
        }
        // A single repair may fit on its own but exceed the joint ZIP
        // or rule budget. Keep the prior selection intact in that case.
        let mut next = self.clone();
        next.replace(file, package, extra)?;
        if let Err(why) = next.check_budget(file) {
            if self.has_skipped_picks() {
                return Err(format!(
                    "{why} Use Forget skipped to free space for another ZIP."
                ));
            }
            return Err(why);
        }
        *self = next;
        Ok(())
    }

    pub fn toggle(&mut self, file: &MatchFile, i: usize) -> Result<(), String> {
        if file.core.requires_campaign() {
            return Err("Campaign mission recordings require the exact original mod ZIPs.".into());
        }
        let mut next = self.clone();
        let Some(Source::Changed { selected, .. }) = next.rows.get_mut(i) else {
            return Ok(());
        };
        *selected = !*selected;
        // A player can always remove another alternative from the list.
        if *selected {
            next.extra.retain(|p| p.slot != Some(i));
            next.check_budget(file)?;
        }
        *self = next;
        Ok(())
    }

    fn check_budget(&self, file: &MatchFile) -> Result<(), String> {
        // Selected inputs must fit the match. Newly picked files must
        // also fit in memory together, even if temporarily switched off.
        // A skipped local ZIP already belongs to the player's library.
        let mut active = ModLibrary::default();
        let mut picked = ModLibrary::default();
        let mut included = 0;
        let mut count = 0;
        for (i, source) in self.rows.iter().enumerate() {
            match source {
                Source::Missing => {}
                // Expanded sizes are checked at import after consent.
                Source::Included => {
                    included += file.core.mods[i].zip.len as usize;
                    count += 1;
                }
                Source::Library(p) | Source::InUse(p) => active.add(p.clone())?,
                Source::Located(p) => {
                    active.add(p.clone())?;
                    picked.add(p.clone())?;
                }
                Source::Changed {
                    package,
                    selected,
                    local,
                } => {
                    if *selected {
                        active.add(package.clone())?;
                    }
                    if !local {
                        picked.add(package.clone())?;
                    }
                }
            }
        }
        for p in &self.extra {
            active.add(p.package.clone())?;
            picked.add(p.package.clone())?;
        }
        if count + active.entries.len() > MAX_MODS {
            return Err(format!("Choose at most {MAX_MODS} mods for this match."));
        }
        picked.check_active_budget()?;
        let remaining = active.check_active_budget()?;
        if included != 0 && included > remaining {
            return Err("Use at most 64 MiB of ZIPs including the bundled mods.".into());
        }
        Ok(())
    }

    fn replace(
        &mut self,
        file: &MatchFile,
        package: Arc<ModPackage>,
        extra: bool,
    ) -> Result<(), String> {
        if !package.is_shared_eligible() {
            return Err(COSMETIC_ONLY_REJECT.into());
        }
        let campaign = file.core.requires_campaign();
        let same = |name: &str| name.eq_ignore_ascii_case(package.name());
        if let Some(i) = file.core.mods.iter().position(|m| same(&m.name)) {
            if file.core.mods[i] == package.info() {
                self.rows[i] = Source::Located(package);
            } else if campaign {
                return Err(
                    "Campaign mission recordings require the exact original mod ZIP.".into(),
                );
            } else if !self.rows[i].exact() {
                self.rows[i] = Source::Changed {
                    package,
                    selected: true,
                    local: false,
                };
            } else {
                return Err("That ZIP differs. Keeping the original file.".into());
            }
            // Finding the original supersedes its provisional replacement.
            self.extra.retain(|p| p.slot != Some(i));
        } else if campaign {
            return Err(format!(
                "{} is not one of the recorded campaign mods. Choose the exact original ZIPs.",
                package.name()
            ));
        } else if !extra {
            return Err(format!(
                "{} is not one of the requested mods. Choose its original ZIP.",
                package.name()
            ));
        } else if let Some(i) = self.extra.iter().position(|p| same(p.package.name())) {
            self.extra[i].package = package;
        } else {
            self.extra.push(package.into());
        }
        Ok(())
    }

    /// Run only after presenting the list and receiving consent. The
    /// start then checks the map, rules and installed program identities.
    pub async fn prepare(
        &self,
        file: &MatchFile,
        try_available: bool,
        pack: Option<glasnost_mapgen::Pack>,
        work: &mut Work,
    ) -> Result<Inputs, InputError> {
        if let Some(mission) = &file.core.journal.mission {
            if try_available {
                return Err(InputError::Other(
                    "Campaign mission recordings require the exact original mod ZIPs.".into(),
                ));
            }
            if file.core.loose_rules || file.core.loose_ai {
                return Err(InputError::Other(
                    "Campaign mission recordings cannot use loose --rules or --lua-ai.".into(),
                ));
            }
            if file.layout.is_some() {
                return Err(InputError::Other(
                    "Campaign mission recordings cannot use a generated map layout.".into(),
                ));
            }
            if file.core.raw_source {
                if !self.rows.is_empty() || !self.extra.is_empty() {
                    return Err(InputError::Other(
                        "Raw campaign mission replays accept only an exact ordered ZIP list."
                            .into(),
                    ));
                }
                Self::check_raw_candidates(&self.raw_candidates, mission)?;
                let mut library = ModLibrary::default();
                for p in &self.raw_candidates {
                    work.check()?;
                    if !p.is_shared_eligible() {
                        return Err(InputError::Other(COSMETIC_ONLY_REJECT.into()));
                    }
                    library.add(p.clone())?;
                }
                let package = library
                    .resolve_for(pack)?
                    .map(|set| set.compose_shared())
                    .transpose()?
                    .flatten()
                    .ok_or_else(|| {
                        InputError::Other("Missing campaign mission mod ZIPs.".into())
                    })?;
                let map = Self::verify_resolved_mission_set(
                    &package,
                    mission,
                    &file.core.journal.map,
                    &file.core.journal.mod_options,
                )?;
                return Ok(Inputs {
                    map,
                    package: Some(package),
                    layout: None,
                    roster: None,
                    loose_rules: false,
                    loose_ai: false,
                    origin: Origin::Unverified,
                });
            }
            if !self.exact()
                || !self.extra.is_empty()
                || !self.raw_candidates.is_empty()
                || self
                    .rows
                    .iter()
                    .any(|r| matches!(r, Source::Changed { .. } | Source::Missing))
            {
                return Err(InputError::Other(
                    "Locate the exact original campaign mod ZIPs before opening this mission."
                        .into(),
                ));
            }
        }
        if !self.exact() && !try_available {
            return Err(InputError::Other(
                "Locate the listed ZIPs or try the available mods.".into(),
            ));
        }
        let mut library = ModLibrary::default();
        let add_shared =
            |library: &mut ModLibrary, p: &Arc<ModPackage>| -> Result<(), InputError> {
                if !p.is_shared_eligible() {
                    return Err(InputError::Other(COSMETIC_ONLY_REJECT.into()));
                }
                library.add(p.clone())?;
                Ok(())
            };
        for (i, source) in self.rows.iter().enumerate() {
            work.check()?;
            match source {
                Source::Missing
                | Source::Changed {
                    selected: false, ..
                } => {
                    if let Some(p) = self.at(i) {
                        add_shared(&mut library, p)?;
                    }
                }
                Source::Library(p)
                | Source::InUse(p)
                | Source::Changed { package: p, .. }
                | Source::Located(p) => add_shared(&mut library, p)?,
                Source::Included => {
                    let info = &file.core.mods[i];
                    let bytes = file.zips[i]
                        .as_ref()
                        .ok_or_else(|| InputError::Included(i, "Missing ZIP.".into()))?;
                    // decode already checked the full digest against info.
                    // Copy just this range so retaining the library doesn't
                    // also pin every checkpoint in the source file.
                    library
                        .import(Bytes::copy_from_slice(bytes), Some(info), work)
                        .await
                        .map_err(|why| InputError::Included(i, why))?;
                    if library
                        .entries
                        .last()
                        .is_some_and(|e| !e.package.is_shared_eligible())
                    {
                        return Err(InputError::Included(i, COSMETIC_ONLY_REJECT.into()));
                    }
                }
            }
        }
        for p in self.extra.iter().filter(|p| p.slot.is_none()) {
            add_shared(&mut library, &p.package)?;
        }
        file.core.check_layout(file.layout.is_some())?;
        let layout = file
            .layout
            .as_ref()
            .map(|bytes| mod_package::shared_layout(bytes.to_vec()).map(Arc::new))
            .transpose()?;
        if file
            .core
            .roster
            .as_ref()
            .is_some_and(|r| r.setup.option_layout_selected)
            && layout.as_ref().is_none_or(|m| {
                m.hash != file.core.map.hash || m.entry.starts != file.core.map.starts
            })
        {
            return Err(InputError::Other(
                "The recorded generated map does not match its layout.".into(),
            ));
        }
        let package = library
            .resolve_for(pack)?
            .map(|set| set.compose_shared())
            .transpose()?
            .flatten();
        if let Some(mission) = &file.core.journal.mission {
            let set = package
                .as_ref()
                .ok_or_else(|| InputError::Other("Missing campaign mission mod ZIPs.".into()))?;
            Self::verify_resolved_mission_set(
                set,
                mission,
                &file.core.map.hash,
                &file.core.journal.mod_options,
            )?;
        }
        Ok(Inputs {
            map: file.core.map.clone(),
            package,
            layout,
            roster: file.core.roster.clone(),
            loose_rules: file.core.loose_rules,
            loose_ai: file.core.loose_ai,
            origin: file.core.origin,
        })
    }
}
