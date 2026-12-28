//! Free-pack naval starting-unit checks: ships and dock-built amphibious barges
//! must not enter the multiplayer starting pool and drop into ponds with no
//! docks at game start (S-0009 claims 45 and 46).

use std::sync::Arc;

use glasnost_convert::{
    convert,
    inputs::{InputFile, Inputs},
};
use glasnost_freepack::rules;
use glasnost_map::CellXY;
use glasnost_map::terrain::{Roles, TileCatalogue, TileCell, TileInfo};
use glasnost_rules::layers::Layers;
use glasnost_sim::{
    econ::setup,
    load::new_game,
    naval::water_only,
    rules::{Kind, SimRules},
    testkit,
};

fn freepack_rules(layers: Layers) -> Arc<SimRules> {
    let file = |name: &str, text: String| {
        Some(InputFile {
            name: name.into(),
            origin: "free pack".into(),
            bytes: text.into_bytes(),
        })
    };
    let inputs = Inputs {
        base: file("rulesmd.ini", rules::rules_ini()),
        art: file("artmd.ini", rules::art_ini()),
        ..Default::default()
    };
    let pack = convert(&inputs, &Default::default());
    let mut resolved =
        glasnost_rules::resolve_ruleset(Some((pack.tree, pack.provenance)), &[]).unwrap();
    resolved.ruleset.globals.quirks = layers
        .apply_quirks(resolved.ruleset.globals.quirks)
        .unwrap();
    Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash))
}

#[test]
fn dock_built_vessels_are_excluded_from_starting_unit_pools() {
    let sim = freepack_rules(Layers::PLAY_FIXES);
    for name in [
        "MEKEEL", "MESPIRE", "KITUG", "KIDREAD", "VCEEL", "VCKRAKEN", "MEBARGE", "KICRATE",
        "VCLOUSE",
    ] {
        let idx = sim
            .index_of(Kind::Vehicle, name)
            .unwrap_or_else(|| panic!("missing vehicle {name}"));
        let u = &sim.vehicles[idx as usize];
        assert!(
            !u.allowed_to_start,
            "{name} should have AllowedToStartInMultiplayer=no"
        );
    }
    // Every water-only vehicle in the free pack is excluded from starting pools.
    for u in &sim.vehicles {
        if water_only(u) {
            assert!(
                !u.allowed_to_start,
                "water-only vehicle {} must not start without a dock",
                u.name
            );
        }
    }
}

#[test]
fn starting_units_near_ponds_spawn_no_water_only_units() {
    let sim = freepack_rules(Layers::PLAY_FIXES);
    // Tile 0: clear ground; tile 1: water (S-0211 claim 6: land code 9 = Water).
    let tile = |terrain_code: u8| TileInfo {
        width: 1,
        height: 1,
        has_image: true,
        cells: vec![Some(TileCell {
            terrain_code,
            slope: 0,
        })],
        variants: 0,
        anim: None,
        no_burrowing: false,
    };
    let cat = Arc::new(TileCatalogue {
        tiles: vec![tile(0), tile(9)],
        roles: Roles::default(),
        allow_tiberium: vec![true, false],
        bridge_positions: Default::default(),
    });
    let mut map = testkit::empty_map(48);
    let starts = [testkit::mid(48, -10, 0), testkit::mid(48, 10, 0)];
    for (i, &s) in starts.iter().enumerate() {
        map.waypoints.insert(i as u16, (s.x as i16, s.y as i16));
        // Place a pond 5 cells north of each start, inside starting search radius 31.
        for dx in -3..=3 {
            for dy in -8..=-5 {
                let c = CellXY::new(s.x + dx, s.y + dy);
                if let Some(cell) = map.cells.get_mut(c) {
                    cell.tile = 1;
                }
            }
        }
    }
    for seed in 1..=6u32 {
        let players: Vec<_> = (0..2)
            .map(|i| setup::Player {
                name: format!("P{i}"),
                country: rules::SIDES[(i + seed as usize) % 3].3[0].into(),
                start: Some(i as u32),
                ai: true,
                ..Default::default()
            })
            .collect();
        let lobby = setup::skirmish(&sim, &players, Default::default(), 10, seed);
        let w = new_game(sim.clone(), &map, cat.clone(), &lobby).unwrap();
        for o in w.objects.values().filter(|o| o.on_map) {
            if let Some(u) = w.rules().unit(o.kind, o.type_index) {
                assert!(
                    !water_only(u),
                    "seed {seed} spawned water-only unit {} at {:?} in a pond with no dock",
                    u.name,
                    o.pos.cell()
                );
            }
        }
    }
}
