//! C7 part 7. Water-bound vehicles at setup and on production. Deliberately
//! permissive land rows and an unset water tile role expose the fallback paths.

mod econ_common;

use econ_common::*;
use glasnost_map::{CellXY, terrain::land};
use glasnost_rules::{
    layers::Layers,
    schema::Ruleset,
    sim::{LandType, LocomotionClass, Locomotor, MovementZone},
};
use glasnost_sim::{
    econ::{
        placement,
        release::{self, Outcome},
    },
    objects,
    rules::Kind,
    testkit,
    world::{HouseId, Layer, ObjectId, Target, World},
};

fn ships(layer: Layers) -> Ruleset {
    let mut r = ruleset();
    r.globals.quirks = layer.apply_quirks(r.globals.quirks).unwrap();
    let t = r.sim.vehicles.get_mut("BOAT").unwrap();
    t.locomotor = Some(Locomotor::Ship);
    t.locomotion_class = Some(LocomotionClass::Float);
    t.movement_zone = Some(MovementZone::Water);
    r.sim.land_types.entry(LandType::Water).or_default();
    r
}

fn exit(w: &mut World) -> (ObjectId, ObjectId, CellXY) {
    let k = building(w, "NAVALDOCK", 0, 0, 0);
    let tl = w.obj(k).unwrap().pos.cell();
    let exit = CellXY::new(tl.x + 2, tl.y + 1);
    w.obj_mut(k).unwrap().guard_spot = Some(Target::Cell(CellXY::new(tl.x + 10, tl.y + 1)));
    let ty = t(w, Kind::Vehicle, "BOAT");
    let unit = objects::create(w, Kind::Vehicle, ty.index, Some(HouseId(0)));
    (k, unit, exit)
}

// spec: S-0404 claim 13, S-0212 claim 25, S-0211 claims 10 and 12.
// design: C7-P7. The search must keep going past dry cells, including below bridges.
#[test]
fn a_dry_yard_cannot_launch_a_ship_on_land() {
    for (layer, want) in [
        (Layers::REFERENCE, Outcome::Released),
        (Layers::PLAY_FIXES, Outcome::Failed),
    ] {
        let mut w = game(&ships(layer));
        let (yard, id, first) = exit(&mut w);
        let i = w.cells.idx(first).unwrap();
        w.cells.deck[i] = true;
        assert_eq!(release::release(&mut w, yard, id), want);
        assert_eq!(w.obj(id).unwrap().on_map, want == Outcome::Released);
    }
}

// spec: S-0404 claim 13 and S-0209 claim 1.
// design: C7-P7. The object can be a cell away when the exit is already reserved.
#[test]
fn a_reserved_rally_exit_uses_the_next_open_water_cell() {
    let mut w = game(&ships(Layers::PLAY_FIXES));
    let (yard, id, first) = exit(&mut w);
    let water = CellXY::new(first.x + 3, first.y);
    for c in [first, water] {
        w.cells.grid.get_mut(c).unwrap().land = land::WATER;
    }
    w.cells.occ_mut(first, Layer::Ground).unwrap().vehicles = 1;
    assert_eq!(release::release(&mut w, yard, id), Outcome::Released);
    assert_eq!(w.obj(id).unwrap().pos.cell(), water);
}

// spec: S-0406 claim 3 d. Design: C7-P7. A tile index can lie in the naval range on dry ground.
#[test]
fn a_naval_yard_needs_water_across_its_foundation() {
    let mut w = game(&ships(Layers::PLAY_FIXES));
    let ty = t(&w, Kind::Building, "NAVALDOCK").index;
    let test = placement::Test::order(HouseId(0));
    let origin = testkit::mid(SIZE, 0, 0);
    assert!(!placement::cell_test(&w, ty, origin, &test));
    for dx in 0..2 {
        for dy in 0..2 {
            if (dx, dy) == (1, 1) {
                assert!(!placement::cell_test(&w, ty, origin, &test));
                let mut p = placement::place_type(&w, ty);
                p.anywhere = true;
                assert!(!placement::cell_test_with(&w, ty, &p, origin, &test));
            }
            w.cells
                .grid
                .get_mut(CellXY::new(origin.x + dx, origin.y + dy))
                .unwrap()
                .land = land::WATER;
        }
    }
    assert!(placement::cell_test(&w, ty, origin, &test));
}

