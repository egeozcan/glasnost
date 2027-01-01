//! Resolve materials once per installed theater, using the same import and
//! registration order as a fresh game. Never bake pack indices into a script.

use std::collections::BTreeMap;

use glasnost_convert::{
    art::TypeArt,
    game::{LoadOptions, load_with},
    kinds::Kind as ConvertKind,
    map::to_vfs_theater,
    theater::Catalogue,
};
use glasnost_map::{
    NO_OVERLAY, NO_TILE, Theater,
    terrain::{Roles, TileCatalogue, land, land_of_code},
};
use glasnost_rules::{layers::Layers, sim::LocomotionClass};
use glasnost_sim::{
    consts::LOW_MULTIPLIER,
    load::{NEUTRAL, SPECIAL},
    rules::{BuildingRules, SimRules},
    superweapons::SwKind,
};
use glasnost_vfs::Vfs;

use crate::field::Material;

/// Authored tile indices (before S-0009 claim 8), verified flat overlays,
/// and pack-independent v2 decorative/tactical assets.
/// Cache only for the lifetime of the install from which this was read.
#[derive(Clone, Debug)]
pub struct Palette {
    pub(super) theater: Theater,
    pub(super) clear: i32,
    pub(super) water: i32,
    pub(super) rough: i32,
    pub(super) sand: i32,
    pub(super) green: i32,
    pub(super) pave: i32,
    pub(super) ramps: [Option<i32>; 16],
    pub(super) ore: Vec<u8>,
    pub(super) gems: Vec<u8>,
    pub(super) trees: Vec<String>,
    pub(super) neutral_house: Option<String>,
    pub(super) oil_derrick: Option<String>,
    pub(super) tech_buildings: Vec<(String, String)>,
    pub(super) structure_foundations: BTreeMap<String, (i32, i32)>,
}

fn is_ascii_id(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !bytes.eq_ignore_ascii_case(b"none")
}

// A set can have grown since the maps that target it were authored.
// spec: S-0009 claim 8 (LastTilesInSet and tile translation)
fn authored(catalogue: &Catalogue, tile: i32) -> Option<i32> {
    let (set, position) = catalogue.locate(tile)?;
    let raw = catalogue
        .tilesets
        .iter()
        .take_while(|s| s.number != set.number)
        .try_fold(position - 1, |n, s| {
            n.checked_add(s.authored.unwrap_or(s.count).max(0))
        })?;
    (raw != NO_TILE && catalogue.translate(raw) == tile).then_some(raw)
}

fn in_ground_smoothing(r: Roles, tile: i32, family: Option<(i32, i32)>) -> bool {
    let within = |start: i32, count| start >= 0 && tile >= start && tile - start < count;
    let pairs = [
        (r.rough_ground, r.rough_transition),
        (r.sand_ground, r.sand_transition),
        (r.green_ground, r.green_transition),
        (r.pave_ground, r.pave_transition),
    ];
    pairs.into_iter().enumerate().any(|(i, (base, edge))| {
        // Only rough smoothing is active with an unset transition role.
        !((i != 0 && edge < 0)
            || family == Some((base, edge))
            || (tile != base && !within(edge, 16)))
    })
}

// spec: S-0010 claims 10–11. The loader smooths fixed ranges, even when
// a bad tileset count makes them spill into the next set. Clear and water
// must stay put. A decorative tile may only change within its own family.
fn unambiguous(r: Roles, tile: i32, family: Option<(i32, i32)>) -> bool {
    let within = |start: i32, count| start >= 0 && tile >= start && tile - start < count;
    if within(r.ramp, 20) || within(r.smooth_ramp, 12) {
        return false;
    }
    !in_ground_smoothing(r, tile, family)
}

// spec: S-0211 claims 11–12. Normal routes require open ground in
// addition to positive movement multipliers.
fn walkable(rules: &SimRules, ground: u8) -> bool {
    use LocomotionClass::{Foot, Track, Wheel};
    !matches!(ground, land::BEACH | land::WATER)
        && [Foot, Track, Wheel]
            .into_iter()
            .all(|class| rules.multiplier(ground, class).to_f64().gt(LOW_MULTIPLIER))
}

// spec: S-0112 and S-0401 (flat resource runs), S-0009 claim 12 (placement)
fn resource(rules: &SimRules, index: usize) -> Option<Vec<u8>> {
    let types = &rules.econ.resource.tiberiums;
    let resource = types.get(index)?;
    let [base, flat, _] = resource.run?;
    if resource.value <= 0 || base < 0 || flat <= 0 {
        return None;
    }
    let end = base.checked_add(flat)?.min(i32::from(NO_OVERLAY));
    let variants: Vec<_> = (base..end)
        .filter(|&i| {
            let Some(o) = rules.overlays.get(i as usize) else {
                return false;
            };
            let ground = if o.land == land::CLEAR {
                land::TIBERIUM
            } else {
                o.land
            };
            o.tiberium
                && !o.crate_
                && !o.crushable
                && !o.rock
                && !o.wall
                && (o.has_art || o.cell_anim.is_some())
                && walkable(rules, ground)
                && !types[..index].iter().any(|t| {
                    t.run.is_some_and(|[p, f, s]| {
                        i >= p && i < p.saturating_add(f).saturating_add(s)
                    })
                })
        })
        .map(|i| i as u8)
        .collect();
    (!variants.is_empty()).then_some(variants)
}

