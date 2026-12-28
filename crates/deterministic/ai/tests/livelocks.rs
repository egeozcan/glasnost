//! The own AI does not click the same thing again and again when it cannot
//! take (PLAN §4.7: a person who sees a unit fail to go somewhere tries
//! something else). The lead's audit of our AI found orders re-given every
//! tick for a goal the unit can never reach: an attack at an intruder out of
//! reach (#4) and a construction-yard vehicle sent to deploy across water
//! (#5). The tests use the synthetic skirmish on maps with water.

use glasnost_ai::brain::Brain;
use glasnost_ai::{fixture, game::Game};
use glasnost_map::{CellXY, Map};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::regions;
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::testkit;
use glasnost_sim::world::{HouseId, ObjectId, Pos, Target, World};

/// The centre of the lake north of start 0.
fn lake_centre() -> CellXY {
    fixture::at(-fixture::START_DX, -12)
}

/// [`fixture::map`] with a lake north of start 0: the cells within 9 of
/// its centre are water, but for an island of the cells within 1.
fn lake_map() -> Map {
    let mut m = fixture::map();
    let l = lake_centre();
    let cells: Vec<CellXY> = m.cells.iter().map(|(c, _)| c).collect();
    for c in cells {
        let d = (c.x - l.x).abs().max((c.y - l.y).abs());
        if (2..=9).contains(&d)
            && let Some(cell) = m.cells.get_mut(c)
        {
            cell.tile = fixture::WATER_TILE;
            cell.overlay = glasnost_map::NO_OVERLAY;
        }
    }
    m
}

fn is_yard(w: &World, o: &glasnost_sim::world::Object) -> bool {
    o.owner == Some(HouseId(0))
        && o.kind == Kind::Building
        && w.rules().buildings[o.type_index as usize].name == "YARD"
}

/// The lake skirmish once house 0's yard stands.
fn yard_up(map: &Map) -> World {
    let mut g = Game::new(
        fixture::rules(),
        map,
        "synthetic-lake",
        fixture::catalogue(),
        fixture::setup(5),
    )
    .expect("the lake skirmish loads");
    let up = |w: &World| w.objects.values().any(|o| is_yard(w, o));
    while g.world.tick < 600 && !up(&g.world) {
        g.step();
    }
    assert!(up(&g.world), "the yard stands");
    g.world.clone()
}

// design: own AI (#9) and S-0212 claim 4 (reach regions): when the seen enemy building nearest home is a naval yard on the water, infantry that can walk to the enemy base is not held at home for a ferry (the yard's cell is in no reach region of the infantry, so every unit seemed to need one).
#[test]
fn a_naval_yard_does_not_keep_the_infantry_home() {
    let map = fixture::map_naval();
    let mut w = yard_up(&map);
    let x = -fixture::START_DX;
    let home = fixture::at(x, 0);
    testkit::spawn(&mut w, Kind::Building, "NAVY", 1, fixture::at(x, -14), 0);
    let walker = testkit::spawn(
        &mut w,
        Kind::Infantry,
        "WALKER",
        0,
        fixture::at(x + 20, 0),
        0,
    );
    // The whole map explored and the yard seen, so no unit is sent to scout.
    let spots: Vec<CellXY> = w
        .cells
        .grid
        .iter()
        .map(|(c, _)| c)
        .filter(|c| c.x % 4 == 0 && c.y % 4 == 0)
        .collect();
    for c in spots {
        glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c, 0), 4);
    }
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    while !brain.thinks_at(w.tick) {
        testkit::run(&mut w, 1);
    }
    let orders = brain.think(&w);
    let sent_home = orders.iter().any(|o| {
        matches!(o, Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            dest: Some(Target::Cell(c)),
            ..
        } if *actor == walker && (c.x - home.x).pow(2) + (c.y - home.y).pow(2) <= 15 * 15)
    });
    assert!(
        !sent_home,
        "the walker is held home for a ferry: {orders:?}"
    );
}

