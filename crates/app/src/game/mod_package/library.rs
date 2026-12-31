//! A library owns the player's choices, including the disabled ones. A set
//! has only the enabled inputs and their single interpretation for play and
//! sharing. Reordering or previewing a choice never reopens a file.

use std::sync::Arc;

use bytes::Bytes;
use glasnost_ai::{gameplay, lua::Program};
use glasnost_net::lobby::content::{MAX_MODS, ModInfo};

use super::{Contents, Design, LocalMap, ModPackage, PackageArt, RuleFiles, Work, archive, layout};

/// Aggregate retained pixel cap across all HD (`scale > 1`) mod effect sheets
/// in a [`ModLibrary`] (64 MiB decoded RGBA across up to `MAX_MODS` packages).
/// Legacy 1x (`scale == 1`) effect sheets are not charged against this cap.
pub(super) const MAX_HD_EFFECT_PIXELS: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Budget {
    pub(super) zip: archive::Usage,
    pub(super) rules: RuleFiles,
    // A room must use the whole list. Charge earlier layouts before
    // decoding the next map. Local drafts can disable or remove rows.
    pub(super) layouts: layout::Budget,
    pub(super) maps: usize,
    pub(super) designs: usize,
    pub(super) hd_effect_pixels: u64,
}

impl Budget {
    fn include(&mut self, package: &ModPackage) -> Result<(), String> {
        self.zip.add(package.usage)?;
        if let Some(sheet) = package.vehicle_destroyed.as_ref().filter(|s| s.scale > 1) {
            let total = self.hd_effect_pixels.saturating_add(sheet.image_pixels());
            if total > MAX_HD_EFFECT_PIXELS {
                return Err(
                    "vehicle_destroyed: combined HD effect sheets exceed 16M pixel budget".into(),
                );
            }
            self.hd_effect_pixels = total;
        }
        self.rules.append(&package.rules)
    }

    pub(super) fn remaining(&self) -> usize {
        archive::MAX_BYTES - self.zip.compressed
    }
}

#[derive(Clone, Debug)]
pub(in crate::game) struct Entry {
    pub enabled: bool,
    pub package: Arc<ModPackage>,
}

/// In-memory local files and their proposed or committed order.
#[derive(Clone, Debug, Default)]
pub struct ModLibrary {
    pub(in crate::game) entries: Vec<Entry>,
}