// spec: S-0209 claim 5, S-0211 claims 10, 12 and 14.
// design: C7-P7. Surface and layer matter even with permissive multipliers.
#[test]
fn a_ship_can_pass_under_a_bridge_but_cannot_climb_onto_it() {
    use glasnost_sim::occupancy::{
        Outcome::{Blocked, Clear},
        vehicle_outcome,
    };
    let mut w = game(&ships(Layers::PLAY_FIXES));
    let (_, id, c) = exit(&mut w);
    let i = w.cells.idx(c).unwrap();
    w.cells.deck[i] = true;
    w.cells.grid.get_mut(c).unwrap().land = land::WATER;
    assert_eq!(vehicle_outcome(&w, id, c, 0), Clear);
    assert_eq!(vehicle_outcome(&w, id, c, 4), Blocked);
    w.cells.grid.get_mut(c).unwrap().land = land::ROAD;
    assert_eq!(vehicle_outcome(&w, id, c, 0), Blocked);
}

// spec: S-0211 claims 10 and 12, S-0404 claim 13.
// design: C7-P7. A ship with a beach-capable zone may use the shore.
#[test]
fn no_rally_exit_respects_the_beach_zone() {
    for (zone, want) in [
        (MovementZone::Water, Outcome::Failed),
        (MovementZone::WaterBeach, Outcome::Released),
    ] {
        let mut r = ships(Layers::PLAY_FIXES);
        r.sim.land_types.entry(LandType::Beach).or_default();
        let u = r.sim.vehicles.get_mut("BOAT").unwrap();
        u.movement_zone = Some(zone);
        u.locomotion_class = Some(LocomotionClass::FloatBeach);
        let mut w = game(&r);
        let (yard, id, c) = exit(&mut w);
        w.obj_mut(yard).unwrap().guard_spot = None;
        w.cells.grid.get_mut(c).unwrap().land = land::BEACH;
        assert_eq!(release::release(&mut w, yard, id), want);
        if want == Outcome::Released {
            assert_eq!(w.obj(id).unwrap().pos.cell(), c);
        }
    }
}

// spec: S-0404 claim 13, S-0503 claims 5 and 12.
// design: C7-P7. Naval production includes amphibious transports.
#[test]
fn a_naval_flag_alone_does_not_confine_a_hovercraft_to_water() {
    let mut r = ships(Layers::PLAY_FIXES);
    let u = r.sim.vehicles.get_mut("BOAT").unwrap();
    u.locomotor = Some(Locomotor::Hover);
    u.locomotion_class = Some(LocomotionClass::Hover);
    u.movement_zone = Some(MovementZone::Amphibious);
    let mut w = game(&r);
    let (yard, id, _) = exit(&mut w);
    assert_eq!(release::release(&mut w, yard, id), Outcome::Released);
    let o = w.obj(id).unwrap();
    assert!(o.on_map && o.hover.is_some());
    assert_eq!(w.cells.cell(o.pos.cell()).unwrap().land, land::CLEAR);
}

// spec: S-0404 claim 13 and S-0417 claim 3.
// design: C7-P7. The ground exit track is never a ship launch point.
#[test]
fn a_ground_factory_cannot_release_a_ship() {
    let mut w = game(&ships(Layers::PLAY_FIXES));
    let yard = building(&mut w, "WARWORKS", 0, 0, 0);
    let boat = t(&w, Kind::Vehicle, "BOAT");
    let id = objects::create(&mut w, Kind::Vehicle, boat.index, Some(HouseId(0)));
    assert_eq!(release::release(&mut w, yard, id), Outcome::Failed);
    assert!(!w.obj(id).unwrap().on_map);
}

