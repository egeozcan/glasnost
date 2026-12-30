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

impl Inputs {
    pub fn mods(&self) -> Vec<ModInfo> {
        self.package
            .iter()
            .flat_map(|m| &m.packages)
            .map(|p| p.info())
            .collect()
    }

    pub fn zips(&self) -> Vec<Option<Bytes>> {
        self.package
            .iter()
            .flat_map(|m| &m.packages)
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
    Changed(Arc<ModPackage>),
    Skipped(Arc<ModPackage>),
    Missing,
}

impl Source {
    pub fn exact(&self) -> bool {
        !matches!(self, Self::Changed(_) | Self::Skipped(_) | Self::Missing)
    }

    pub fn alternative(&self) -> Option<(&ModPackage, bool)> {
        match self {
            Self::Changed(p) => Some((p, true)),
            Self::Skipped(p) => Some((p, false)),
            _ => None,
        }
    }

    pub fn toggle(&mut self) {
        *self = match self {
            Self::Changed(p) => Self::Skipped(p.clone()),
            Self::Skipped(p) => Self::Changed(p.clone()),
            _ => return,
        };
    }
}

/// One row for each original archive, in file order. Extra maps or loose
/// inputs may also be supplied by an explicitly chosen additional mod.
#[derive(Clone)]
pub(in crate::game) struct Dependencies {
    pub rows: Vec<Source>,
    pub extra: Vec<Arc<ModPackage>>,
}

impl Dependencies {
    pub fn new(file: &MatchFile, library: &ModLibrary, active: Option<&ModSet>) -> Self {
        let local = |name: &str| {
            library
                .entries
                .iter()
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
                } else if let Some(p) =
                    active.and_then(|set| set.packages.iter().find(|p| p.info() == *m))
                {
                    // A previous file or a manual repair may have supplied
                    // this exact package for the still-open game only.
                    Source::InUse(p.clone())
                } else if file.zips[i].is_some() {
                    Source::Included
                } else if let Some(p) = found {
                    Source::Changed(p)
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

    /// Check locally picked bytes using the ordinary archive validator.
    /// No trial code is installed in a game until the next confirmation.
    pub async fn locate(bytes: Bytes, work: &mut Work) -> Result<Arc<ModPackage>, String> {
        let mut library = ModLibrary::default();
        library.import(bytes, None, work).await?;
        Ok(library.entries.remove(0).package)
    }

    pub fn accept(
        &mut self,
        file: &MatchFile,
        package: Arc<ModPackage>,
        extra: bool,
    ) -> Result<(), String> {
        // A single repair may fit on its own but exceed the joint ZIP
        // or rule budget. Keep the prior selection intact in that case.
        let mut next = self.clone();
        next.replace(file, package, extra)?;
        let mut picked = ModLibrary::default();
        let mut included = 0;
        for (i, source) in next.rows.iter().enumerate() {
            match source {
                Source::Missing => {}
                // Leave included archives sealed until consent. Their
                // expanded sizes are checked by import during prepare.
                Source::Included => included += file.core.mods[i].zip.len as usize,
                // An omitted replacement remains available to switch
                // back on, so it still uses the retained archive budget.
                Source::Library(p)
                | Source::InUse(p)
                | Source::Changed(p)
                | Source::Skipped(p)
                | Source::Located(p) => {
                    picked.add(p.clone())?;
                }
            }
        }
        for p in &next.extra {
            picked.add(p.clone())?;
        }
        if included != 0 && included > picked.remaining()? {
            return Err("Use at most 64 MiB of ZIPs including the bundled mods.".into());
        }
        *self = next;
        Ok(())
    }

    fn replace(
        &mut self,
        file: &MatchFile,
        package: Arc<ModPackage>,
        extra: bool,
    ) -> Result<(), String> {
        let same = |name: &str| name.eq_ignore_ascii_case(package.name());
        if let Some(i) = file.core.mods.iter().position(|m| same(&m.name)) {
            if file.core.mods[i] == package.info() {
                self.rows[i] = Source::Located(package);
            } else if !self.rows[i].exact() {
                self.rows[i] = Source::Changed(package);
            } else {
                return Err("That ZIP differs. Keeping the original file.".into());
            }
        } else if !extra {
            return Err(format!(
                "{} is not one of the requested mods. Choose its original ZIP.",
                package.name()
            ));
        } else if let Some(i) = self.extra.iter().position(|p| same(p.name())) {
            self.extra[i] = package;
        } else if self.extra.len() + self.rows.len() < MAX_MODS {
            self.extra.push(package);
        } else {
            return Err(format!("This match already has {MAX_MODS} mods."));
        }
        Ok(())
    }

    /// Run only after presenting the list and receiving consent. The
    /// start then checks the map, rules and installed program identities.
    pub async fn prepare(
        &self,
        file: &MatchFile,
        try_available: bool,
        work: &mut Work,
    ) -> Result<Inputs, String> {
        if !self.exact() && !try_available {
            return Err("Locate the listed ZIPs or try the available mods.".into());
        }
        let mut library = ModLibrary::default();
        for (i, source) in self.rows.iter().enumerate() {
            work.check()?;
            match source {
                Source::Missing | Source::Skipped(_) => continue,
                Source::Library(p) | Source::InUse(p) | Source::Changed(p) | Source::Located(p) => {
                    library.add(p.clone())?
                }
                Source::Included => {
                    let info = &file.core.mods[i];
                    let bytes = file.zips[i].as_ref().ok_or("Locate the original ZIP.")?;
                    // decode already checked the full digest against info.
                    // Copy just this range so retaining the library doesn't
                    // also pin every checkpoint in the source file.
                    library
                        .import(Bytes::copy_from_slice(bytes), Some(info), work)
                        .await
                        .map_err(|why| {
                            format!(
                                "{} could not be opened. Locate its original ZIP. {why}",
                                info.name
                            )
                        })?;
                }
            }
        }
        for p in &self.extra {
            library.add(p.clone())?;
        }
        let layout = file
            .layout
            .as_ref()
            .map(|bytes| mod_package::shared_layout(bytes.to_vec()).map(Arc::new))
            .transpose()?;
        Ok(Inputs {
            map: file.core.map.clone(),
            package: library.resolve()?,
            layout,
            roster: file.core.roster.clone(),
            loose_rules: file.core.loose_rules,
            loose_ai: file.core.loose_ai,
            origin: file.core.origin,
        })
    }
}