impl ModLibrary {
    /// Read all command-line inputs in argument order before opening a window.
    /// Resolving against the chosen installation is a separate, editable step.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_files(paths: &[String]) -> Result<Self, String> {
        let mut library = Self::default();
        for (i, path) in paths.iter().enumerate() {
            let mut read = || {
                let bytes =
                    ModPackage::read_file(std::path::Path::new(path), library.remaining()?)?;
                pollster::block_on(Box::pin(library.import(bytes, None, &mut Work::default())))
            };
            read().map_err(|why| format!("ZIP {}: {why}", i + 1))?;
        }
        Ok(library)
    }

    #[cfg(test)]
    pub(in crate::game) fn single(package: Arc<ModPackage>) -> Self {
        Self {
            entries: vec![Entry {
                package,
                enabled: true,
            }],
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
                })
                .collect(),
        }
    }

    fn budget(&self) -> Result<Budget, String> {
        if self.entries.len() >= MAX_MODS {
            return Err(format!(
                "Keep up to {MAX_MODS} mods. Remove one to add another."
            ));
        }
        let mut used = Budget::default();
        for entry in &self.entries {
            used.include(&entry.package)?;
        }
        Ok(used)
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
        let mut budget = self.budget()?;
        if verified.is_some() {
            for p in self.active() {
                budget.layouts.include(p.layouts)?;
                budget.maps += p.maps.len();
                budget.designs += p.generators.len();
            }
        }
        let package = ModPackage::parse_buffer(bytes, &budget, verified, work).await?;
        self.add(Arc::new(package))
    }

    pub(in crate::game) fn add(&mut self, package: Arc<ModPackage>) -> Result<(), String> {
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
        self.budget()?.include(&package)?;
        self.entries.push(Entry {
            package,
            enabled: true,
        });
        Ok(())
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

    pub(in crate::game) fn same_active(&self, other: &Self) -> bool {
        self.active()
            .map(Arc::as_ptr)
            .eq(other.active().map(Arc::as_ptr))
    }

    pub(in crate::game) fn same_list(&self, other: &Self) -> bool {
        let identity = |e: &Entry| (Arc::as_ptr(&e.package), e.enabled);
        self.entries
            .iter()
            .map(identity)
            .eq(other.entries.iter().map(identity))
    }

    pub(in crate::game) fn resolve(&self) -> Result<Option<Arc<ModSet>>, String> {
        let packages: Vec<_> = self.active().cloned().collect();
        if packages.is_empty() {
            return Ok(None);
        }
        ModSet::compose(packages).map(Arc::new).map(Some)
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
    pub(in crate::game) scripts: Vec<gameplay::Program>,
    pub(in crate::game) duplicate_scripts: bool,
    pub(in crate::game) generators: Arc<[Arc<Design>]>,
    pub(in crate::game) maps: Arc<[Arc<LocalMap>]>,
    pub(in crate::game) art: Option<Arc<PackageArt>>,
    pub(in crate::game) vehicle_destroyed: Option<crate::art::Sheet>,
}

/// Retain the last occurrence in its own position. File names never
/// participate in this comparison. Each ZIP has its own file namespace.
fn resolve_named_overrides<T>(
    packages: &[Arc<ModPackage>],
    entries: impl Fn(&ModPackage) -> &[Arc<T>],
    title: impl Fn(&T) -> &str,
    kind: &str,
    overrides: &mut Vec<String>,
) -> Result<Arc<[Arc<T>]>, String> {
    let mut result = Vec::<Arc<T>>::new();
    let mut count = 0;
    for package in packages {
        for entry in entries(package) {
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

impl ModSet {
    /// A single manifest name or the size of the active set.
    pub fn name(&self) -> &str {
        &self.title
    }

    pub(in crate::game) fn art_provider(&self) -> Option<&str> {
        self.packages
            .iter()
            .rev()
            .find(|p| p.art.is_some())
            .map(|p| p.name())
    }

    fn compose(packages: Vec<Arc<ModPackage>>) -> Result<Self, String> {
        let mut rules = RuleFiles::default();
        let mut scripts = Vec::new();
        let mut first_script = std::collections::BTreeMap::new();
        let mut layouts = layout::Budget::default();
        let mut overrides = Vec::new();
        let mut ai = None;
        let mut art = None;
        let mut vehicle_destroyed = None;
        let mut contents = Contents::default();
        for package in &packages {
            contents.include(package.contents());
            if package.rules.replaces_base() && !rules.is_empty() {
                overrides.push(format!("{} replaces all earlier rules.", package.name));
            }
            rules.append(&package.rules)?;
            // Copies have independent memory and still count toward the
            // budget. Point each duplicate at the first active instance.
            for script in &package.scripts {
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
            if scripts.len() > gameplay::MAX_SCRIPTS {
                return Err(format!(
                    "{} brings the total to {} gameplay scripts. Disable a mod to use at most {}.",
                    package.name,
                    scripts.len(),
                    gameplay::MAX_SCRIPTS
                ));
            }
            layouts
                .include(package.layouts)
                .map_err(|why| format!("{} / {why} Disable a map mod.", package.name))?;
            if let Some(program) = &package.ai
                && ai.replace(program.clone()).is_some()
            {
                overrides.push(format!("{} replaces the Lua opponent.", package.name));
            }
            if let Some(bundle) = &package.art
                && art.replace(bundle.clone()).is_some()
            {
                overrides.push(format!("{} replaces the whole art pack.", package.name));
            }
            if let Some(sheet) = &package.vehicle_destroyed
                && vehicle_destroyed.replace(sheet.clone()).is_some()
            {
                overrides.push(format!(
                    "{} replaces the vehicle destruction effect.",
                    package.name
                ));
            }
        }
        let maps = resolve_named_overrides(
            &packages,
            |p| &p.maps,
            |m| &m.entry.label,
            "map",
            &mut overrides,
        )?;
        let generators = resolve_named_overrides(
            &packages,
            |p| &p.generators,
            |m| &m.name,
            "design",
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
            scripts,
            duplicate_scripts,
            generators,
            maps,
            art,
            vehicle_destroyed,
        })
    }
}