// spec: S-0404 claim 13 and S-0212 claim 4.
// design: C7-P7. A naval yard on one water body must not launch a ship across
// land into a disconnected pond that has no dock, whether via its rally exit
// or via the scatter fallback.
#[test]
fn a_naval_yard_never_launches_a_ship_into_a_disconnected_pond() {
    use glasnost_sim::save;

    let setup = |layer: Layers, block_basin_exit: bool| {
        let mut r = ships(layer);
        r.sim.land_types.entry(LandType::Clear).or_default().float =
            Some(glasnost_rules::sim::Decimal("0".into()));
        let mut w = game(&r);
        let yard = building(&mut w, "NAVALDOCK", 0, 0, 0);
        let tl = w.obj(yard).unwrap().pos.cell();
        // Basin A: the 2x2 yard foundation plus one open water cell to the west.
        let basin_exit = CellXY::new(tl.x - 1, tl.y);
        for dx in 0..2 {
            for dy in 0..2 {
                let c = CellXY::new(tl.x + dx, tl.y + dy);
                w.cells.grid.get_mut(c).unwrap().land = land::WATER;
                glasnost_sim::regions::cell_changed(&mut w, c);
            }
        }
        w.cells.grid.get_mut(basin_exit).unwrap().land = land::WATER;
        glasnost_sim::regions::cell_changed(&mut w, basin_exit);
        // Pond B: separated from basin A by a 1-cell land strip to the east,
        // right where a rally exit or scatter ring would otherwise look first.
        let mut pond = Vec::new();
        for dx in 3..=5 {
            for dy in -1..=2 {
                let c = CellXY::new(tl.x + dx, tl.y + dy);
                w.cells.grid.get_mut(c).unwrap().land = land::WATER;
                glasnost_sim::regions::cell_changed(&mut w, c);
                pond.push(c);
            }
        }
        w.obj_mut(yard).unwrap().guard_spot = Some(Target::Cell(CellXY::new(tl.x + 4, tl.y + 1)));
        if block_basin_exit {
            w.cells.occ_mut(basin_exit, Layer::Ground).unwrap().vehicles = 1;
        }
        let boat = t(&w, Kind::Vehicle, "BOAT");
        let id = objects::create(&mut w, Kind::Vehicle, boat.index, Some(HouseId(0)));
        (w, yard, id, basin_exit, pond)
    };

    // With one open cell in basin A, PLAY_FIXES launches into basin A (never pond B).
    let (mut w, yard, id, basin_exit, pond) = setup(Layers::PLAY_FIXES, false);
    let mut loaded = save::load(&save::save(&w), w.rules_arc(), w.catalogue_arc()).unwrap();
    assert_eq!(save::state_hash(&w), save::state_hash(&loaded));
    for world in [&mut w, &mut loaded] {
        assert_eq!(release::release(world, yard, id), Outcome::Released);
        let at = world.obj(id).unwrap().pos.cell();
        assert_eq!(at, basin_exit);
        assert!(!pond.contains(&at));
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&loaded));

    // When basin A has no free water cell left, PLAY_FIXES fails instead of
    // spawning across land into pond B, while REFERENCE keeps S-0404's fallback.
    for (layer, want) in [
        (Layers::PLAY_FIXES, Outcome::Failed),
        (Layers::REFERENCE, Outcome::Released),
    ] {
        let (mut w, yard, id, _, pond) = setup(layer, true);
        assert_eq!(release::release(&mut w, yard, id), want);
        if want == Outcome::Released {
            assert!(pond.contains(&w.obj(id).unwrap().pos.cell()));
        } else {
            assert!(!w.obj(id).unwrap().on_map);
        }
    }

    // Even when a water-only ship specifies Normal or Amphibious as its
    // MovementZone, PLAY_FIXES still keeps it in the dock's water region.
    for zone in [MovementZone::Normal, MovementZone::Amphibious] {
        let mut r = ships(Layers::PLAY_FIXES);
        r.sim.land_types.entry(LandType::Clear).or_default().float =
            Some(glasnost_rules::sim::Decimal("0".into()));
        r.sim.vehicles.get_mut("BOAT").unwrap().movement_zone = Some(zone);
        let mut w = game(&r);
        let yard = building(&mut w, "NAVALDOCK", 0, 0, 0);
        let tl = w.obj(yard).unwrap().pos.cell();
        for dx in 0..2 {
            for dy in 0..2 {
                let c = CellXY::new(tl.x + dx, tl.y + dy);
                w.cells.grid.get_mut(c).unwrap().land = land::WATER;
                glasnost_sim::regions::cell_changed(&mut w, c);
            }
        }
        for dx in 3..=5 {
            for dy in -1..=2 {
                let c = CellXY::new(tl.x + dx, tl.y + dy);
                w.cells.grid.get_mut(c).unwrap().land = land::WATER;
                glasnost_sim::regions::cell_changed(&mut w, c);
            }
        }
        let boat = t(&w, Kind::Vehicle, "BOAT");
        let id = objects::create(&mut w, Kind::Vehicle, boat.index, Some(HouseId(0)));
        assert_eq!(release::release(&mut w, yard, id), Outcome::Failed);
        assert!(!w.obj(id).unwrap().on_map);
    }
}
