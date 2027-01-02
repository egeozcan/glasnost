//! Resolve a file's inputs against the player's library without changing
//! its order, enabled flags or lifetime. Only the consent action expands
//! embedded archives. A supplied replacement gets its own disclosure.

use std::sync::Arc;

use bytes::Bytes;
use glasnost_net::lobby::{
    MapChoice,
    content::{MAX_MODS, ModInfo},
};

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
#[derive(Clone)]
pub(in crate::game) struct Dependencies {
    pub rows: Vec<Source>,
    pub extra: Vec<Added>,
}

impl Dependencies {
    pub fn new(file: &MatchFile, library: &ModLibrary, active: Option<&ModSet>) -> Self {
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
                } else if let Some(p) = found {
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
        }
    }

    pub fn exact(&self) -> bool {
        self.rows.iter().all(Source::exact) && self.extra.is_empty()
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
            *row = Source::skipped(library, &file.core.mods[i].name);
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
        let same = |name: &str| name.eq_ignore_ascii_case(package.name());
        if let Some(i) = file.core.mods.iter().position(|m| same(&m.name)) {
            if file.core.mods[i] == package.info() {
                self.rows[i] = Source::Located(package);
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
