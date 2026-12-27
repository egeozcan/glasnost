//! Raptor's opening, reconnaissance and targeting on the synthetic skirmish.
//! The registry-wide tests also exercise shroud, disguises and handicaps.

use glasnost_ai::scripted::THINK_PERIOD;
use glasnost_ai::scripts::{self, Seat, View};
use glasnost_ai::{fixture, game::Game, raptor};
use glasnost_map::CellXY;
use glasnost_sim::econ::shroud;
use glasnost_sim::orders::{self, Order};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::testkit;
use glasnost_sim::world::{AiDifficulty, AiSeat, HouseId, ObjectId, Pos, Target, World};

const US: HouseId = HouseId(0);

fn choice(difficulty: AiDifficulty) -> AiSeat {
    AiSeat {
        script: raptor::ID,
        difficulty,
    }
}

// nocite: synthetic test data
fn game(level: AiDifficulty) -> Game {
    skirmish(level, 0)
}

// nocite: synthetic test data
fn skirmish(level: AiDifficulty, units: i32) -> Game {
    let mut setup = fixture::setup(5);
    setup.unit_count = units;
    setup.ai = vec![choice(level), AiSeat::DEFAULT];
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "synthetic-skirmish",
        fixture::catalogue(),
        setup,
    )
    .expect("the fixture loads")
}

/// A think tick after deployment, with both starts still in play.
// nocite: synthetic test data
fn battlefield() -> World {
    let mut g = game(AiDifficulty::Normal);
    for _ in 0..3 * THINK_PERIOD {
        g.step();
    }
    g.world
}

fn gunner(w: &mut World, house: u8, x: i32, y: i32) -> ObjectId {
    testkit::spawn(w, Kind::Vehicle, "GUNNER", house, CellXY::new(x, y), 0)
}

fn attacks(orders: &[Order], id: ObjectId, target: ObjectId) -> bool {
    orders.iter().any(|o| {
        matches!(o, Order::Behaviour {
        actor, behaviour: Behaviour::Attack, target: Some(Target::Object(t)), ..
    } if *actor == id && *t == target)
    })
}

// nocite: synthetic test data, Raptor's permanent registry id
#[test]
fn the_opening_survives_saving_and_replaying_a_scout_in_flight() {
    let entry = scripts::by_key("raptor").unwrap();
    assert_eq!((entry.id, entry.name), (4, "Raptor"));
    for level in AiDifficulty::ALL {
        let mut g = game(level);
        assert!(g.seats()[0].script().raptor().is_some());
        let refinery = g
            .world
            .rules()
            .index_of(Kind::Building, "REFINERY")
            .unwrap();
        let mut scouting = false;
        // Look for a moving soldier while the first refinery is still
        // being built, so the save includes a live scout assignment.
        for _ in 0..3000 {
            g.step();
            if g.world.objects.values().any(|o| {
                o.owner == Some(US) && o.on_map && o.kind == Kind::Infantry && o.dest.is_some()
            }) {
                scouting = true;
                break;
            }
        }
        assert!(scouting, "{level:?} sent no scout");
        assert!(!g.world.objects.values().any(|o| o.owner == Some(US)
            && o.on_map
            && o.kind == Kind::Building
            && o.type_index == refinery));
        let mut loaded = Game::load(&g.save(), fixture::rules(), fixture::catalogue()).unwrap();
        assert_eq!(loaded.seats()[0].choice(), choice(level));
        assert_eq!(loaded.state_hash(), g.state_hash());
        for _ in 0..300 {
            g.step();
            loaded.step();
        }
        assert_eq!(loaded.state_hash(), g.state_hash());
        let replayed = Game::run_replay(
            g.replay(),
            fixture::rules(),
            &fixture::map(),
            fixture::catalogue(),
            |_| {},
        )
        .unwrap();
        assert_eq!(replayed.state_hash(), g.state_hash(), "{level:?}");
    }
}

