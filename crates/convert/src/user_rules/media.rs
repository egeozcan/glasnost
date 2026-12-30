//! The pack's graphics and sound records are indexed by *import* order.
//! Align them with the resolved IDs without changing any simulation fields.

use std::collections::BTreeMap;

use glasnost_rules::jsonc;
use glasnost_rules::schema::Ruleset;
use glasnost_rules::{ResolveOptions, Resolved, de};

use super::{Kind, RuleFiles};
use crate::Import;
use crate::layers::{ColourDef, How, SideRec, TypeRec};
use crate::names::{decode, encode};

struct Alias {
    source: String,
    explicit: bool,
}
type Aliases = BTreeMap<Kind, BTreeMap<String, Alias>>;

impl RuleFiles {
    fn aliases(&self) -> Aliases {
        let mut aliases = Aliases::new();
        for f in self.active() {
            for a in &f.records {
                let Some(source) = a.art.as_ref().or(a.copy.as_ref()) else {
                    continue;
                };
                let group = aliases.entry(a.kind).or_default();
                let source = if a.art.is_none() {
                    group.get(source).map_or(source, |a| &a.source)
                } else {
                    source
                };
                group.insert(
                    a.id.clone(),
                    Alias {
                        source: source.clone(),
                        explicit: a.art.is_some(),
                    },
                );
            }
        }
        aliases
    }

    /// Resolve a particular map and bind the selected pack's media.
    /// A replacement uses the import only for checking legacy links
    /// and looking up presentation data. Never merge its gameplay.
    pub fn resolve_import(
        &self,
        import: &mut Import,
        layers: glasnost_rules::layers::Layers,
        options: ResolveOptions,
        keep_tree: bool,
    ) -> Result<Resolved, String> {
        let legacy = (!self.is_empty())
            .then(|| super::references::LegacyLinks::read(import.tree.get("sim")));
        let empty = || jsonc::object(std::iter::empty());
        let base = if self.active().first().is_some_and(|f| f.replace) {
            if !keep_tree && let jsonc::Value::Object(fields) = &mut import.tree.value {
                fields.retain(|m| matches!(m.key.as_str(), "ini_globals" | "art_sections"));
                import.provenance = Default::default();
            }
            (empty(), Default::default())
        } else if keep_tree {
            (import.tree.clone(), import.provenance.clone())
        } else {
            (
                std::mem::replace(&mut import.tree, empty()),
                std::mem::take(&mut import.provenance),
            )
        };
        let r = self.resolve(base, layers, options)?;
        if let Some(legacy) = legacy {
            import.legacy_sources = legacy.check(self, &r)?;
            bind(import, &r.ruleset, &self.aliases()).map_err(|why| self.diagnostic_text(&why))?;
        }
        Ok(r)
    }

    /// For the sound catalog only, after building the simulation and its
    /// hash. Reuse pack voices and reports for a variant or replacement.
    pub fn attach_sound_names(&self, import: &Import, rules: &mut Ruleset) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        if self.active()[0].replace {
            if let Some(raw) = import.tree.get("ini_globals") {
                rules.ini_globals = de::from_node(raw).map_err(|e| e.to_string())?;
            }
            if let Some(raw) = import.tree.get("art_sections") {
                rules.art_sections = de::from_node(raw).map_err(|e| e.to_string())?;
            }
        }
        for kind in Kind::all() {
            let Some(types) = rules.types.get_mut(kind.key()) else {
                continue;
            };
            let Some(reg) = import.outcome.registries.get(&kind) else {
                continue;
            };
            for t in types.values_mut().filter(|t| t.created == "user") {
                if let Some(record) = reg.get(t.index as usize) {
                    t.ini = record
                        .keys
                        .iter()
                        .filter_map(|(k, v)| Some((encode(k), encode(v.value.as_deref()?))))
                        .collect();
                }
            }
        }
        Ok(())
    }
}

