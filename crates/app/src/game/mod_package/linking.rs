//! A package can be checked without its providers. Keep external bindings
//! symbolic until the complete, ordered selection has passed relation checks.
//! Nothing here executes guest code or consults the installed library.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glasnost_lua::{LinkPlan, Module, Unit};

use super::{
    Budget, Declarations, Design, EffectTrigger, Files, ModPackage, NamedAi, Program, RuleFiles,
    Script, Work, art, gameplay, text,
};

const PACKAGE_SOURCE: usize = 512 * 1024;
const ACTIVE_SOURCE: usize = 2 * 1024 * 1024;
const LINK_BYTES: usize = 4 * 1024 * 1024;

/// Retained cost, including unused private code and overridden entries.
#[derive(Clone, Copy, Default)]
pub(super) struct Usage {
    source: usize,
    generated: usize,
}

impl Usage {
    pub(super) fn include(&mut self, other: Self, local: bool) -> Result<(), String> {
        let factor = if local { 4 } else { 1 };
        if other.source > ACTIVE_SOURCE * factor - self.source {
            return Err("Combined Lua module source budget exceeded".into());
        }
        if other.generated > LINK_BYTES * factor - self.generated {
            return Err("Combined linked Lua source budget exceeded".into());
        }
        self.source += other.source;
        self.generated += other.generated;
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), String> {
        if bytes > LINK_BYTES - self.generated {
            return Err("Linked Lua source exceeds 4 MiB".into());
        }
        self.generated += bytes;
        Ok(())
    }
}

type Import = (String, String);
pub(super) type Effects = Vec<(EffectTrigger, art::Sheet)>;

#[derive(Default)]
pub(super) struct Libraries {
    pub(super) owner: Option<String>,
    modules: BTreeMap<String, Unit>,
    public: BTreeSet<String>,
    aliases: BTreeMap<String, Import>,
    templates: BTreeMap<String, RuleFiles>,
    pub(super) assets: BTreeMap<String, art::Sheet>,
    pub(super) rule_imports: Vec<Import>,
    pub(super) asset_imports: Vec<(Import, EffectTrigger)>,
    usage: Usage,
}

// RuleFiles caps diagnostic labels at 96 characters. Preserve the entire
// provider ID and disambiguate long names by position. Both names are
// validated ASCII and neither may contain the ordinal marker.
fn template_label(owner: &str, name: &str, index: usize) -> String {
    let mut label = format!("{owner}:{name}");
    if label.len() > 96 {
        let suffix = format!("#{}", index + 1);
        label.truncate(96 - suffix.len());
        label.push_str(&suffix);
    }
    label
}

#[test]
fn long_template_labels_preserve_the_provider_and_distinguish_siblings() {
    let id = "x".repeat(48);
    let common = "y".repeat(63);
    for (i, suffix) in ["a", "b"].iter().enumerate() {
        let label = template_label(&id, &format!("{common}{suffix}"), i);
        assert_eq!(label.len(), 96);
        assert!(label.starts_with(&id));
        assert!(label.ends_with(&format!("#{}", i + 1)));
    }
}

impl Libraries {
    pub(super) async fn load(
        &mut self,
        decl: &mut Declarations,
        files: &mut Files,
        rules: &RuleFiles,
        prior: &Budget,
        work: &mut Work,
    ) -> Result<(), String> {
        for module in &decl.modules {
            let source = text(files, &module.file, ".lua")
                .map_err(|why| format!("Module {}: {why}", module.name))?;
            if source.len() > PACKAGE_SOURCE - self.usage.source {
                return Err("Lua modules exceed 512 KiB per package".into());
            }
            self.usage.source += source.len();
            prior.check_lua(self.usage)?;
            work.checkpoint(source.len().max(64 * 1024)).await?;
            let unit =
                Unit::parse(&source).map_err(|why| format!("Module {}: {why}", module.name))?;
            unit.check_linkable(&module.name)?;
            self.modules.insert(module.name.clone(), unit);
        }
        self.public.extend(decl.export_modules.drain(..));
        for alias in decl.import_modules.drain(..) {
            self.aliases.insert(alias.alias, (alias.from, alias.name));
        }
        Graph::local(self).check_modules(0)?;
        let mut charged = prior.rules.clone();
        charged.append(rules)?;
        for (i, rule) in decl.export_rules.iter().enumerate() {
            let mut template = RuleFiles::default();
            let source = files.take_rule(&rule.file)?;
            work.checkpoint(source.len()).await?;
            let owner = self.owner.as_deref().ok_or("Missing library ID")?;
            template.push_after(&charged, &template_label(owner, &rule.name, i), source)?;
            charged.append(&template)?;
            self.templates.insert(rule.name.clone(), template);
        }
        self.rule_imports = decl
            .import_rules
            .drain(..)
            .map(|r| (r.from, r.name))
            .collect();
        let mut remaining = super::library::MAX_EFFECT_PIXELS
            .min(prior.effect_pixel_limit.saturating_sub(prior.effect_pixels));
        for (name, grid) in decl.export_assets.drain(..) {
            let data = files.take(&grid.file, ".png")?;
            work.checkpoint(data.len()).await?;
            let sheet = grid
                .decode_within(&data, remaining)
                .map_err(|why| format!("Asset {name}: {why}"))?;
            remaining -= sheet.image_pixels();
            self.assets.insert(name, sheet);
        }
        self.asset_imports = decl
            .import_assets
            .drain(..)
            .map(|(r, t)| ((r.from, r.name), t))
            .collect();
        Ok(())
    }