// nocite: synthetic test data
#[test]
fn scouts_split_between_public_starts_without_knowing_where_the_base_is() {
    let mut w = battlefield();
    let mut map = fixture::map();
    map.waypoints.insert(2, (40, 17));
    map.waypoints.insert(3, (40, 63));
    let start = w.clone();
    let scouts = [
        gunner(&mut w, 0, 25, 38),
        gunner(&mut w, 0, 25, 40),
        gunner(&mut w, 0, 25, 42),
    ];
    let reserve = gunner(&mut w, 0, 24, 30);
    let mut other = w.clone();
    other.houses[1].credits = 1;
    let base = testkit::spawn(
        &mut other,
        Kind::Building,
        "PARADEGROUND",
        1,
        CellXY::new(40, 17),
        0,
    );
    assert!(!View::new(&other, US).sees(base));

    for level in AiDifficulty::ALL {
        let mut a = Seat::start(choice(level), &start, &map, US);
        let mut b = a.clone();
        let got = a.think(&w, None, &mut ());
        assert_eq!(got, b.think(&other, None, &mut ()));
        assert_eq!(
            postcard::to_allocvec(&a).unwrap(),
            postcard::to_allocvec(&b).unwrap()
        );
        let mut goals: Vec<_> = got
            .iter()
            .filter_map(|order| match order {
                Order::Behaviour {
                    actor,
                    attack_move: true,
                    dest: Some(Target::Cell(c)),
                    ..
                } if scouts.contains(actor) => Some((c.x, c.y)),
                _ => None,
            })
            .collect();
        goals.sort_unstable();
        assert_eq!(goals, [(40, 17), (40, 63), (62, 40)], "{level:?}");
        // The rest of the army stages near home. Once a scout sees
        // the base, even the scouts on the other routes join the attack.
        assert!(got.iter().any(|o| matches!(o, Order::Behaviour {
            actor, dest: Some(Target::Cell(c)), ..
        } if *actor == reserve && c.x < fixture::SIZE)));
        let mut spotted = other.clone();
        spotted.tick += 3 * THINK_PERIOD;
        shroud::area_reveal(&mut spotted, US, Pos::centre(CellXY::new(40, 17), 0), 5);
        let attack = b.think(&spotted, None, &mut ());
        assert!(attacks(&attack, reserve, base));
        assert!(scouts.iter().all(|&id| attacks(&attack, id, base)));
    }
}

// nocite: synthetic test data
#[test]
fn with_starting_units_the_refinery_comes_first_even_after_loading() {
    let mut g = skirmish(AiDifficulty::Normal, 4);
    let ours = |w: &World, name: &str| {
        let index = w.rules().index_of(Kind::Building, name).unwrap();
        w.objects.values().any(|o| {
            o.owner == Some(US) && o.on_map && o.kind == Kind::Building && o.type_index == index
        })
    };
    assert!(
        g.world
            .objects
            .values()
            .filter(|o| o.owner == Some(US) && o.on_map)
            .count()
            > 1
    );
    for _ in 0..3 * THINK_PERIOD {
        g.step();
    }
    let mut loaded = Game::load(&g.save(), fixture::rules(), fixture::catalogue()).unwrap();
    for _ in 0..3000 {
        g.step();
        loaded.step();
        if ours(&g.world, "REFINERY") {
            break;
        }
    }
    assert!(ours(&g.world, "REFINERY"));
    assert!(!ours(&g.world, "PARADEGROUND"));
    assert_eq!(loaded.state_hash(), g.state_hash());
}

// nocite: synthetic test data
#[test]
fn the_vehicle_factory_funds_miners_before_long_range_support() {
    let mut w = battlefield();
    for (name, x, y) in [
        ("POWERPLANT", 14, 35),
        ("POWERPLANT", 14, 40),
        ("POWERPLANT", 14, 45),
        ("REFINERY", 18, 35),
        ("PARADEGROUND", 22, 35),
        ("FOUNDRY", 24, 40),
        ("SCANNER", 23, 45),
        ("LAB", 18, 45),
    ] {
        testkit::spawn(&mut w, Kind::Building, name, 0, CellXY::new(x, y), 0);
    }
    let mut seat = Seat::start(choice(AiDifficulty::Normal), &w, &fixture::map(), US);
    // At low cash the plan still funds the first three guns from
    // incoming ore. Once the column has them, keep the reserve.
    for n in 1..=7 {
        testkit::spawn(
            &mut w,
            Kind::Vehicle,
            if n <= 4 { "MINER" } else { "LOBBER" },
            0,
            CellXY::new(26 + n, 36),
            0,
        );
        // Let the new factories and units enter the house's sidebar counts.
        testkit::run(&mut w, THINK_PERIOD);
        w.houses[0].credits = 350;
        let orders = seat.think(&w, None, &mut ());
        let vehicle = orders.iter().find_map(|order| match order {
            Order::Build { what } if what.kind == Kind::Vehicle => Some(what.index),
            _ => None,
        });
        let expected = match n {
            1..=3 => Some("MINER"),
            4..=6 => Some("LOBBER"),
            _ => None,
        };
        let expected = expected.map(|name| w.rules().index_of(Kind::Vehicle, name).unwrap());
        assert_eq!(vehicle, expected, "{n} vehicles, {orders:?}");
    }
}

