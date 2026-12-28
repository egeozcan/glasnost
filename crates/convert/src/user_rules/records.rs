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
                || id.trim() != id
                || id.chars().any(char::is_control)
                || crate::names::decode(id).is_none()
            {
                return Err(file.error(
                    record.span,
                    "expected a nonempty type ID in the pack's name encoding (at most 255 bytes)",
                ));
            }
            if ids.folded.contains(&id.to_ascii_lowercase()) {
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

/// Check the links explicitly provided by this file against the final
/// tables. Forward references work without revalidating unrelated pack
/// records when a player changes just a price.
pub(super) fn check_references(r: &Ruleset, file: &File) -> Result<(), String> {
    let Some(sim) = file.patch.get("sim") else {
        return Ok(());
    };
    for group in sim.members().unwrap_or_default() {
        for rec in group.value.members().unwrap_or_default() {
            let check = |field: &str, value: &Node, target: &str, valid: bool| {
                if valid {
                    Ok(())
                } else {
                    let mut path = format!("sim.{}.{}", group.key, rec.key);
                    if !field.is_empty() {
                        path.push('.');
                        path.push_str(field);
                    }
                    Err(file.error(
                        value.span,
                        format!(
                            "{path}: unknown {target} {:?}",
                            value.as_str().unwrap_or_default()
                        ),
                    ))
                }
            };
            let named = |field: &str| rec.value.get(field).and_then(|v| Some((v, v.as_str()?)));
            let weapon = |field: &str, value: &Node| {
                if let Some(id) = value.as_str() {
                    check(field, value, "weapon", r.sim.weapons.contains_key(id))?;
                }
                Ok::<_, String>(())
            };
            match group.key.as_str() {
                "general" if rec.key == "death_weapon" => weapon("", &rec.value)?,
                "projectiles" => {
                    for field in ["airburst_weapon", "shrapnel_weapon"] {
                        if let Some(v) = rec.value.get(field) {
                            weapon(field, v)?;
                        }
                    }
                }
                "weapons" => {
                    if let Some((v, id)) = named("projectile") {
                        check(
                            "projectile",
                            v,
                            "projectile",
                            r.sim.projectiles.contains_key(id),
                        )?;
                    }
                    if let Some((v, id)) = named("warhead") {
                        check("warhead", v, "warhead", r.sim.warheads.contains_key(id))?;
                    }
                }
                "infantry" | "vehicles" | "aircraft" | "buildings" => {
                    for field in [
                        "primary",
                        "secondary",
                        "elite_primary",
                        "elite_secondary",
                        "occupy_weapon",
                        "elite_occupy_weapon",
                    ] {
                        if let Some(v) = rec.value.get(field) {
                            weapon(field, v)?;
                        }
                    }
                    let Some(combat) = rec.value.get("combat") else {
                        continue;
                    };
                    if let Some(v) = combat.get("death_weapon") {
                        weapon("combat.death_weapon", v)?;
                    }
                    for field in ["weapon_slots", "elite_weapon_slots"] {
                        if let Some(Value::Array(slots)) = combat.get(field).map(|v| &v.value) {
                            // spec: S-0308 claim 1 (an empty string is an unused slot).
                            for v in slots {
                                if let Some(id) = v.as_str().filter(|s| !s.is_empty()) {
                                    check(field, v, "weapon", r.sim.weapons.contains_key(id))?;
                                }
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
