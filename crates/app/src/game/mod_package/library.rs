//! A library owns the player's choices, including the disabled ones. A set
//! has only the enabled inputs and their single interpretation for play and
//! sharing. Reordering or previewing a choice never reopens a file.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use bytes::Bytes;
use glasnost_ai::{gameplay, lua::Program};
use glasnost_mapgen::Pack;
use glasnost_net::lobby::content::{MAX_MODS, ModInfo};

use super::{
    ArtLayers, Contents, Design, EffectTrigger, LocalMap, MAX_EFFECTS, ModEffects, ModPackage,
    NamedAi, RuleFiles, Work, archive, layout, mod_audio, strings,
};

/// Aggregate retained pixel cap across all mod effect sheets (1x and HD)
/// in a [`ModLibrary`] (64 MiB decoded RGBA across up to `MAX_MODS` packages).
/// Unique decoded images within a package are charged once.
pub(super) const MAX_EFFECT_PIXELS: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Budget {
    pub(super) zip: archive::Usage,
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

impl Budget {
    fn include(&mut self, package: &ModPackage) -> Result<(), String> {
        self.zip.add(package.usage)?;
        let total = self
            .effect_pixels
            .saturating_add(package.unique_effect_pixels());
        if total > MAX_EFFECT_PIXELS {
            return Err("combined effect sheets exceed 16M pixel budget".into());
        }
        self.effect_pixels = total;
        let total_audio = self
            .audio_bytes
            .saturating_add(package.unique_audio_bytes());
        if total_audio > mod_audio::MAX_AUDIO_BYTES {
            return Err("combined mod audio exceeds 32 MiB budget".into());
        }
        self.audio_bytes = total_audio;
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
                budget.ais += p.ais.len();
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

/// Stable Kahn's topological sort over `packages` using `requires` and `load_after` edges.
fn dependency_order(packages: &[Arc<ModPackage>]) -> Result<Option<Vec<usize>>, String> {
    let n = packages.len();
    if n <= 1 {
        return Ok(None);
    }
    let mut adj = vec![Vec::<usize>::new(); n];
    let mut in_degree = vec![0usize; n];
    for (i, package) in packages.iter().enumerate() {
        for dep in package.requires().iter().chain(package.load_after()) {
            for u in providers_excluding(packages, dep, Some(i)) {
                if !adj[u].contains(&i) {
                    adj[u].push(i);
                    in_degree[i] += 1;
                }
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

    /// Display names of active named mod AIs, in effective load order.
    pub(in crate::game) fn ai_names(&self) -> Vec<String> {
        self.ais.iter().map(|a| a.name.clone()).collect()
    }

    /// Compiled Lua programs of active named mod AIs, parallel to [`Self::ai_names`].
    pub(in crate::game) fn ai_programs(&self) -> Vec<Program> {
        self.ais.iter().map(|a| a.program.clone()).collect()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::game) fn art_provider(&self) -> Option<&str> {
        self.art.last_provider()
    }

    pub(in crate::game) fn art_provider_summary(&self) -> Option<String> {
        self.art.provider_summary()
    }

    /// Check that every enabled mod in this set targets the mounted base installation.
    pub(in crate::game) fn check_target(&self, pack: Pack) -> Result<(), String> {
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
        // 3. Check load order for `requires` and `load_after`.
        let mut out_of_order = None;
        for (i, package) in packages.iter().enumerate() {
            for dep in package.requires().iter().chain(package.load_after()) {
                for dep_idx in providers_excluding(packages, dep, Some(i)) {
                    if dep_idx > i {
                        out_of_order.get_or_insert((
                            package.name(),
                            packages[dep_idx].name(),
                            dep.as_str(),
                        ));
                    }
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
        Ok(())
    }

    fn compose_with_disabled(
        packages: Vec<Arc<ModPackage>>,
        disabled: &[&Arc<ModPackage>],
    ) -> Result<Self, String> {
        Self::check_relations(&packages, disabled)?;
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
            if let Some(sheet) = &package.vehicle_destroyed {
                effect_count += 1;
                if effect_count > MAX_EFFECTS {
                    return Err(format!(
                        "{} brings the total above {MAX_EFFECTS} mod effects. Disable a mod.",
                        package.name
                    ));
                }
                if effects.vehicle_destroyed.replace(sheet.clone()).is_some() {
                    overrides.push(format!(
                        "{} replaces the vehicle destruction effect.",
                        package.name
                    ));
                }
            }
            for (trigger, sheet) in &package.effects {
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
        let ais =
            resolve_named_overrides(&packages, |p| &p.ais, |a| &a.name, "AI", &mut overrides)?;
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