impl Palette {
    /// Load from a private copy of the mount. This can switch its theater
    /// search order. No map data or custom script is read from the install.
    pub async fn load(vfs: &mut Vfs, theater: Theater) -> Result<Self, String> {
        let name = to_vfs_theater(theater).identifier();
        let map = format!("[Map]\nTheater={name}\nSize=0,0,4,4\nLocalSize=0,0,4,4\n");
        let inputs = load_with(
            vfs,
            map.into_bytes(),
            "map generator".into(),
            Layers::REFERENCE,
            LoadOptions {
                diagnostics: false,
                retain_tile_files: false,
            },
        )
        .await
        .inputs;
        let tiles = inputs
            .tiles
            .ok_or("Missing theater data. Try another theater.")?;
        let resolved = inputs
            .resolved
            .map_err(|_| "Cannot load terrain rules for this install")?;
        let rules = SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash);
        Self::resolve_with(
            theater,
            &inputs.catalogue,
            &tiles,
            &rules,
            Some(&inputs.import.arts),
        )
    }

    #[cfg(test)]
    fn resolve(
        theater: Theater,
        cat: &Catalogue,
        tiles: &TileCatalogue,
        rules: &SimRules,
    ) -> Result<Self, String> {
        Self::resolve_with(theater, cat, tiles, rules, None)
    }

    fn resolve_with(
        theater: Theater,
        cat: &Catalogue,
        tiles: &TileCatalogue,
        rules: &SimRules,
        arts: Option<&BTreeMap<(ConvertKind, usize), TypeArt>>,
    ) -> Result<Self, String> {
        let roles = cat.roles;
        let flat = |tile| {
            let cell = tiles.tile_cell(tile, 0)?;
            (cell.slope == 0).then(|| land_of_code(cell.terrain_code))
        };
        let clear = authored(cat, roles.clear)
            .filter(|_| {
                unambiguous(roles, roles.clear, None)
                    && flat(roles.clear) == Some(land::CLEAR)
                    && rules.land[land::CLEAR as usize].buildable
                    && walkable(rules, land::CLEAR)
            })
            .ok_or("This theater has no usable clear ground")?;
        let water = authored(cat, roles.water)
            .filter(|_| {
                unambiguous(roles, roles.water, None) && flat(roles.water) == Some(land::WATER)
            })
            .ok_or("This theater has no usable water")?;

        // spec: S-0010 claim 10 (smoothing can replace the base by any of
        // the fifteen nonzero edge masks). Ignore incomplete cosmetic sets.
        let ground = |base, transition: i32| {
            let usable = |tile| {
                flat(tile).filter(|&g| {
                    walkable(rules, g) && unambiguous(roles, tile, Some((base, transition)))
                })
            };
            // spec: S-0010 claim 10. Rotate or reflect the N/E/S/W bits
            // of a mask. Alternate artwork must preserve the land type.
            let edge = |mask: u8| transition.checked_add(i32::from(mask)).and_then(usable);
            let complete = transition >= 0
                && (1u8..=15).all(|m| {
                    let turn = ((m << 1) & 15) | (m >> 3);
                    let mirror = m.reverse_bits() >> 4;
                    edge(m).is_some_and(|g| edge(turn) == Some(g) && edge(mirror) == Some(g))
                });
            authored(cat, base)
                .filter(|_| usable(base).is_some() && complete)
                .unwrap_or(clear)
        };

        // spec: S-0010 claim 11, S-0106 (slope shapes 1..=16 in roles.ramp).
        // Ramp smoothing rewrites shapes 1..=4 into roles.smooth_ramp + 3*(s-1) + m - 1;
        // require a complete walkable smooth_ramp range for shapes 1..=4 so terrain
        // recalculation never corrupts ramps into unrelated tiles.
        let mut ramps = [None; 16];
        if roles.ramp >= 0 {
            for s in 1u8..=16 {
                let Some(tile) = roles.ramp.checked_add(i32::from(s - 1)) else {
                    continue;
                };
                let smooth_ok = s > 4
                    || (roles.smooth_ramp >= 0
                        && (1i32..=3).all(|m| {
                            roles
                                .smooth_ramp
                                .checked_add(3 * i32::from(s - 1) + m - 1)
                                .is_some_and(|st| {
                                    !in_ground_smoothing(roles, st, None)
                                        && tiles.tile_cell(st, 0).is_some_and(|cell| {
                                            cell.shape() == s
                                                && walkable(rules, land_of_code(cell.terrain_code))
                                        })
                                })
                        }));
                let base_ok = !in_ground_smoothing(roles, tile, None)
                    && tiles.tile_cell(tile, 0).is_some_and(|cell| {
                        cell.shape() == s && walkable(rules, land_of_code(cell.terrain_code))
                    });
                if base_ok && smooth_ok {
                    ramps[usize::from(s - 1)] = authored(cat, tile);
                }
            }
        }

        let trees: Vec<String> = rules
            .terrain
            .iter()
            .enumerate()
            .filter(|(idx, t)| {
                !t.spawns_resources
                    && !t.animated
                    && !t.immune
                    && t.strength > 0
                    && t.image_frames > 0
                    && is_ascii_id(&t.name)
                    && arts.is_none_or(|a| {
                        a.get(&(ConvertKind::TerrainObjects, *idx))
                            .is_some_and(|art| art.sprite.is_some())
                    })
            })
            .map(|(_, t)| t.name.clone())
            .collect();

        let find_country = |name: &str| rules.country_names.iter().position(|c| c == name);
        let neutral_house = [NEUTRAL, SPECIAL]
            .into_iter()
            .find(|name| {
                find_country(name)
                    .and_then(|idx| rules.countries.get(idx))
                    .is_some_and(|c| c.passive)
            })
            .or_else(|| {
                [NEUTRAL, SPECIAL]
                    .into_iter()
                    .find(|name| find_country(name).is_some())
            })
            .map(str::to_owned);

        let structures = resolve_structures(rules, arts);

        Ok(Self {
            theater,
            clear,
            water,
            rough: ground(roles.rough_ground, roles.rough_transition),
            sand: ground(roles.sand_ground, roles.sand_transition),
            green: ground(roles.green_ground, roles.green_transition),
            pave: ground(roles.pave_ground, roles.pave_transition),
            ramps,
            ore: resource(rules, 0).ok_or("This pack has no usable ore")?,
            gems: resource(rules, 1).ok_or("This pack has no usable gems")?,
            trees,
            neutral_house,
            oil_derrick: structures.oil_derrick,
            tech_buildings: structures.tech_buildings,
            structure_foundations: structures.foundations,
        })
    }

    pub(super) fn tile(&self, material: Material) -> i32 {
        match material {
            Material::Clear | Material::Ore(_) | Material::Gems(_) => self.clear,
            Material::Rough => self.rough,
            Material::Sand => self.sand,
            Material::Green => self.green,
            Material::Pave => self.pave,
            Material::Water => self.water,
        }
    }

    /// Valid terrain object IDs usable as trees for this theater.
    pub fn trees(&self) -> &[String] {
        &self.trees
    }

    /// Neutral house name used when placing neutral map structures, if present.
    pub fn neutral_house(&self) -> Option<&str> {
        self.neutral_house.as_deref()
    }

    /// Capturable cash-producing neutral tech building ID, if present.
    pub fn oil_derrick(&self) -> Option<&str> {
        self.oil_derrick.as_deref()
    }

    /// Resolved `(role, building_id)` pairs for neutral map structures.
    pub fn tech_buildings(&self) -> &[(String, String)] {
        &self.tech_buildings
    }

    /// Building ID resolved for a v2 structure `role`, if available with a neutral house.
    pub fn structure_id(&self, role: &str) -> Option<&str> {
        self.neutral_house.as_deref()?;
        self.tech_buildings
            .iter()
            .find(|(r, _)| r == role)
            .map(|(_, id)| id.as_str())
    }

    /// Foundation `(width, height)` in cells for a resolved v2 structure `role`.
    pub fn structure_foundation(&self, role: &str) -> Option<(i32, i32)> {
        self.neutral_house.as_deref()?;
        self.structure_foundations.get(role).copied()
    }

    pub(super) fn structure_asset(&self, role: &str) -> Option<(String, (i32, i32))> {
        let id = self.structure_id(role)?.to_owned();
        let foundation = self.structure_foundation(role)?;
        Some((id, foundation))
    }

    /// Whether all four cardinal slope tiles (shapes 1..=4) are resolved.
    pub fn has_ramps(&self) -> bool {
        self.ramps[..4].iter().all(Option::is_some)
    }

    pub(super) fn ramp(&self, shape: u8) -> Option<i32> {
        (1..=16)
            .contains(&shape)
            .then(|| self.ramps[usize::from(shape - 1)])
            .flatten()
    }

    pub(super) fn ramp_mask(&self) -> u16 {
        self.ramps.iter().enumerate().fold(0u16, |mask, (i, tile)| {
            if tile.is_some() {
                mask | (1u16 << i)
            } else {
                mask
            }
        })
    }
}

