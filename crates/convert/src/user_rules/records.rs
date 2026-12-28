//! Explicit edits and additions to simulation tables. A misspelling in
//! a patch must not quietly create a new type with default properties.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_rules::jsonc::{self, Member, Node, Span, Value};
use glasnost_rules::resolve::Resolver;

use super::{File, Kind, MAX_BYTES, object_mut};

pub(super) struct Record {
    pub kind: Kind,
    pub id: String,
    pub copy: Option<String>,
    pub art: Option<String>,
    pub legacy: Option<String>,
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
        // These two maps use strings in the resolved schema, but only
        // the names in the import tables have a meaning in play.
        // spec: S-0107 Import mapping, S-0108 claim 20
        if let Some(rows) = m.value.get("sequences").and_then(Node::members) {
            for row in rows {
                if !crate::sim::SEQUENCE_KINDS
                    .iter()
                    .any(|(key, _)| *key == row.key)
                {
                    return Err((
                        row.key_span,
                        format!("sim.{name}.{id}.sequences: unknown sequence {:?}", row.key),
                    ));
                }
            }
        }
        if let Some(rows) = m
            .value
            .get("econ")
            .and_then(|e| e.get("slot_names"))
            .and_then(Node::members)
        {
            for row in rows {
                if !crate::sim::econ::SLOT_MODEL_BASES.contains(&row.key.as_str()) {
                    return Err((
                        row.key_span,
                        format!(
                            "sim.{name}.{id}.econ.slot_names: unknown slot {:?}",
                            row.key
                        ),
                    ));
                }
            }
        }
        // spec: S-0308 claim 1. The simulation has no 19th slot.
        if let Some(combat) = m.value.get("combat") {
            let limit = crate::sim::WEAPON_SLOTS;
            for field in ["weapon_slots", "elite_weapon_slots"] {
                if let Some(Value::Array(items)) = combat.get(field).map(|v| &v.value)
                    && let Some(extra) = items.get(limit)
                {
                    return Err((
                        extra.span,
                        format!("sim.{name}.{id}.combat.{field}: expected at most {limit} slots"),
                    ));
                }
            }
        }
        let fields = object_mut(&mut m.value)
            .map_err(|_| err("expected a record. Disable individual fields instead"))?;
        let mut copy = None;
        let mut art = None;
        let mut legacy = None;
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
                "$legacy" if replace => legacy = Some(source()?),
                "$legacy" => return Err(err("$legacy is only for replacement snapshots")),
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
            legacy,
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
    // Arrays replace their predecessors wholesale. An object in a new
    // array has no inherited fields to remove, even at the same index.
    if let Value::Array(items) = &patch.value {
        for item in items {
            check_removals(file, item, None)?;
        }
        return Ok(());
    }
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
        if !matches!(
            m.value.value,
            Value::Null | Value::Object(_) | Value::Array(_)
        ) {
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
