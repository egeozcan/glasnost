//! Explicit edits and additions to simulation tables. A misspelling in
//! a patch must not quietly create a new type with default properties.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_rules::jsonc::{self, Member, Node, Span, Value};
use glasnost_rules::resolve::Resolver;
use glasnost_rules::schema::Ruleset;

use super::{File, Kind, MAX_BYTES, object_mut};

pub(super) struct Record {
    pub kind: Kind,
    pub id: String,
    pub copy: Option<String>,
    pub art: Option<String>,
    new: bool,
    span: Span,
}

pub(super) fn read(
    section: &mut Member,
    replace: bool,
    out: &mut Vec<Record>,
) -> Result<(), (Span, String)> {
    let name = section.key.as_str();
    let Some(kind) = Kind::all().find(|k| k.key() == name && *k != Kind::Smudges) else {
        match name {
            "general" | "land_types" => {}
            "behaviours" | "difficulty" => {
                for row in section.value.members().unwrap_or_default() {
                    let known = if name == "behaviours" {
                        crate::sim::BEHAVIOURS.iter().any(|(n, _)| *n == row.key)
                    } else {
                        matches!(row.key.as_str(), "easy" | "normal" | "difficult")
                    };
                    if !known {
                        return Err((
                            row.key_span,
                            format!("unknown sim.{name} row {:?}", row.key),
                        ));
                    }
                }
            }
            _ => return Err((section.key_span, format!("unknown sim section {name:?}"))),
        }
        return Ok(());
    };
    let span = section.value.span;
    let group = object_mut(&mut section.value)
        .map_err(|_| (span, format!("sim.{name} must be an object")))?;
    for m in group {
        let span = m.key_span;
        let id = &m.key;
        let err = |why: &str| (span, format!("sim.{name}.{id}: {why}"));
        let fields = object_mut(&mut m.value)
            .map_err(|_| err("expected a record. Disable individual fields instead"))?;
        let mut copy = None;
        let mut art = None;
        let mut new = false;
        for f in fields.iter() {
            let source = || {
                f.value
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 255)
                    .map(str::to_owned)
                    .ok_or_else(|| err("expected a nonempty source ID of at most 255 bytes"))
            };
            match f.key.as_str() {
                "$new" if matches!(f.value.value, Value::Bool(true)) => new = true,
                "$copy" => copy = Some(source()?),
                "$art" => art = Some(source()?),
                k if k.starts_with('$') => return Err(err("use $new: true, $copy or $art")),
                _ => {}
            }
        }
        if (replace && (new || copy.is_some())) || (new && copy.is_some()) {
            return Err(err("use $new or $copy only once in patch mode"));
        }
        if art.is_some() && !(replace || new || copy.is_some()) {
            return Err(err("$art belongs on a new definition"));
        }
        fields.retain(|f| !f.key.starts_with('$'));
        out.push(Record {
            kind,
            id: id.clone(),
            copy,
            art,
            new: replace || new,
            span,
        });
    }
    Ok(())
}

#[derive(Default)]
struct Names {
    order: Vec<String>,
    exact: BTreeSet<String>,
    folded: BTreeSet<String>,
}

impl Names {
    fn insert(&mut self, id: &str) {
        self.order.push(id.to_owned());
        self.exact.insert(id.to_owned());
        self.folded.insert(id.to_ascii_lowercase());
    }
}

pub(super) struct Registry {
    kinds: BTreeMap<Kind, Names>,
    copy_budget: usize,
}

impl Registry {
    pub fn new(base: &Node) -> Self {
        let mut kinds = BTreeMap::new();
        for kind in Kind::all() {
            let mut ids = Names::default();
            if let Some(Value::Array(entries)) = base
                .get("registries")
                .and_then(|r| r.get(kind.key()))
                .map(|n| &n.value)
            {
                for id in entries.iter().filter_map(Node::as_str) {
                    ids.insert(id);
                }
            }
            kinds.insert(kind, ids);
        }
        Self {
            kinds,
            copy_budget: MAX_BYTES,
        }
    }

