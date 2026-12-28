//! Validate the effective links, including copies and numbered slots.
//! A later layer can replace, repair or remove an earlier assignment.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_rules::Resolved;
use glasnost_rules::jsonc::{Member, Node, Value};

use super::{Kind, RuleFiles};
use crate::LegacySources;

struct Link<'a> {
    group: &'a str,
    record: &'a str,
    field: &'static str,
    slot: Option<usize>,
    target: Kind,
    id: &'a str,
}

// An empty field denotes a direct value under sim.general.
fn fields(group: &str, record: &str) -> &'static [(&'static str, Kind)] {
    use Kind::{Countries, Projectiles, Vehicles, Warheads, Weapons};
    match (group, record) {
        ("general", "death_weapon") => &[("", Weapons)],
        ("general", "base_unit") => &[("", Vehicles)],
        ("superweapons", _) => &[("weapon_type", Weapons)],
        ("projectiles", _) => &[("airburst_weapon", Weapons), ("shrapnel_weapon", Weapons)],
        ("weapons", _) => &[("projectile", Projectiles), ("warhead", Warheads)],
        ("infantry" | "vehicles" | "aircraft" | "buildings", _) => &[
            ("owner", Countries),
            ("primary", Weapons),
            ("secondary", Weapons),
            ("elite_primary", Weapons),
            ("elite_secondary", Weapons),
            ("occupy_weapon", Weapons),
            ("elite_occupy_weapon", Weapons),
            ("combat.death_weapon", Weapons),
            ("combat.weapon_slots", Weapons),
            ("combat.elite_weapon_slots", Weapons),
        ],
        _ => &[],
    }
}

fn field_value<'a>(record: &'a Node, field: &str) -> Option<&'a Node> {
    if field.is_empty() {
        Some(record)
    } else {
        field.split('.').try_fold(record, Node::get)
    }
}

fn record_links<'a>(group: &'a str, rec: &'a Member) -> impl Iterator<Item = Link<'a>> {
    fields(group, &rec.key)
        .iter()
        .flat_map(move |&(field, target)| {
            let (values, array) = match field_value(&rec.value, field) {
                Some(Node {
                    value: Value::Array(items),
                    ..
                }) => (items.as_slice(), true),
                Some(v) => (std::slice::from_ref(v), false),
                None => (&[][..], false),
            };
            values.iter().enumerate().filter_map(move |(i, v)| {
                let id = v.as_str()?;
                // spec: S-0308 claim 1 (an empty string is an unused slot).
                if target == Kind::Weapons && array && id.is_empty() {
                    return None;
                }
                Some(Link {
                    group,
                    record: &rec.key,
                    field,
                    slot: array.then_some(i),
                    target,
                    id,
                })
            })
        })
}

fn links(sim: Option<&Node>) -> impl Iterator<Item = Link<'_>> {
    sim.and_then(Node::members)
        .unwrap_or_default()
        .iter()
        .flat_map(|group| {
            group
                .value
                .members()
                .unwrap_or_default()
                .iter()
                .flat_map(move |rec| record_links(&group.key, rec))
        })
}

// spec: S-0004 claim 8. The importer can retain a full reference to
// a type whose stored name was shortened. Keep only the unresolved
// links, never a second copy of the converted gameplay tree.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Unresolved {
    group: String,
    record: String,
    field: &'static str,
    slot: Option<usize>,
    id: String,
}

impl Link<'_> {
    fn at(&self, record: &str) -> Unresolved {
        Unresolved {
            group: self.group.into(),
            record: record.into(),
            field: self.field,
            slot: self.slot,
            id: self.id.into(),
        }
    }

    fn error(&self, files: &RuleFiles, label: &str) -> String {
        let mut path = format!("sim.{}.{}", self.group, self.record);
        if !self.field.is_empty() {
            path.push('.');
            path.push_str(self.field);
        }
        if let Some(i) = self.slot {
            path.push_str(&format!("[{i}]"));
        }
        let why = format!("{path}: unknown {label} {:?}", self.id);
        for f in files.active().iter().rev() {
            let record = f
                .patch
                .get("sim")
                .and_then(|s| s.get(self.group))
                .and_then(|g| g.get(self.record));
            let Some(record) = record else { continue };
            if let Some(v) = field_value(record, self.field) {
                let span = match (&v.value, self.slot) {
                    (Value::Array(items), Some(i)) => items.get(i).map_or(v.span, |v| v.span),
                    _ => v.span,
                };
                return f.error(span, why);
            }
            // A copy may have kept a bad link even if its source was repaired.
            if f.records
                .iter()
                .any(|r| r.kind.key() == self.group && r.id == self.record && r.copy.is_some())
            {
                return f.error(record.span, why);
            }
        }
        files.diagnostic_text(&why)
    }
}

pub(super) struct LegacyLinks(BTreeSet<Unresolved>);

impl LegacyLinks {
    pub fn read(sim: Option<&Node>) -> Self {
        let targets: BTreeMap<_, BTreeSet<_>> = [Kind::Weapons, Kind::Warheads, Kind::Projectiles]
            .into_iter()
            .map(|kind| {
                let names = sim
                    .and_then(|s| s.get(kind.key()))
                    .and_then(Node::members)
                    .unwrap_or_default()
                    .iter()
                    .map(|m| m.key.as_str())
                    .collect();
                (kind, names)
            })
            .collect();
        Self(
            links(sim)
                .filter(|l| {
                    targets
                        .get(&l.target)
                        .is_some_and(|ids| !ids.contains(l.id))
                })
                .map(|l| l.at(l.record))
                .collect(),
        )
    }

    pub fn check(&self, files: &RuleFiles, resolved: &Resolved) -> Result<LegacySources, String> {
        // Follow gameplay copies back through earlier layers. Choosing
        // different presentation data must never change this decision.
        let mut sources = BTreeMap::new();
        for f in files.active() {
            for rec in &f.records {
                let key = rec.kind.key();
                let source = if let Some(from) = rec.copy.as_deref() {
                    sources.get(&(key, from)).copied().unwrap_or(from)
                } else if let Some(legacy) = rec.legacy.as_deref() {
                    legacy
                } else {
                    continue;
                };
                sources.insert((key, rec.id.as_str()), source);
            }
        }
        let mut used = LegacySources::new();
        let r = &resolved.ruleset;
        for link in links(resolved.tree.get("sim")) {
            let id = link.id;
            let (label, valid) = match link.target {
                Kind::Weapons => ("weapon", r.sim.weapons.contains_key(id)),
                Kind::Projectiles => ("projectile", r.sim.projectiles.contains_key(id)),
                Kind::Warheads => ("warhead", r.sim.warheads.contains_key(id)),
                Kind::Vehicles | Kind::Countries => (
                    if link.target == Kind::Vehicles {
                        "vehicle"
                    } else {
                        "country"
                    },
                    r.types
                        .get(link.target.key())
                        .is_some_and(|types| types.contains_key(id)),
                ),
                _ => unreachable!("only checked gameplay links"),
            };
            if valid {
                continue;
            }
            let source = sources
                .get(&(link.group, link.record))
                .copied()
                .unwrap_or(link.record);
            if !self.0.contains(&link.at(source)) {
                return Err(link.error(files, label));
            }
            if source != link.record {
                used.entry(link.group.into())
                    .or_default()
                    .insert(link.record.into(), source.into());
            }
        }
        Ok(used)
    }
}