    fn module_mode(&self) -> bool {
        !self.modules.is_empty() || !self.aliases.is_empty()
    }
}

impl ModPackage {
    pub(in crate::game) fn script_count(&self) -> usize {
        self.programs.scripts.len()
            + self
                .programs
                .pending
                .iter()
                .filter(|p| matches!(p.entry, Entry::Gameplay(_)))
                .count()
    }

    pub(in crate::game) fn generator_count(&self) -> usize {
        self.programs.generators.len()
            + self
                .programs
                .pending
                .iter()
                .filter(|p| matches!(p.entry, Entry::Generator(_)))
                .count()
    }

    pub(in crate::game) fn named_ai_count(&self) -> usize {
        self.programs.ais.len()
            + self
                .programs
                .pending
                .iter()
                .filter(|p| matches!(p.entry, Entry::Named(_)))
                .count()
    }

    pub(in crate::game) fn has_modules(&self) -> bool {
        self.libraries.module_mode()
    }

    pub(in crate::game) fn library_details(&self) -> Vec<String> {
        let lib = &self.libraries;
        let mut details = Vec::new();
        if lib.module_mode() {
            details.push(format!(
                "Lua modules: {} local, {} exported, {} imported",
                lib.modules.len(),
                lib.public.len(),
                lib.aliases.len()
            ));
        }
        if !lib.templates.is_empty() || !lib.assets.is_empty() {
            details.push(format!(
                "Exports: {} rules templates, {} effect sheets",
                lib.templates.len(),
                lib.assets.len()
            ));
        }
        if !lib.rule_imports.is_empty() || !lib.asset_imports.is_empty() {
            details.push(format!(
                "Imports: {} rules templates, {} effect sheets",
                lib.rule_imports.len(),
                lib.asset_imports.len()
            ));
        }
        for dep in &self.metadata.dependencies {
            let mut line = format!("Requires {}", dep.id);
            if let Some(version) = &dep.version {
                line.push_str(&format!(" version {version}"));
            }
            if let Some(hash) = &dep.sha256 {
                line.push_str(&format!(" SHA-256 {hash}"));
            }
            details.push(line);
        }
        details
    }

    pub(super) fn lua_usage(&self) -> Usage {
        Usage {
            source: self.libraries.usage.source,
            generated: self.programs.usage.generated,
        }
    }

    pub(super) fn charge_rules(&self, retained: &mut RuleFiles) -> Result<(), String> {
        retained.append(&self.rules)?;
        for template in self.libraries.templates.values() {
            retained.append(template)?;
        }
        Ok(())
    }
}

/// Each traversal has one canonical node per (owner, declared name).
/// Local validation leaves external edges unresolved, never missing local ones.
struct Graph<'a> {
    scopes: Vec<&'a Libraries>,
    providers: Option<BTreeMap<&'a str, usize>>,
}

impl<'a> Graph<'a> {
    fn local(lib: &'a Libraries) -> Self {
        Self {
            scopes: vec![lib],
            providers: None,
        }
    }