    pub fn apply(&mut self, resolver: &mut Resolver, file: &File) -> Result<(), String> {
        // Prepare all copies from the previous layer. Only then make new
        // IDs visible and merge the file's own fields over their copies.
        let mut copies = BTreeMap::<Kind, Vec<(String, Node)>>::new();
        for record in &file.records {
            let Record {
                kind,
                id,
                copy,
                new,
                span,
                ..
            } = record;
            let ids = &self.kinds[kind];
            let err = |why: &str| file.error(*span, format!("sim.{}.{id}: {why}", kind.key()));
            if let Some(from) = copy {
                if !ids.exact.contains(from) {
                    return Err(err(&format!(
                        "unknown $copy source {from:?} in the preceding layer"
                    )));
                }
                let previous = resolver
                    .tree()
                    .get("sim")
                    .and_then(|s| s.get(kind.key()))
                    .and_then(|k| k.get(from));
                if let Some(node) = previous {
                    self.copy_budget = self
                        .copy_budget
                        .checked_sub(jsonc::write(node).len())
                        .ok_or_else(|| err("copied records exceed 16 MiB"))?;
                    copies
                        .entry(*kind)
                        .or_default()
                        .push((id.clone(), node.clone()));
                }
            } else if !new && !ids.exact.contains(id) {
                return Err(err("unknown ID. Check spelling or declare $new or $copy"));
            }
        }
        let mut types = BTreeMap::<Kind, Vec<(String, Node)>>::new();
        for record in &file.records {
            if !record.new && record.copy.is_none() {
                continue;
            }
            let kind = record.kind;
            let id = &record.id;
            let ids = self
                .kinds
                .get_mut(&kind)
                .expect("all kinds are initialized");
            // spec: S-0004 claim 2, S-0006 claim 5. A snapshot of
            // an import may contain the unnamed particle.
            let unnamed = file.replace && kind == Kind::Particles;
            if (id.is_empty() && !unnamed)
                || id.len() > 255
                // spec: S-0003 claim 12, S-0004 claim 13. In a
                // snapshot even a space can be a registered name.
                || (!file.replace && (id.trim() != id || id.chars().any(char::is_control)))
                || crate::names::decode(id).is_none()
            {
                return Err(file.error(
                    record.span,
                    "expected a nonempty type ID in the pack's name encoding (at most 255 bytes)",
                ));
            }
            // For a replacement, check against the actual map's
            // original registrations when binding the pack.
            if !file.replace && ids.folded.contains(&id.to_ascii_lowercase()) {
                return Err(file.error(
                    record.span,
                    format!("sim.{}.{id} is already registered", kind.key()),
                ));
            }
            let meta = jsonc::object([
                ("index".to_owned(), jsonc::integer(ids.order.len() as i128)),
                ("created".to_owned(), jsonc::string("user")),
            ]);
            ids.insert(id);
            types.entry(kind).or_default().push((id.clone(), meta));
        }
        let src = file.source();
        if !types.is_empty() {
            let registries = jsonc::object(types.keys().map(|k| {
                (
                    k.key().to_owned(),
                    jsonc::array(self.kinds[k].order.iter().map(jsonc::string).collect()),
                )
            }));
            let grouped = |groups: BTreeMap<Kind, Vec<(String, Node)>>| {
                jsonc::object(
                    groups
                        .into_iter()
                        .map(|(k, records)| (k.key().to_owned(), jsonc::object(records))),
                )
            };
            let additions = jsonc::object([
                ("registries".to_owned(), registries),
                ("types".to_owned(), grouped(types)),
                ("sim".to_owned(), grouped(copies)),
            ]);
            resolver
                .apply_node(&additions, &src)
                .map_err(|e| e.to_string())?;
        }
        check_removals(file, &file.patch, Some(resolver.tree()))?;
        resolver
            .apply_node(&file.patch, &src)
            .map_err(|e| e.to_string())
    }
}

// The resolver discards tombstones before deserialization. Catch typos in
// removals here, while the key and its original location are still known.
fn check_removals(file: &File, patch: &Node, before: Option<&Node>) -> Result<(), String> {
    let Some(edits) = patch.members() else {
        return Ok(());
    };
    // Index wide tables once. A snapshot can have thousands of entries.
    let existing = before.and_then(Node::members).unwrap_or_default();
    let index = (edits.len() > 8 && existing.len() > 32).then(|| {
        existing
            .iter()
            .map(|m| (&m.key, &m.value))
            .collect::<BTreeMap<_, _>>()
    });
    for m in edits {
        if !matches!(m.value.value, Value::Null | Value::Object(_)) {
            continue;
        }
        let prior = match &index {
            Some(values) => values.get(&m.key).copied(),
            None => before.and_then(|n| n.get(&m.key)),
        };
        if matches!(m.value.value, Value::Null)
            && prior.is_none_or(|n| matches!(n.value, Value::Null))
        {
            return Err(file.error(
                m.key_span,
                format!("cannot remove absent field {:?}", m.key),
            ));
        }
        check_removals(file, &m.value, prior)?;
    }
    Ok(())
}