// design: own AI (Brain::ferry) and S-0507 claim 7: a loaded amphibious ferry
// stopped on open water more than ASHORE (4) cells from any coast cannot deploy
// on water and must still be ordered back toward reachable land instead of
// staying stranded offshore forever.
#[test]
fn a_loaded_ferry_stopped_far_offshore_heads_for_land() {
    let mut map = fixture::map_naval();
    // Create a wide water expanse around (0, -20) so the ferry stands > 4 cells
    // from every dry cell.
    let offshore = fixture::at(0, -18);
    let cells: Vec<CellXY> = map.cells.iter().map(|(c, _)| c).collect();
    for c in cells {
        if (c.x - offshore.x).abs().max((c.y - offshore.y).abs()) <= 7
            && let Some(cell) = map.cells.get_mut(c)
        {
            cell.tile = fixture::WATER_TILE;
            cell.overlay = glasnost_map::NO_OVERLAY;
        }
    }
    let mut w = yard_up(&map);
    let ferry = testkit::spawn(&mut w, Kind::Vehicle, "LIFT", 0, offshore, 0);
    let rider = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, offshore, 0);
    glasnost_sim::transport::board(&mut w, rider, ferry);
    // Reveal the whole map so the AI sees its shores and enemy start.
    let spots: Vec<CellXY> = w
        .cells
        .grid
        .iter()
        .map(|(c, _)| c)
        .filter(|c| c.x % 4 == 0 && c.y % 4 == 0)
        .collect();
    for c in spots {
        glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c, 0), 4);
    }
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    to_think(&mut w, &brain);
    let orders = brain.think(&w);
    let moved_ashore = orders.iter().find_map(|o| match o {
        Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            dest: Some(Target::Cell(c)),
            ..
        } if *actor == ferry => Some(*c),
        _ => None,
    });
    let dest = moved_ashore.expect("stranded offshore ferry must be ordered to land");
    assert_ne!(
        w.cells.cell(dest).unwrap().land,
        glasnost_map::terrain::land::WATER,
        "ferry destination {dest:?} must be dry land"
    );
}

// design: own AI (Brain::ferry): even when every enemy start is already seen
// empty (`base_goal == None`) and the narrow home ring is full, a loaded
// amphibious ferry stopped offshore must still be ordered to dry land, and
// water crates must never hijack an amphibious ferry.
#[test]
fn loaded_offshore_ferry_recovers_without_base_goal_and_ignores_water_crates() {
    let mut map = fixture::map_naval();
    let offshore = fixture::at(0, -18);
    let cells: Vec<CellXY> = map.cells.iter().map(|(c, _)| c).collect();
    for c in cells {
        if (c.x - offshore.x).abs().max((c.y - offshore.y).abs()) <= 7
            && let Some(cell) = map.cells.get_mut(c)
        {
            cell.tile = fixture::WATER_TILE;
            cell.overlay = glasnost_map::NO_OVERLAY;
        }
    }
    let mut w = yard_up(&map);
    // Remove every house 1 object so all enemy starts are seen empty (base_goal == None).
    let enemies: Vec<ObjectId> = w
        .objects
        .values()
        .filter(|o| o.owner == Some(HouseId(1)))
        .map(|o| o.id)
        .collect();
    for id in enemies {
        glasnost_sim::objects::remove(&mut w, id);
    }
    let ferry = testkit::spawn(&mut w, Kind::Vehicle, "LIFT", 0, offshore, 0);
    let rider = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, offshore, 0);
    glasnost_sim::transport::board(&mut w, rider, ferry);
    // Place an explored water crate right next to the ferry.
    let crate_cell = CellXY::new(offshore.x + 2, offshore.y);
    w.crates.places.insert(
        0,
        glasnost_sim::crates::Place {
            cell: crate_cell,
            start: w.tick,
            life: 1000,
            trigger: false,
        },
    );
    let spots: Vec<CellXY> = w
        .cells
        .grid
        .iter()
        .map(|(c, _)| c)
        .filter(|c| c.x % 4 == 0 && c.y % 4 == 0)
        .collect();
    for c in spots {
        glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c, 0), 4);
    }
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    to_think(&mut w, &brain);
    let orders = brain.think(&w);
    let ferry_dests: Vec<CellXY> = orders
        .iter()
        .filter_map(|o| match o {
            Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                dest: Some(Target::Cell(c)),
                ..
            } if *actor == ferry => Some(*c),
            _ => None,
        })
        .collect();
    assert!(
        !ferry_dests.is_empty(),
        "loaded offshore ferry must move ashore even when base_goal is None"
    );
    for dest in ferry_dests {
        assert_ne!(dest, crate_cell, "water crate must not hijack the ferry");
        assert_ne!(
            w.cells.cell(dest).unwrap().land,
            glasnost_map::terrain::land::WATER,
            "ferry destination {dest:?} must be dry land"
        );
    }
}