    fn active(packages: &'a [Arc<ModPackage>]) -> Self {
        Self {
            scopes: packages.iter().map(|p| &p.libraries).collect(),
            providers: Some(
                packages
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.is_shared_eligible())
                    .filter_map(|(i, p)| p.id().map(|id| (id, i)))
                    .collect(),
            ),
        }
    }

    fn provider(&self, id: &str) -> Result<usize, String> {
        self.providers
            .as_ref()
            .and_then(|p| p.get(id))
            .copied()
            .ok_or_else(|| format!("Missing library '{id}'"))
    }

    fn check_modules(&self, owner: usize) -> Result<(), String> {
        let lib = self.scopes[owner];
        if self.providers.is_some() {
            for (id, name) in lib.aliases.values() {
                if !self.scopes[self.provider(id)?].public.contains(name) {
                    return Err(format!(
                        "Library '{id}' does not export Lua module '{name}'"
                    ));
                }
            }
        }
        for name in lib.modules.keys() {
            let mut walk = Walk::default();
            walk.visit(self, owner, name, None)?;
        }
        Ok(())
    }

    fn plan(&self, owner: usize, pending: &Pending) -> Result<(LinkPlan, bool), String> {
        let mut walk = Walk {
            bytes: pending.unit.source().len(),
            ..Walk::default()
        };
        let bindings = walk.edges(self, owner, &pending.unit, &pending.label)?;
        // A distinct unresolved export contributes at least one initializer,
        // even if its body is empty. Check that minimum closure with the real
        // linker. Only a complete plan may ever be bound to a host program.
        let deferred = !walk.external.is_empty();
        let empty = deferred.then(|| Unit::parse("")).transpose()?;
        let modules: Vec<_> = walk
            .order
            .iter()
            .map(|node| Module {
                name: &node.name,
                unit: node
                    .unit
                    .or(empty.as_ref())
                    .expect("external node has a check-only body"),
                bindings: &node.bindings,
            })
            .collect();
        LinkPlan::new(&pending.unit, &modules, &bindings)
            .map(|plan| (plan, deferred))
            .map_err(|why| format!("{}: {why}", pending.label))
    }
}

struct Node<'a> {
    name: String,
    unit: Option<&'a Unit>,
    bindings: BTreeMap<String, usize>,
}

#[derive(Default)]
struct Walk<'a> {
    // None marks an initializer still on the DFS stack.
    nodes: BTreeMap<(usize, &'a str), Option<usize>>,
    order: Vec<Node<'a>>,
    // A provider can only export a distinct local module under its own
    // name. Two aliases for the same export still cost just one node.
    external: BTreeMap<&'a Import, usize>,
    bytes: usize,
}

impl<'a> Walk<'a> {
    fn edges(
        &mut self,
        graph: &Graph<'a>,
        owner: usize,
        unit: &Unit,
        label: &str,
    ) -> Result<BTreeMap<String, usize>, String> {
        let lib = graph.scopes[owner];
        let mut bindings = BTreeMap::new();
        for (name, line) in unit.imports() {
            if bindings.contains_key(name) {
                continue;
            }
            let target = if let Some(import @ (id, export)) = lib.aliases.get(name) {
                if graph.providers.is_none() {
                    let index = *self.external.entry(import).or_insert_with(|| {
                        let index = self.order.len();
                        self.order.push(Node {
                            name: format!("{id}:{export}"),
                            unit: None,
                            bindings: BTreeMap::new(),
                        });
                        index
                    });
                    if self.nodes.len() + self.external.len() > 32 {
                        return Err(format!(
                            "{label} line {line}: Lua closure exceeds 32 modules at '{name}'"
                        ));
                    }
                    bindings.insert(name.to_owned(), index);
                    continue;
                }
                (graph.provider(id)?, export.as_str())
            } else {
                (owner, name)
            };
            let index = self.visit(graph, target.0, target.1, Some((label, line)))?;
            bindings.insert(name.to_owned(), index);
        }
        Ok(bindings)
    }

    fn visit(
        &mut self,
        graph: &Graph<'a>,
        owner: usize,
        name: &str,
        site: Option<(&str, u32)>,
    ) -> Result<usize, String> {
        let at = |why: String| match site {
            Some((label, line)) => format!("{label} line {line}: {why}"),
            None => why,
        };
        let (key, unit) = graph.scopes[owner]
            .modules
            .get_key_value(name)
            .ok_or_else(|| at(format!("Undeclared Lua module '{name}'")))?;
        let node = (owner, key.as_str());
        if let Some(index) = self.nodes.get(&node) {
            return index.ok_or_else(|| at(format!("Circular Lua import of '{name}'")));
        }
        if self.nodes.len() + self.external.len() >= 32
            || unit.source().len() > 256 * 1024 - self.bytes
        {
            return Err(at(format!(
                "Lua closure exceeds 32 modules or 256 KiB at '{name}'"
            )));
        }
        self.bytes += unit.source().len();
        self.nodes.insert(node, None);
        let id = graph.scopes[owner].owner.as_deref();
        let label = id.map_or_else(|| name.to_owned(), |id| format!("{id}:{name}"));
        let bindings = self.edges(graph, owner, unit, &label)?;
        let index = self.order.len();
        self.order.push(Node {
            name: label,
            unit: Some(unit),
            bindings,
        });
        self.nodes.insert(node, Some(index));
        Ok(index)
    }
}