fn bind(import: &mut Import, rules: &Ruleset, aliases: &Aliases) -> Result<(), String> {
    let outcome = &mut import.outcome;
    for kind in Kind::all().filter(|&k| k != Kind::Smudges) {
        let reg = outcome.registries.entry(kind).or_default();
        let names = rules
            .registries
            .get(kind.key())
            .map_or(&[][..], Vec::as_slice);
        // spec: S-0406 claims 10 and 11. Copies, replacements and edits
        // must preload the overlay the resolved building actually places.
        if kind == Kind::Buildings {
            let overlays = rules
                .registries
                .get("overlays")
                .map_or(&[][..], Vec::as_slice);
            outcome.building_overlays = names
                .iter()
                .enumerate()
                .filter_map(|(i, id)| {
                    let name = rules.sim.buildings.get(id)?.econ.to_overlay.as_deref()?;
                    let target = overlays.iter().position(|o| o.eq_ignore_ascii_case(name))?;
                    Some((i, Some(target)))
                })
                .collect();
        }
        // spec: S-0112 claims 4, 10 and 12. The pack's Image history
        // doesn't include player edits. Preload and draw the same runs
        // as the simulation, including a cleared run or a copied type.
        if kind == Kind::Tiberiums {
            import.resource_runs = Some(
                names
                    .iter()
                    .map(|id| rules.sim.tiberiums.get(id).and_then(|t| t.image_run))
                    .collect(),
            );
        }
        let keys = crate::emit::type_keys(reg);
        if kind == Kind::Overlays {
            // spec: S-0009 claim 12 and Constants. Keep unaddressable
            // entries already in the pack when reloading its snapshot.
            // A new ID must fit in a cell, even in a replacement.
            let limit = usize::from(glasnost_map::NO_OVERLAY);
            for (i, id) in names.iter().enumerate().skip(limit) {
                if keys.get(i) != Some(id) {
                    return Err(format!(
                        "sim.overlays.{id}: new overlay indices must be in 0..=254"
                    ));
                }
            }
            import.overlay_types = names
                .iter()
                .take(limit)
                .map(|id| rules.sim.overlays.get(id).cloned().unwrap_or_default())
                .collect();
        }
        if names == keys && !aliases.contains_key(&kind) {
            continue;
        }
        let indices: BTreeMap<_, _> = keys.into_iter().enumerate().map(|(i, k)| (k, i)).collect();
        let mut folded = BTreeMap::new();
        let mut records = Vec::with_capacity(names.len());
        let mut arts = BTreeMap::new();
        let mut turrets = BTreeMap::new();
        for (i, id) in names.iter().enumerate() {
            // spec: S-0004 claims 8 and 10. A pack can already have
            // names differing only in ASCII case. Keep those exact IDs,
            // but never introduce a new ambiguous pair.
            if let Some(other) = folded.insert(id.to_ascii_lowercase(), id)
                && !(indices.contains_key(other) && indices.contains_key(id))
            {
                return Err(format!(
                    "sim.{}.{id} is already registered as {other:?}",
                    kind.key()
                ));
            }
            if !indices.contains_key(id) && (id.trim() != id || id.chars().any(char::is_control)) {
                return Err(format!("invalid new type ID in sim.{}: {id:?}", kind.key()));
            }
            let alias = aliases.get(&kind).and_then(|a| a.get(id));
            let original = alias.map_or(id, |a| &a.source);
            let name = decode(id).ok_or_else(|| format!("unreadable {} ID", kind.key()))?;
            if let Some(&j) = indices.get(original) {
                let mut record = reg[j].clone();
                if record.name != name || original != id {
                    import.art_sources.insert(
                        (kind, i),
                        crate::ArtSource {
                            id: original.clone(),
                            name: record.name,
                        },
                    );
                }
                record.name = name;
                records.push(record);
                if let Some(art) = import.arts.get(&(kind, j)) {
                    arts.insert((kind, i), art.clone());
                }
                if kind == Kind::Vehicles
                    && let Some(table) = import.turret_tables.get(&j)
                {
                    turrets.insert(i, *table);
                }
            } else {
                // A copy of a fresh weapon can intentionally inherit no
                // media. A misspelled alias must not silently do the same.
                if alias.is_some_and(|a| a.explicit)
                    || matches!(
                        kind,
                        Kind::Infantry | Kind::Vehicles | Kind::Aircraft | Kind::Buildings
                    )
                {
                    return Err(format!(
                        "sim.{}.{id}: no matching pack type {original:?}. Set $art to a pack ID of this kind",
                        kind.key()
                    ));
                }
                records.push(TypeRec {
                    name,
                    created_in: 0,
                    how: How::List,
                    reads: vec![],
                    keys: BTreeMap::new(),
                    side: None,
                });
            }
        }
        *reg = records;
        import.arts.retain(|(k, _), _| *k != kind);
        import.arts.append(&mut arts);
        if kind == Kind::Vehicles {
            import.turret_tables = turrets;
        }
    }
    // spec: S-0103 claims 4 and 5. Rendering looks up these colours
    // by their definition position.
    outcome.colours = rules
        .colours
        .iter()
        .map(|c| ColourDef {
            name: decode(&c.name).unwrap_or_else(|| c.name.as_bytes().to_vec()),
            hsv: c.hsv,
            layer: 0,
            line: 0,
        })
        .collect();
    let countries = rules
        .registries
        .get("countries")
        .map_or(&[][..], Vec::as_slice);
    outcome.sides = rules
        .sides
        .iter()
        .map(|side| SideRec {
            name: decode(&side.name).unwrap_or_else(|| side.name.as_bytes().to_vec()),
            members: side
                .members
                .iter()
                .filter_map(|n| countries.iter().position(|c| c == n))
                .collect(),
        })
        .collect();
    Ok(())
}