fn is_neutral_building(
    idx: usize,
    b: &BuildingRules,
    arts: Option<&BTreeMap<(ConvertKind, usize), TypeArt>>,
) -> bool {
    is_ascii_id(&b.name)
        && b.strength > 0
        && !b.invisible
        && !b.gate
        && !b.naval
        && !b.raw.econ.wall.unwrap_or(false)
        && !b.raw.econ.water_bound.unwrap_or(false)
        && !b.raw.bridge_repair_hut.unwrap_or(false)
        && !b.raw.construction_yard.unwrap_or(false)
        && b.raw.owner.as_ref().is_none_or(Vec::is_empty)
        && (1..=6).contains(&b.foundation.0)
        && (1..=6).contains(&b.foundation.1)
        && arts.is_none_or(|a| {
            a.get(&(ConvertKind::Buildings, idx))
                .is_some_and(|art| art.sprite.is_some())
        })
}

struct ResolvedStructures {
    oil_derrick: Option<String>,
    tech_buildings: Vec<(String, String)>,
    foundations: BTreeMap<String, (i32, i32)>,
}

fn resolve_structures(
    rules: &SimRules,
    arts: Option<&BTreeMap<(ConvertKind, usize), TypeArt>>,
) -> ResolvedStructures {
    let neutral: Vec<(usize, &BuildingRules)> = rules
        .buildings
        .iter()
        .enumerate()
        .filter(|&(idx, b)| is_neutral_building(idx, b, arts))
        .collect();
    let grants_paradrop = |idx: usize| {
        rules
            .superweapons
            .building_sw
            .get(idx)
            .is_some_and(|slots| {
                slots.iter().flatten().any(|&sw| {
                    rules.superweapons.types.get(sw as usize).is_some_and(|t| {
                        matches!(t.kind, Some(SwKind::Paradrop | SwKind::AmerParadrop))
                    })
                })
            })
    };

    let oil = neutral
        .iter()
        .find(|(_, b)| b.building.capturable && b.raw.produce_cash_amount.unwrap_or(0) > 0)
        .copied();
    let hospital = neutral
        .iter()
        .find(|(_, b)| {
            b.building.capturable
                && (b.raw.hospital == Some(true) || b.building.infantry_self_heal > 0)
        })
        .copied();
    let airport = neutral
        .iter()
        .find(|(idx, b)| b.building.capturable && grants_paradrop(*idx))
        .copied();
    let bunker = neutral
        .iter()
        .find(|(_, b)| {
            !b.building.capturable
                && b.building.can_be_occupied
                && b.building.can_occupy_fire
                && b.building.max_occupants > 0
                && b.foundation.0 <= 3
                && b.foundation.1 <= 3
        })
        .or_else(|| {
            neutral.iter().find(|(_, b)| {
                !b.building.capturable
                    && b.building.can_be_occupied
                    && b.building.can_occupy_fire
                    && b.building.max_occupants > 0
            })
        })
        .copied();
    let oil_idx = oil.map(|(i, _)| i);
    let tech = neutral
        .iter()
        .find(|(_, b)| b.building.capturable && b.building.units_self_heal > 0)
        .or_else(|| {
            neutral
                .iter()
                .find(|(_, b)| b.building.capturable && b.raw.econ.secret_lab == Some(true))
        })
        .or_else(|| {
            neutral
                .iter()
                .find(|(_, b)| b.building.capturable && b.raw.econ.factory_plant == Some(true))
        })
        .or_else(|| {
            neutral
                .iter()
                .find(|(idx, b)| b.building.capturable && Some(*idx) != oil_idx)
        })
        .or(oil.as_ref())
        .copied();

    let mut tech_buildings = Vec::new();
    let mut foundations = BTreeMap::new();
    for (role, chosen) in [
        ("oil", oil),
        ("hospital", hospital),
        ("airport", airport),
        ("bunker", bunker),
        ("tech", tech),
    ] {
        if let Some((_, b)) = chosen {
            tech_buildings.push((role.to_owned(), b.name.clone()));
            foundations.insert(role.to_owned(), b.foundation);
        }
    }
    let oil_derrick = oil.map(|(_, b)| b.name.clone());
    ResolvedStructures {
        oil_derrick,
        tech_buildings,
        foundations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_ini::Document;
    use glasnost_map::terrain::{TileCell, TileInfo};
    use glasnost_sim::{econ::resource::Tiberium, rules::OverlayRules};

    fn tile(code: u8) -> TileInfo {
        TileInfo {
            width: 1,
            height: 1,
            has_image: true,
            cells: vec![Some(TileCell {
                terrain_code: code,
                slope: 0,
            })],
            ..Default::default()
        }
    }

    fn rules() -> SimRules {
        let mut rules = SimRules::new(&Default::default(), "synthetic");
        for row in &mut rules.land {
            row.buildable = true;
            row.multiplier.fill(glasnost_num::F32(0x3f800000));
        }
        rules.econ.resource.tiberiums = [45, 16]
            .map(|start| Tiberium {
                value: 10,
                run: Some([start, 2, 4]),
                ..Default::default()
            })
            .to_vec();
        rules.overlays = vec![
            OverlayRules {
                has_art: true,
                tiberium: true,
                ..Default::default()
            };
            55
        ];
        rules.overlays[16].has_art = false;
        rules
    }

    #[test]
    fn short_transition_or_ramp_sets_cannot_rewrite_land_on_load() {
        // spec: S-0010 claims 10–11. A transition range always spans 16
        // indices, even if its tileset only declares 15.
        let doc = Document::parse(
            b"[General]\nClearTile=0\nRoughTile=1\nClearToRoughLat=2\nWaterSet=3\n\
            [TileSet0000]\nTilesInSet=1\n[TileSet0001]\nTilesInSet=1\n\
            [TileSet0002]\nTilesInSet=15\n[TileSet0003]\nTilesInSet=1\n",
            Default::default(),
            &mut Vec::new(),
        );
        let mut cat = Catalogue::read(&doc, to_vfs_theater(Theater::Snow));
        let rules = rules();
        let mut tiles = TileCatalogue {
            tiles: vec![tile(14); 18],
            roles: cat.roles,
            ..Default::default()
        };
        tiles.tiles[0] = tile(0);
        tiles.tiles[17] = tile(9);
        let resolve = |cat: &Catalogue, tiles: &TileCatalogue| {
            Palette::resolve(Theater::Snow, cat, tiles, &rules)
        };
        assert!(resolve(&cat, &tiles).unwrap_err().contains("water"));
        cat.roles.rough_transition = -1;
        cat.roles.ramp = 0;
        tiles.roles = cat.roles;
        assert!(resolve(&cat, &tiles).unwrap_err().contains("clear"));
        cat.roles.ramp = -1;
        cat.roles.smooth_ramp = 6;
        tiles.roles = cat.roles;
        assert!(resolve(&cat, &tiles).unwrap_err().contains("water"));
    }

    #[test]
    fn authored_offsets_transition_safety_and_resource_runs() {
        let doc = Document::parse(
            b"[General]\nWaterSet=1\nClearTile=2\nRoughTile=3\nClearToRoughLat=4\n\
            [TileSet0000]\nFileName=aa\nTilesInSet=7\nLastTilesInSet=2\n\
            [TileSet0001]\nFileName=bb\nTilesInSet=1\n\
            [TileSet0002]\nFileName=cc\nTilesInSet=1\n\
            [TileSet0003]\nFileName=dd\nTilesInSet=1\n\
            [TileSet0004]\nFileName=ee\nTilesInSet=16\n",
            Default::default(),
            &mut Vec::new(),
        );
        let mut cat = Catalogue::read(&doc, to_vfs_theater(Theater::Snow));
        let mut tiles = TileCatalogue {
            tiles: vec![tile(14); 26],
            roles: cat.roles,
            ..Default::default()
        };
        tiles.tiles[7] = tile(9);
        tiles.tiles[8] = tile(0);
        let mut rules = rules();
        let resolve = |t: &TileCatalogue, r: &SimRules| Palette::resolve(Theater::Snow, &cat, t, r);
        let p = resolve(&tiles, &rules).unwrap();
        assert_eq!((p.water, p.clear, p.rough, p.sand), (2, 3, 4, 3));
        assert_eq!(p.ore, vec![45, 46]);
        assert_eq!(p.gems, vec![17]);
        // spec: S-0010 claim 10. Offsets 1 and 8 reflect into one
        // another. Both are walkable, but their land must match too.
        let mut mixed = tiles.clone();
        mixed.tiles[11] = tile(0);
        assert_eq!(resolve(&mixed, &rules).unwrap().rough, 3);
        for mask in [2, 4, 8] {
            mixed.tiles[10 + mask] = tile(0);
        }
        assert_eq!(resolve(&mixed, &rules).unwrap().rough, 4);
        // spec: S-0211 claims 11–12. Positive speeds do not make a
        // beach or a crushable overlay traversable by the Normal zone.
        let mut beach = tiles.clone();
        beach.tiles[9..].fill(tile(10));
        assert_eq!(resolve(&beach, &rules).unwrap().rough, 3);
        rules.overlays[45].crushable = true;
        assert_eq!(resolve(&tiles, &rules).unwrap().ore, [46]);
        rules.overlays[46].land = land::BEACH;
        assert!(resolve(&tiles, &rules).unwrap_err().contains("ore"));
        rules.overlays[46].land = land::CLEAR;
        tiles.tiles[25].cells[0].as_mut().unwrap().slope = 2;
        assert_eq!(resolve(&tiles, &rules).unwrap().rough, 3);
        tiles.tiles[25] = tile(9);
        assert_eq!(resolve(&tiles, &rules).unwrap().rough, 3);
        rules.overlays[17].crate_ = true;
        assert!(resolve(&tiles, &rules).unwrap_err().contains("gems"));
        rules.overlays[17].crate_ = false;
        tiles.tiles[7].has_image = false;
        assert!(resolve(&tiles, &rules).unwrap_err().contains("water"));
        tiles.tiles[7].has_image = true;
        rules.land[land::CLEAR as usize].buildable = false;
        assert!(resolve(&tiles, &rules).unwrap_err().contains("clear"));
        rules.land[land::CLEAR as usize].buildable = true;
        tiles.tiles[25] = tile(14);
        // spec: S-0010 claim 11. An otherwise safe edge can also be a ramp.
        cat.roles.ramp = 25;
        tiles.roles = cat.roles;
        let p = Palette::resolve(Theater::Snow, &cat, &tiles, &rules).unwrap();
        assert_eq!(p.rough, p.clear);
    }

    #[test]
    fn resolves_v2_ramps_trees_neutral_house_and_tech_structures_dynamically() {
        use glasnost_rules::sim::{BuildingType, TerrainObjectType};
        use glasnost_rules::sim_econ::SuperweaponType;
        let doc = Document::parse(
            b"[General]\nClearTile=0\nWaterSet=1\nRampBase=2\nRampSmooth=3\n\
            [TileSet0000]\nTilesInSet=1\n[TileSet0001]\nTilesInSet=1\n\
            [TileSet0002]\nTilesInSet=20\n[TileSet0003]\nTilesInSet=12\n",
            Default::default(),
            &mut Vec::new(),
        );
        let cat = Catalogue::read(&doc, to_vfs_theater(Theater::Temperate));
        let mut tiles = TileCatalogue {
            tiles: Vec::new(),
            roles: cat.roles,
            ..Default::default()
        };
        tiles.tiles.push(tile(0)); // clear
        tiles.tiles.push(tile(9)); // water
        for s in 1u8..=20 {
            tiles.tiles.push(TileInfo {
                width: 1,
                height: 1,
                has_image: true,
                cells: vec![Some(TileCell {
                    terrain_code: 0,
                    slope: s,
                })],
                ..Default::default()
            });
        }
        for s in 1u8..=4 {
            for _ in 0..3 {
                tiles.tiles.push(TileInfo {
                    width: 1,
                    height: 1,
                    has_image: true,
                    cells: vec![Some(TileCell {
                        terrain_code: 0,
                        slope: s,
                    })],
                    ..Default::default()
                });
            }
        }

        let mut ruleset = glasnost_rules::schema::Ruleset::default();
        ruleset
            .registries
            .insert("countries".into(), vec!["Alpha".into(), "Neutral".into()]);
        ruleset
            .registries
            .insert("superweapons".into(), vec!["DropPodSw".into()]);
        ruleset.sim.superweapons.insert(
            "DropPodSw".into(),
            SuperweaponType {
                kind: Some("ParaDrop".into()),
                ..Default::default()
            },
        );
        ruleset.registries.insert(
            "terrain_objects".into(),
            vec![
                "SYN_TREE_A".into(),
                "SYN_ROCK".into(),
                "SYN_MINE".into(),
                "SYN_TREE_NOART".into(),
                "SYN_TREE_B".into(),
            ],
        );
        ruleset.sim.terrain_objects.insert(
            "SYN_TREE_A".into(),
            TerrainObjectType {
                strength: Some(200),
                image_frames: Some(2),
                ..Default::default()
            },
        );
        ruleset.sim.terrain_objects.insert(
            "SYN_ROCK".into(),
            TerrainObjectType {
                strength: Some(200),
                immune: Some(true),
                image_frames: Some(1),
                ..Default::default()
            },
        );
        ruleset.sim.terrain_objects.insert(
            "SYN_MINE".into(),
            TerrainObjectType {
                strength: Some(200),
                spawns_tiberium: Some(true),
                image_frames: Some(4),
                ..Default::default()
            },
        );
        ruleset.sim.terrain_objects.insert(
            "SYN_TREE_NOART".into(),
            TerrainObjectType {
                strength: Some(200),
                image_frames: None,
                ..Default::default()
            },
        );
        ruleset.sim.terrain_objects.insert(
            "SYN_TREE_B".into(),
            TerrainObjectType {
                strength: Some(180),
                image_frames: Some(1),
                ..Default::default()
            },
        );
        ruleset.registries.insert(
            "buildings".into(),
            vec![
                "SYN_PLAYER_BARR".into(),
                "SYN_PUMP".into(),
                "SYN_CLINIC".into(),
                "SYN_AIRFIELD".into(),
                "SYN_GARRISON".into(),
                "SYN_WORKSHOP".into(),
            ],
        );
        ruleset.sim.buildings.insert(
            "SYN_PLAYER_BARR".into(),
            BuildingType {
                strength: Some(500),
                foundation: Some([2, 2]),
                owner: Some(vec!["Alpha".into()]),
                capturable: Some(true),
                produce_cash_amount: Some(50),
                ..Default::default()
            },
        );
        ruleset.sim.buildings.insert(
            "SYN_PUMP".into(),
            BuildingType {
                strength: Some(600),
                foundation: Some([2, 2]),
                capturable: Some(true),
                produce_cash_amount: Some(25),
                ..Default::default()
            },
        );
        ruleset.sim.buildings.insert(
            "SYN_CLINIC".into(),
            BuildingType {
                strength: Some(500),
                foundation: Some([3, 2]),
                capturable: Some(true),
                infantry_gain_self_heal: Some(1),
                ..Default::default()
            },
        );
        ruleset.sim.buildings.insert(
            "SYN_AIRFIELD".into(),
            BuildingType {
                strength: Some(650),
                foundation: Some([3, 3]),
                capturable: Some(true),
                econ: glasnost_rules::sim_econ::EconFields {
                    super_weapon: Some("DropPodSw".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        ruleset.sim.buildings.insert(
            "SYN_GARRISON".into(),
            BuildingType {
                strength: Some(400),
                foundation: Some([2, 2]),
                can_be_occupied: Some(true),
                can_occupy_fire: Some(true),
                max_number_occupants: Some(6),
                ..Default::default()
            },
        );
        ruleset.sim.buildings.insert(
            "SYN_WORKSHOP".into(),
            BuildingType {
                strength: Some(600),
                foundation: Some([2, 3]),
                capturable: Some(true),
                units_gain_self_heal: Some(1),
                ..Default::default()
            },
        );

        let mut rules = SimRules::new(&ruleset, "synthetic-v2");
        for row in &mut rules.land {
            row.buildable = true;
            row.multiplier.fill(glasnost_num::F32(0x3f800000));
        }
        rules.econ.resource.tiberiums = [45, 16]
            .map(|start| Tiberium {
                value: 10,
                run: Some([start, 2, 4]),
                ..Default::default()
            })
            .to_vec();
        rules.overlays = vec![
            OverlayRules {
                has_art: true,
                tiberium: true,
                ..Default::default()
            };
            55
        ];

        let p = Palette::resolve(Theater::Temperate, &cat, &tiles, &rules).unwrap();
        assert!(p.has_ramps());
        assert_eq!(p.ramp(1), Some(2));
        assert_eq!(p.ramp(16), Some(17));
        assert_eq!(p.trees(), &["SYN_TREE_A", "SYN_TREE_B"]);
        assert_eq!(p.neutral_house(), Some("Neutral"));
        assert_eq!(p.oil_derrick(), Some("SYN_PUMP"));
        assert_eq!(p.structure_id("oil"), Some("SYN_PUMP"));
        assert_eq!(p.structure_foundation("oil"), Some((2, 2)));
        assert_eq!(p.structure_id("hospital"), Some("SYN_CLINIC"));
        assert_eq!(p.structure_foundation("hospital"), Some((3, 2)));
        assert_eq!(p.structure_id("airport"), Some("SYN_AIRFIELD"));
        assert_eq!(p.structure_foundation("airport"), Some((3, 3)));
        assert_eq!(p.structure_id("bunker"), Some("SYN_GARRISON"));
        assert_eq!(p.structure_id("tech"), Some("SYN_WORKSHOP"));
        assert_eq!(p.structure_foundation("tech"), Some((2, 3)));
        assert_eq!(p.tech_buildings().len(), 5);

        // Minimal pack without neutral house, trees, structures or ramps still resolves cleanly.
        let minimal_rules = super::tests::rules();
        let minimal_doc = Document::parse(
            b"[General]\nClearTile=0\nWaterSet=1\n[TileSet0000]\nTilesInSet=1\n[TileSet0001]\nTilesInSet=1\n",
            Default::default(),
            &mut Vec::new(),
        );
        let minimal_cat = Catalogue::read(&minimal_doc, to_vfs_theater(Theater::Temperate));
        let minimal_tiles = TileCatalogue {
            tiles: vec![tile(0), tile(9)],
            roles: minimal_cat.roles,
            ..Default::default()
        };
        let minimal = Palette::resolve(
            Theater::Temperate,
            &minimal_cat,
            &minimal_tiles,
            &minimal_rules,
        )
        .unwrap();
        assert!(!minimal.has_ramps());
        assert!(minimal.trees().is_empty());
        assert_eq!(minimal.neutral_house(), None);
        assert_eq!(minimal.oil_derrick(), None);
        assert!(minimal.tech_buildings().is_empty());
        assert_eq!(minimal.structure_id("oil"), None);
    }

    #[test]
    fn ramp_resolution_checks_overflow_and_ground_smoothing_overlap() {
        let doc = Document::parse(
            b"[General]\nClearTile=0\nWaterSet=1\nRampBase=2\nRampSmooth=3\n\
            RoughGround=4\nSandGround=5\nSandTransition=6\n\
            [TileSet0000]\nTilesInSet=1\n[TileSet0001]\nTilesInSet=1\n\
            [TileSet0002]\nTilesInSet=20\n[TileSet0003]\nTilesInSet=12\n\
            [TileSet0004]\nTilesInSet=1\n[TileSet0005]\nTilesInSet=1\n[TileSet0006]\nTilesInSet=16\n",
            Default::default(),
            &mut Vec::new(),
        );
        let mut cat = Catalogue::read(&doc, to_vfs_theater(Theater::Temperate));
        let mut tiles = TileCatalogue {
            tiles: vec![tile(0), tile(9)],
            roles: cat.roles,
            ..Default::default()
        };
        for s in 1u8..=20 {
            tiles.tiles.push(TileInfo {
                width: 1,
                height: 1,
                has_image: true,
                cells: vec![Some(TileCell {
                    terrain_code: 0,
                    slope: s,
                })],
                ..Default::default()
            });
        }
        for s in 1u8..=4 {
            for _ in 0..3 {
                tiles.tiles.push(TileInfo {
                    width: 1,
                    height: 1,
                    has_image: true,
                    cells: vec![Some(TileCell {
                        terrain_code: 0,
                        slope: s,
                    })],
                    ..Default::default()
                });
            }
        }
        let rules = super::tests::rules();

        // Overflowing ramp / smooth_ramp indices do not panic and yield no ramps.
        let mut overflow_cat = cat.clone();
        overflow_cat.roles.ramp = i32::MAX;
        overflow_cat.roles.smooth_ramp = i32::MAX;
        let p = Palette::resolve(Theater::Temperate, &overflow_cat, &tiles, &rules).unwrap();
        assert!(!p.has_ramps());

        // A ramp base tile overlapping active rough_ground (tile 2 = shape 1) is rejected.
        cat.roles.rough_ground = 2;
        cat.roles.sand_transition = -1;
        tiles.roles = cat.roles;
        let p = Palette::resolve(Theater::Temperate, &cat, &tiles, &rules).unwrap();
        assert_eq!(p.ramp(1), None);
        assert_eq!(p.ramp(2), Some(3));

        // A smooth ramp tile overlapping active sand_transition rejects shapes 1..=4.
        cat.roles.rough_ground = -1;
        cat.roles.sand_transition = 22; // covers 22..38, overlapping smooth_ramp 22..34
        tiles.roles = cat.roles;
        let p = Palette::resolve(Theater::Temperate, &cat, &tiles, &rules).unwrap();
        for s in 1..=4 {
            assert_eq!(p.ramp(s), None, "shape {s}");
        }
        assert_eq!(p.ramp(5), Some(6));
    }

    #[test]
    fn neutral_house_prefers_passive_country() {
        let doc = Document::parse(
            b"[General]\nClearTile=0\nWaterSet=1\n[TileSet0000]\nTilesInSet=1\n[TileSet0001]\nTilesInSet=1\n",
            Default::default(),
            &mut Vec::new(),
        );
        let cat = Catalogue::read(&doc, to_vfs_theater(Theater::Temperate));
        let tiles = TileCatalogue {
            tiles: vec![tile(0), tile(9)],
            roles: cat.roles,
            ..Default::default()
        };
        let mut ruleset = glasnost_rules::schema::Ruleset::default();
        ruleset
            .registries
            .insert("countries".into(), vec!["Neutral".into(), "Special".into()]);
        ruleset.sim.countries.insert(
            "Special".into(),
            glasnost_rules::sim::Country {
                multiplay_passive: Some(true),
                ..Default::default()
            },
        );
        let mut rules = SimRules::new(&ruleset, "synthetic-passive");
        let base = super::tests::rules();
        rules.land = base.land;
        rules.econ.resource.tiberiums = base.econ.resource.tiberiums;
        rules.overlays = base.overlays;
        let p = Palette::resolve(Theater::Temperate, &cat, &tiles, &rules).unwrap();
        assert_eq!(p.neutral_house(), Some("Special"));

        // Falls back to non-passive Neutral when neither is marked passive.
        let mut non_passive = rules.clone();
        for c in &mut non_passive.countries {
            c.passive = false;
        }
        let p = Palette::resolve(Theater::Temperate, &cat, &tiles, &non_passive).unwrap();
        assert_eq!(p.neutral_house(), Some("Neutral"));
    }
}