#[derive(Clone)]
pub(super) enum Entry {
    Ai,
    Named(String),
    Gameplay(Script),
    Generator(String),
}

impl Script {
    fn compile(&self, source: &str, plan: Option<&LinkPlan>) -> Result<gameplay::Program, String> {
        let events: Vec<_> = self.events.iter().map(String::as_str).collect();
        let options = gameplay::ProgramOptions {
            api_version: self.api_version,
            buildings: self.buildings,
            houses: self.houses,
            override_victory: self.override_victory,
            hud: self.hud,
        };
        match plan {
            Some(plan) => {
                gameplay::Program::compile_linked(plan, &events, self.every, self.units, options)
            }
            None => {
                gameplay::Program::compile_with(source, &events, self.every, self.units, options)
            }
        }
    }
}

#[derive(Clone)]
struct Pending {
    entry: Entry,
    index: usize,
    label: String,
    unit: Unit,
}

/// Compiled local entries and a sparse list of unbound entries. An entry
/// becomes executable only after all of its own imports have been resolved.
#[derive(Clone, Default)]
pub(super) struct Programs {
    pub(super) ai: Option<Program>,
    pub(super) ais: Vec<Arc<NamedAi>>,
    pub(super) scripts: Vec<gameplay::Program>,
    pub(super) mission_script_index: Option<usize>,
    pub(super) generators: Vec<Arc<Design>>,
    pending: Vec<Pending>,
    // Included in raw-package usage. Replaced with the complete cost on activation.
    deferred_bytes: usize,
    usage: Usage,
}

impl Programs {
    pub(super) fn has_ai(&self) -> bool {
        self.ai.is_some()
            || !self.ais.is_empty()
            || self
                .pending
                .iter()
                .any(|p| matches!(p.entry, Entry::Ai | Entry::Named(_)))
    }

    fn holes(&self, entry: &Entry) -> usize {
        self.pending
            .iter()
            .filter(|p| std::mem::discriminant(&p.entry) == std::mem::discriminant(entry))
            .count()
    }

    pub(super) async fn read(
        &mut self,
        entry: Entry,
        file: &str,
        files: &mut Files,
        lib: &Libraries,
        work: &mut Work,
    ) -> Result<(), String> {
        super::archive::key(file)?;
        let (index, label) = match &entry {
            Entry::Ai => (0, "AI".to_owned()),
            Entry::Named(name) => (self.ais.len(), format!("AI {name}")),
            Entry::Gameplay(script) => {
                let decl_index = self.scripts.len() + self.holes(&entry);
                if script.mission {
                    self.mission_script_index = Some(decl_index);
                }
                (
                    self.scripts.len(),
                    format!("Script {} {file}", decl_index + 1),
                )
            }
            Entry::Generator(name) => (self.generators.len(), name.clone()),
        };
        let source = text(files, file, ".lua").map_err(|why| format!("{label}: {why}"))?;
        work.checkpoint(source.len().max(128 * 1024)).await?;
        let at = |why: String| format!("{label}: {why}");
        if lib.module_mode() {
            let unit = Unit::parse(&source).map_err(at)?;
            if unit.imports().next().is_some() {
                unit.check_linkable(&label)?;
                // Validate subscriptions and profile even without an external provider.
                if let Entry::Gameplay(script) = &entry {
                    script.compile(&source, None).map_err(at)?;
                }
                let index = index + self.holes(&entry);
                self.pending.push(Pending {
                    entry,
                    index,
                    label,
                    unit,
                });
                return Ok(());
            }
        } else {
            glasnost_lua::check_legacy_imports(&source).map_err(at)?;
        }
        self.insert(entry, index, &source, None).map_err(at)
    }

    fn insert(
        &mut self,
        entry: Entry,
        index: usize,
        source: &str,
        plan: Option<&LinkPlan>,
    ) -> Result<(), String> {
        let ai = || match plan {
            Some(plan) => Program::compile_linked(plan),
            None => Program::compile(source),
        };
        match entry {
            Entry::Ai => self.ai = Some(ai()?),
            Entry::Named(name) => self.ais.insert(
                index,
                Arc::new(NamedAi {
                    name,
                    program: ai()?,
                }),
            ),
            Entry::Gameplay(script) => self.scripts.insert(index, script.compile(source, plan)?),
            Entry::Generator(name) => {
                let linked = if let Some(plan) = plan {
                    Some(plan.compile(b"=generator")?)
                } else {
                    glasnost_mapgen::check_script(source)?;
                    None
                };
                self.generators.insert(
                    index,
                    Arc::new(Design {
                        name: format!("Mod {name}"),
                        source: source.to_owned(),
                        linked,
                    }),
                );
            }
        }
        Ok(())
    }

