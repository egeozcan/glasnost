//! Resolve materials once per installed theater, using the same import and
//! registration order as a fresh game. Never bake pack indices into a script.

use glasnost_convert::{
    game::{LoadOptions, load_with},
    map::to_vfs_theater,
    theater::Catalogue,
};
use glasnost_map::{
    NO_OVERLAY, NO_TILE, Theater,
    terrain::{Roles, TileCatalogue, land, land_of_code},
};
use glasnost_rules::{layers::Layers, sim::LocomotionClass};
use glasnost_sim::{consts::LOW_MULTIPLIER, rules::SimRules};
use glasnost_vfs::Vfs;

use crate::field::Material;

/// Authored tile indices (before S-0009 claim 8) and verified flat overlays.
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
    pub(super) ore: Vec<u8>,
    pub(super) gems: Vec<u8>,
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

// spec: S-0010 claims 10–11. The loader smooths fixed ranges, even when
// a bad tileset count makes them spill into the next set. Clear and water
// must stay put. A decorative tile may only change within its own family.
fn unambiguous(r: Roles, tile: i32, family: Option<(i32, i32)>) -> bool {
    let within = |start: i32, count| start >= 0 && tile >= start && tile - start < count;
    if within(r.ramp, 20) || within(r.smooth_ramp, 12) {
        return false;
    }
    let pairs = [
        (r.rough_ground, r.rough_transition),
        (r.sand_ground, r.sand_transition),
        (r.green_ground, r.green_transition),
        (r.pave_ground, r.pave_transition),
    ];
    pairs.into_iter().enumerate().all(|(i, (base, edge))| {
        // Only rough smoothing is active with an unset transition role.
        (i != 0 && edge < 0) || family == Some((base, edge)) || (tile != base && !within(edge, 16))
    })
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
        Self::resolve(theater, &inputs.catalogue, &tiles, &rules)
    }

    fn resolve(
        theater: Theater,
        cat: &Catalogue,
        tiles: &TileCatalogue,
        rules: &SimRules,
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
        Ok(Self {
            theater,
            clear,
            water,
            rough: ground(roles.rough_ground, roles.rough_transition),
            sand: ground(roles.sand_ground, roles.sand_transition),
            green: ground(roles.green_ground, roles.green_transition),
            pave: ground(roles.pave_ground, roles.pave_transition),
            ore: resource(rules, 0).ok_or("This pack has no usable ore")?,
            gems: resource(rules, 1).ok_or("This pack has no usable gems")?,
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
}