// design: own AI (Brain::ferry). A partially loaded ferry on water near home
// with free infantry nearby must never stall on water: when it has a valid drop
// it stages onto dry land so infantry can board; when it has no drop (e.g. no
// base goal) it moves ashore to unload instead of holding its passenger on water.
#[test]
fn a_partially_loaded_ferry_on_water_near_home_stages_onto_dry_land() {
    let mut map = fixture::map_naval();
    let home = fixture::at(-fixture::START_DX, 0);
    // Put a small water pocket 2 cells north of home (well inside FERRY_HOME).
    let water = CellXY::new(home.x, home.y - 2);
    let cell = map.cells.get_mut(water).unwrap();
    cell.tile = fixture::WATER_TILE;
    cell.overlay = glasnost_map::NO_OVERLAY;
    for reveal_all in [false, true] {
        let mut w = yard_up(&map);
        assert_eq!(
            w.cells.cell(water).unwrap().land,
            glasnost_map::terrain::land::WATER
        );
        let ferry = testkit::spawn(&mut w, Kind::Vehicle, "LIFT", 0, water, 0);
        let rider = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, water, 0);
        glasnost_sim::transport::board(&mut w, rider, ferry);
        let _free_inf = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            0,
            CellXY::new(home.x + 2, home.y),
            0,
        );
        if reveal_all {
            // Remove enemies and reveal the whole map so `base_goal` is None
            // (`has_drop == false`).
            let enemies: Vec<ObjectId> = w
                .objects
                .values()
                .filter(|o| o.owner == Some(HouseId(1)))
                .map(|o| o.id)
                .collect();
            for id in enemies {
                glasnost_sim::objects::remove(&mut w, id);
            }
            let spots: Vec<CellXY> = w
                .cells
                .grid
                .iter()
                .map(|(c, _)| c)
                .filter(|c| c.x % 4 == 0 && c.y % 4 == 0)
                .collect();
            for c in spots {
                glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c, 0), 4);
            }
        }
        testkit::run(&mut w, 1);
        let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
        to_think(&mut w, &brain);
        let orders = brain.think(&w);
        let dest = orders.iter().find_map(|o| match o {
            Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                dest: Some(Target::Cell(c)),
                ..
            } if *actor == ferry => Some(*c),
            _ => None,
        });
        assert!(
            dest.is_some_and(
                |c| w.cells.cell(c).unwrap().land != glasnost_map::terrain::land::WATER
            ),
            "reveal_all={reveal_all}: partially loaded ferry on water near home must move to dry land, got: {orders:?}"
        );
    }
}

// design: own AI (#4) and S-0307 claim 17 (an attack with no approach position drops the target): an enemy on an island within the defence radius of the base but out of every reachable cell's weapon range is not attacked again at every tick by the house's army at home.
#[test]
fn an_intruder_out_of_reach_is_not_attacked_every_tick() {
    let map = lake_map();
    let mut w = yard_up(&map);
    let l = lake_centre();
    let enemy = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 1, l, 0);
    let x = -fixture::START_DX;
    let own: Vec<ObjectId> = [3, 5]
        .iter()
        .map(|&dx| {
            testkit::spawn(
                &mut w,
                Kind::Vehicle,
                "GUNNER",
                0,
                fixture::at(x + dx, 5),
                0,
            )
        })
        .collect();
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    let mut attacks = 0;
    for _ in 0..90 {
        glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(l, 0), 3);
        for o in brain.think(&w) {
            if matches!(&o, Order::Behaviour {
                actor,
                behaviour: Behaviour::Attack,
                target: Some(Target::Object(e)),
                ..
            } if *e == enemy && own.contains(actor))
            {
                attacks += 1;
            }
            orders::issue(&mut w, HouseId(0), o);
        }
        testkit::run(&mut w, 1);
    }
    assert!(w.obj(enemy).is_some(), "the island enemy lives");
    assert!(
        attacks <= own.len(),
        "{attacks} attack orders on the island enemy in 90 ticks"
    );
}

/// Runs `w` on to the next tick `brain` thinks at.
fn to_think(w: &mut World, brain: &Brain) {
    while !brain.thinks_at(w.tick) {
        testkit::run(w, 1);
    }
}