// spec: S-0004 claim 8. An imported link can still have its full
// spelling when the stored type name was truncated. Preserve such a
// link only in the same field and slot of the same original (or copy).
// Removing a previously valid target must still be an error.
fn legacy_link(
    sim: &Node,
    file: &File,
    path: &[&str],
    slot: Option<usize>,
    target: Kind,
    id: &str,
) -> bool {
    if matches!(target, Kind::Countries | Kind::Vehicles)
        || sim
            .get(target.key())
            .is_some_and(|group| group.get(id).is_some())
    {
        return false;
    }
    let alias = file
        .records
        .iter()
        .find(|r| r.kind.key() == path[0] && r.id == path[1])
        .and_then(|r| r.art.as_deref());
    let Some(value) = path.iter().enumerate().try_fold(sim, |node, (i, key)| {
        node.get(if i == 1 { alias.unwrap_or(key) } else { key })
    }) else {
        return false;
    };
    match (slot, &value.value) {
        (Some(i), Value::Array(items)) => items.get(i).and_then(Node::as_str) == Some(id),
        (None, _) => value.as_str() == Some(id),
        _ => false,
    }
}

/// Check the links explicitly provided by this file against the final
/// tables. Forward references work without revalidating unrelated pack
/// records when a player changes just a price.
pub(super) fn check_references(
    r: &Ruleset,
    file: &File,
    original: Option<&Node>,
) -> Result<(), String> {
    let Some(sim) = file.patch.get("sim") else {
        return Ok(());
    };
    let check = |path: &[&str], value: &Node, target: Kind| {
        let one = |v: &Node, slot: Option<usize>| {
            let Some(id) = v.as_str() else { return Ok(()) };
            let (label, valid) = match target {
                Kind::Weapons => {
                    // spec: S-0308 claim 1 (an empty string is an unused slot).
                    (
                        "weapon",
                        slot.is_some() && id.is_empty() || r.sim.weapons.contains_key(id),
                    )
                }
                Kind::Projectiles => ("projectile", r.sim.projectiles.contains_key(id)),
                Kind::Warheads => ("warhead", r.sim.warheads.contains_key(id)),
                Kind::Vehicles | Kind::Countries => (
                    if target == Kind::Vehicles {
                        "vehicle"
                    } else {
                        "country"
                    },
                    r.types
                        .get(target.key())
                        .is_some_and(|types| types.contains_key(id)),
                ),
                _ => unreachable!("only checked gameplay links"),
            };
            if valid || original.is_some_and(|s| legacy_link(s, file, path, slot, target, id)) {
                return Ok(());
            }
            Err(file.error(
                v.span,
                format!("sim.{}: unknown {label} {id:?}", path.join(".")),
            ))
        };
        if let Value::Array(entries) = &value.value {
            for (i, v) in entries.iter().enumerate() {
                one(v, Some(i))?;
            }
            Ok(())
        } else {
            one(value, None)
        }
    };
    for group in sim.members().unwrap_or_default() {
        for rec in group.value.members().unwrap_or_default() {
            let g = group.key.as_str();
            let name = rec.key.as_str();
            let named = |field: &str, target| {
                if let Some(v) = rec.value.get(field) {
                    check(&[g, name, field], v, target)?;
                }
                Ok::<_, String>(())
            };
            match g {
                "general" if name == "death_weapon" => {
                    check(&[g, name], &rec.value, Kind::Weapons)?
                }
                "general" if name == "base_unit" => check(&[g, name], &rec.value, Kind::Vehicles)?,
                "superweapons" => named("weapon_type", Kind::Weapons)?,
                "projectiles" => {
                    for field in ["airburst_weapon", "shrapnel_weapon"] {
                        named(field, Kind::Weapons)?;
                    }
                }
                "weapons" => {
                    named("projectile", Kind::Projectiles)?;
                    named("warhead", Kind::Warheads)?;
                }
                "infantry" | "vehicles" | "aircraft" | "buildings" => {
                    named("owner", Kind::Countries)?;
                    for field in [
                        "primary",
                        "secondary",
                        "elite_primary",
                        "elite_secondary",
                        "occupy_weapon",
                        "elite_occupy_weapon",
                    ] {
                        named(field, Kind::Weapons)?;
                    }
                    if let Some(combat) = rec.value.get("combat") {
                        for field in ["death_weapon", "weapon_slots", "elite_weapon_slots"] {
                            if let Some(v) = combat.get(field) {
                                check(&[g, name, "combat", field], v, Kind::Weapons)?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