// nocite: synthetic test data
#[test]
fn escorts_guard_until_the_attack_and_ignore_hidden_buildings() {
    let mut w = battlefield();
    let escort = gunner(&mut w, 0, 25, 38);
    let site = CellXY::new(47, 40);
    let mut other = w.clone();
    let yard = testkit::spawn(&mut other, Kind::Building, "YARD", 1, site, 0);
    other.houses[1].credits = 1;
    assert!(!View::new(&other, US).sees(yard));
    for level in AiDifficulty::ALL {
        let mut a = Seat::start(choice(level), &w, &fixture::map(), US);
        let mut b = Seat::start(choice(level), &other, &fixture::map(), US);
        assert_eq!(a.think(&w, None, &mut ()), b.think(&other, None, &mut ()));
        assert_eq!(
            postcard::to_allocvec(&a).unwrap(),
            postcard::to_allocvec(&b).unwrap()
        );
        let mut seen = other.clone();
        shroud::area_reveal(&mut seen, US, Pos::centre(site, 0), 5);
        seen.tick += 3 * THINK_PERIOD;
        assert!(!attacks(&b.think(&seen, None, &mut ()), escort, yard));
        seen.tick = 11_250;
        assert!(attacks(&b.think(&seen, None, &mut ()), escort, yard));
    }
}

// nocite: synthetic test data
#[test]
fn losing_the_last_contact_triggers_a_local_sweep() {
    let mut w = battlefield();
    let mut seat = Seat::start(choice(AiDifficulty::Normal), &w, &fixture::map(), US);
    let soldiers = [gunner(&mut w, 0, 27, 38), gunner(&mut w, 0, 27, 42)];
    let site = CellXY::new(45, 37);
    shroud::area_reveal(&mut w, US, Pos::centre(site, 0), 5);
    let mut seen = w.clone();
    let yard = testkit::spawn(&mut seen, Kind::Building, "YARD", 1, site, 0);
    let attack = seat.think(&seen, None, &mut ());
    assert!(soldiers.iter().all(|&id| attacks(&attack, id, yard)));

    // The yard is gone, the start behind it is still unexplored. Search
    // distinct pieces of nearby shroud before moving to the next start.
    w.tick += THINK_PERIOD;
    let orders = seat.think(&w, None, &mut ());
    let goals = soldiers.map(|id| {
        orders
            .iter()
            .find_map(|order| match order {
                Order::Behaviour {
                    actor,
                    dest: Some(Target::Cell(c)),
                    ..
                } if *actor == id => Some(*c),
                _ => None,
            })
            .expect("sent to look for more buildings")
    });
    assert_ne!(goals[0], goals[1]);
    for cell in goals {
        assert!(!shroud::explored(&w, US, cell));
        assert!((cell.x - site.x).abs() <= 12 && (cell.y - site.y).abs() <= 12);
    }
}

// nocite: synthetic test data
#[test]
fn focus_on_the_wounded_defender_then_the_barracks() {
    let mut w = battlefield();
    let mut seat = Seat::start(choice(AiDifficulty::Normal), &w, &fixture::map(), US);
    let troops = [gunner(&mut w, 0, 33, 39), gunner(&mut w, 0, 33, 41)];
    let barracks = testkit::spawn(
        &mut w,
        Kind::Building,
        "PARADEGROUND",
        1,
        CellXY::new(43, 40),
        0,
    );
    testkit::spawn(
        &mut w,
        Kind::Building,
        "REFINERY",
        1,
        CellXY::new(41, 36),
        0,
    );
    shroud::area_reveal(&mut w, US, Pos::centre(CellXY::new(40, 40), 0), 10);
    let mut defended = w.clone();
    gunner(&mut defended, 1, 36, 39);
    let weak = gunner(&mut defended, 1, 36, 41);
    defended.obj_mut(weak).unwrap().health = 1;
    let orders = seat.think(&defended, None, &mut ());
    assert!(troops.iter().all(|&id| attacks(&orders, id, weak)));
    for order in orders {
        assert!(orders::issue(&mut defended, US, order));
    }
    w.tick += THINK_PERIOD;
    let orders = seat.think(&w, None, &mut ());
    assert!(troops.iter().all(|&id| attacks(&orders, id, barracks)));
}

// nocite: synthetic test data
#[test]
fn hard_intercepts_an_incoming_raid_and_obeys_the_pending_limit() {
    let mut w = battlefield();
    let start = w.clone();
    let guard = gunner(&mut w, 0, 18, 38);
    let raider = gunner(&mut w, 1, 30, 40);
    shroud::area_reveal(&mut w, US, Pos::centre(CellXY::new(30, 40), 0), 3);
    let orders = |w: &World, level| {
        Seat::start(choice(level), &start, &fixture::map(), US).think(w, None, &mut ())
    };
    assert!(!attacks(&orders(&w, AiDifficulty::Normal), guard, raider));
    assert!(attacks(&orders(&w, AiDifficulty::Hard), guard, raider));
    assert!(w.rules().quirks.pending_order_limit);
    while w.houses[0].pending.len() < orders::PENDING_LIMIT {
        assert!(orders::issue(&mut w, US, Order::Stop { actor: guard }));
    }
    assert!(orders(&w, AiDifficulty::Hard).is_empty());
}