// design: own AI (#28) and S-0212 claim 4 (reach regions): an idle tank on the shore within the engage radius of an enemy on an island, which it can neither drive to nor fire at from its own land, is not ordered to attack it (the wave pick asked whether the unit reaches the enemy; the engage pick did not, and the tank was pinned there).
#[test]
fn an_idle_unit_is_not_sent_at_an_enemy_it_cannot_reach() {
    let map = lake_map();
    let mut w = yard_up(&map);
    let l = lake_centre();
    let enemy = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 1, l, 0);
    let shore = CellXY::new(l.x, l.y + 10);
    let tank = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, shore, 0);
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    to_think(&mut w, &brain);
    glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), Pos::centre(l, 0), 3);
    let orders = brain.think(&w);
    let sent = orders.iter().any(|o| {
        matches!(o, Order::Behaviour {
            actor,
            behaviour: Behaviour::Attack,
            target: Some(Target::Object(e)),
            ..
        } if *actor == tank && *e == enemy)
    });
    assert!(!sent, "the tank is sent at the island enemy: {orders:?}");
}

// design: own AI (#29) and S-0212 claim 4 (reach regions): a rifleman stranded on an islet, which holds neither home nor the enemy base, is not ordered every think to the cell it stands on (the islet cell nearest home), each time with a search of the whole map.
#[test]
fn a_stranded_rifleman_is_not_sent_to_where_it_stands() {
    let map = islet_map();
    let mut w = yard_up(&map);
    let walker = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, islet(), 0);
    testkit::run(&mut w, 1);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    let mut moves = Vec::new();
    for _ in 0..3 {
        to_think(&mut w, &brain);
        for o in brain.think(&w) {
            if let Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                dest: Some(Target::Cell(c)),
                ..
            } = &o
                && *actor == walker
            {
                moves.push(*c);
            }
            orders::issue(&mut w, HouseId(0), o);
        }
        testkit::run(&mut w, 1);
    }
    let at = w.obj(walker).unwrap().pos.cell();
    assert_eq!(at, islet(), "the rifleman stays on its islet");
    assert!(
        moves.iter().all(|&c| c != at),
        "sent to where it stands: {moves:?}"
    );
}

/// [`fixture::map`] with a one-cell island south of start 0's ore field,
/// in a lake three cells wide around it.
fn islet_map() -> Map {
    let mut m = fixture::map();
    let i = islet();
    let cells: Vec<CellXY> = m.cells.iter().map(|(c, _)| c).collect();
    for c in cells {
        let d = (c.x - i.x).abs().max((c.y - i.y).abs());
        if (1..=3).contains(&d)
            && let Some(cell) = m.cells.get_mut(c)
        {
            cell.tile = fixture::WATER_TILE;
            cell.overlay = glasnost_map::NO_OVERLAY;
        }
    }
    m
}

fn islet() -> CellXY {
    fixture::at(-fixture::START_DX, 16)
}

// design: own AI (#5) and S-0212 claim 4 (reach regions): a house with no construction yard whose yard vehicle stands where it cannot deploy, on an island too small for the yard, is never sent to a deploy cell across the water (the move cannot be made, and it was given again at every tick).
#[test]
fn a_yard_vehicle_is_not_sent_across_water_to_deploy() {
    let map = islet_map();
    let mut w = yard_up(&map);
    let yards: Vec<ObjectId> = w
        .objects
        .values()
        .filter(|o| is_yard(&w, o))
        .map(|o| o.id)
        .collect();
    for id in yards {
        glasnost_sim::objects::remove(&mut w, id);
    }
    let mcv = testkit::spawn(&mut w, Kind::Vehicle, "MASON", 0, islet(), 0);
    testkit::run(&mut w, 1);
    let zone = w
        .rules()
        .unit(Kind::Vehicle, w.obj(mcv).unwrap().type_index)
        .unwrap()
        .zone;
    let here = regions::reach_in(&w, islet(), zone);
    let mut brain = Brain::with_plan(&w, &map, HouseId(0), fixture::plan());
    let mut moves = Vec::new();
    for _ in 0..45 {
        for o in brain.think(&w) {
            if let Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                dest: Some(Target::Cell(c)),
                ..
            } = &o
                && *actor == mcv
            {
                moves.push(*c);
            }
            orders::issue(&mut w, HouseId(0), o);
        }
        testkit::run(&mut w, 1);
    }
    assert!(
        moves
            .iter()
            .all(|&c| regions::reach_in(&w, c, zone) == here),
        "moves across the water: {moves:?}"
    );
}