    fn bind(&mut self, p: Pending, plan: &LinkPlan) -> Result<(), String> {
        let index = p.index - self.holes(&p.entry);
        self.insert(p.entry, index, p.unit.source(), Some(plan))
            .map_err(|why| format!("{}: {why}", p.label))
    }

    pub(super) async fn link_local(
        &mut self,
        lib: &Libraries,
        prior: &Budget,
        work: &mut Work,
    ) -> Result<(), String> {
        let graph = Graph::local(lib);
        let mut plans = Vec::new();
        for p in &self.pending {
            let (plan, deferred) = graph.plan(0, p)?;
            self.usage.charge(plan.generated_len())?;
            prior.check_lua(self.usage)?;
            plans.push((plan, deferred));
        }
        for (p, (plan, deferred)) in std::mem::take(&mut self.pending).into_iter().zip(plans) {
            work.checkpoint(plan.generated_len()).await?;
            if deferred {
                plan.validate()
                    .map_err(|why| format!("{}: {why}", p.label))?;
                self.deferred_bytes += plan.generated_len();
                self.pending.push(p);
            } else {
                self.bind(p, &plan)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Resolved {
    pub(super) programs: Programs,
    pub(super) rules: RuleFiles,
    pub(super) effects: Effects,
}

/// Preflight the complete selection before compiling any cross-package
/// closure. Count each entry even if a later package wins a name collision.
pub(super) fn resolve(packages: &[Arc<ModPackage>]) -> Result<Vec<Resolved>, String> {
    let graph = Graph::active(packages);
    let mut usage = Usage::default();
    let mut retained = RuleFiles::default();
    let mut counts = [0usize; 3];
    let mut scripts = 0;
    let mut scheduled = Vec::new();
    for (i, p) in packages.iter().enumerate() {
        p.charge_rules(&mut retained)?;
        let mut local = p.lua_usage();
        local.generated -= p.programs.deferred_bytes;
        usage.include(local, false)?;
        for (total, (count, kind)) in counts.iter_mut().zip([
            (p.named_ai_count(), "AI"),
            (p.generator_count(), "design"),
            (p.maps.len(), "map"),
        ]) {
            *total += count;
            if *total > super::MAX_NAMED {
                return Err(format!(
                    "{} brings the total above 16 {kind}s. Disable a mod.",
                    p.name
                ));
            }
        }
        scripts += p.script_count();
        if scripts > gameplay::MAX_SCRIPTS {
            return Err(format!(
                "{} brings the total to {scripts} gameplay scripts. Disable a mod to use at most {}.",
                p.name,
                gameplay::MAX_SCRIPTS
            ));
        }
        graph
            .check_modules(i)
            .map_err(|why| format!("{}: {why}", p.name))?;
        let mut rules = RuleFiles::default();
        for (id, name) in &p.libraries.rule_imports {
            let template = graph.scopes[graph.provider(id)?]
                .templates
                .get(name)
                .ok_or_else(|| format!("Library '{id}' does not export rules template '{name}'"))?;
            rules.append(template)?;
        }
        rules.append(&p.rules)?;
        let mut effects = Effects::new();
        if let Some(sheet) = &p.vehicle_destroyed {
            effects.push((EffectTrigger::VehicleDestroyed, sheet.clone()));
        }
        effects.extend(p.effects.iter().cloned());
        for ((id, name), trigger) in &p.libraries.asset_imports {
            let sheet = graph.scopes[graph.provider(id)?]
                .assets
                .get(name)
                .ok_or_else(|| format!("Library '{id}' does not export asset '{name}'"))?;
            effects.push((trigger.clone(), sheet.clone()));
        }
        let mut plans = Vec::new();
        for pending in &p.programs.pending {
            let (plan, deferred) = graph.plan(i, pending)?;
            if deferred {
                return Err("Missing Lua provider".into());
            }
            usage.charge(plan.generated_len())?;
            plans.push(plan);
        }
        scheduled.push((
            Resolved {
                programs: p.programs.clone(),
                rules,
                effects,
            },
            plans,
        ));
    }
    scheduled
        .into_iter()
        .map(|(mut resolved, plans)| {
            let programs = &mut resolved.programs;
            for (pending, plan) in std::mem::take(&mut programs.pending).into_iter().zip(plans) {
                programs.bind(pending, &plan)?;
            }
            Ok(resolved)
        })
        .collect()
}
