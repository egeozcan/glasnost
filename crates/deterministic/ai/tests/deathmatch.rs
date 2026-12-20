//! Our Deathmatch mode on synthetic skirmish data only.
use glasnost_ai::{
    fixture,
    game::Game,
    scripted::{Plan, Script},
};
use glasnost_map::CellXY;
use glasnost_sim::{
    deathmatch::{self as dm, Boost},
    econ::{TypeRef, production, shroud, victory::Verdict},
    orders::Order,
    rules::{Behaviour, Kind},
    testkit,
    world::{HouseId, Target, World},
};

const A: HouseId = HouseId(0);
const B: HouseId = HouseId(1);

fn game(seed: u32, mirror: bool, ai: [bool; 2]) -> Game {
    let mut setup = fixture::setup(seed);
    for (i, cpu) in ai.into_iter().enumerate() {
        setup.houses[i].ai = cpu;
        setup.houses[i].start = Some((i ^ usize::from(mirror)) as u32);
    }
    dm::configure(&mut setup);
    let mut g = Game::new(
        fixture::rules(),
        &fixture::map(),
        "league",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    // spec: S-0201 claim 14 (the initial order block)
    while glasnost_sim::orders::blocked(&g.world) {
        g.step();
    }
    g
}

fn run_to(g: &mut Game, tick: i32) {
    while g.outcome().is_none() && g.world.tick < tick {
        g.step();
    }
    assert_eq!(g.world.tick, tick, "unexpected early end");
}

fn ty(w: &World, kind: Kind, name: &str) -> TypeRef {
    TypeRef {
        kind,
        index: w.rules().index_of(kind, name).unwrap(),
    }
}

#[test]
fn mirrored_openings_field_armies_and_finish_by_combat() {
    for seed in 0..3 {
        for mirror in [false, true] {
            let mut g = game(seed, mirror, [true, true]);
            run_to(&mut g, dm::LAST_CALL);
            let report = dm::armies(&g.world);
            for h in [A, B] {
                let i = usize::from(h.0);
                assert!(report[i].total() > 0);
                assert_eq!(dm::commander(&g.world, h).unwrap().snapshot, report[i]);
                assert!(g.world.houses[i].credits >= dm::BUDGET / 5);
            }
            run_to(&mut g, dm::BELL - 1);
            let w = &g.world;
            assert!(w.objects.values().any(|o| o.kind == Kind::Building));
            for h in [A, B] {
                let c = dm::commander(w, h).unwrap();
                assert!(c.boost.is_some());
                assert_eq!(c.snapshot, report[usize::from(h.0)]);
                assert!(w.houses[usize::from(h.0)].credits < dm::BUDGET / 5);
            }
            g.step();
            assert!(g.world.econ.lines.lines.is_empty());
            assert!(!g.world.objects.values().any(|o| o.kind == Kind::Building));
            for (i, a) in dm::armies(&g.world)[..2].iter().enumerate() {
                assert!(a.infantry > 0 && a.vehicles > 0 && a.total() > report[i].total());
                assert!(shroud::whole_map_revealed(&g.world, HouseId(i as u8)));
            }
            while g.outcome().is_none() && g.world.tick < dm::OVERTIME {
                g.step();
            }
            assert!(g.world.tick < dm::OVERTIME, "connected land game stalled");
            assert_eq!(
                g.outcome()
                    .unwrap()
                    .results
                    .iter()
                    .filter(|(_, r)| *r == Verdict::Win)
                    .count(),
                1
            );
        }
    }
}

#[test]
fn human_builds_overdrives_and_replays_against_a_computer() {
    let mut g = game(2, false, [false, true]);
    let builder = g
        .world
        .objects
        .values()
        .find(|o| o.owner == Some(A))
        .unwrap()
        .id;
    let barracks = ty(&g.world, Kind::Building, "PARADEGROUND");
    let power = ty(&g.world, Kind::Building, "POWERPLANT");
    let troop = ty(&g.world, Kind::Infantry, "WALKER");
    let refinery = ty(&g.world, Kind::Building, "REFINERY");
    assert_eq!(production::available_credits(&g.world, A), dm::BUDGET);
    assert!(!g.issue(A, Order::Overdrive(Boost::Infantry)));
    assert!(g.issue(A, Order::Deploy { actor: builder }));
    for what in [power, barracks] {
        while g.world.tick < dm::LAST_CALL && !glasnost_ai::startable(&g.world, A, what) {
            g.step();
        }
        assert!(!g.issue(A, Order::Build { what: refinery }));
        assert!(g.issue(A, Order::Build { what }));
        g.step();
        while g.world.tick < dm::LAST_CALL
            && !production::line_of(&g.world, A, what)
                .unwrap()
                .item
                .as_ref()
                .unwrap()
                .done()
        {
            g.step();
        }
        let cell = Script::new(A, Plan::default())
            .place_cell(&g.world, what)
            .unwrap();
        assert!(g.issue(
            A,
            Order::Place {
                what,
                cell: Some(cell)
            }
        ));
        g.step();
    }
    run_to(&mut g, dm::LAST_CALL - 1);
    // Keep an item already running through the boost, and a queue that cannot finish.
    for _ in 0..35 {
        assert!(g.issue(A, Order::Build { what: troop }));
    }
    g.step();
    assert!(g.issue(A, Order::Overdrive(Boost::Infantry)));
    assert!(!g.issue(A, Order::Overdrive(Boost::Vehicles)));
    g.step();
    let progress = |w: &World| {
        production::line_of(w, A, troop)
            .unwrap()
            .item
            .as_ref()
            .unwrap()
            .progress
    };
    let before = progress(&g.world);
    let due = production::line_of(&g.world, A, troop)
        .unwrap()
        .item
        .as_ref()
        .unwrap()
        .due;
    run_to(&mut g, due + 1);
    assert_eq!(progress(&g.world), before + 2);
    assert!(!g.issue(A, Order::Overdrive(Boost::Vehicles)));
    let mut restored = Game::load(&g.save(), fixture::rules(), fixture::catalogue()).unwrap();
    assert_eq!(g.state_hash(), restored.state_hash());
    run_to(&mut g, dm::BELL);
    run_to(&mut restored, dm::BELL);
    assert_eq!(g.state_hash(), restored.state_hash());
    assert!(g.world.econ.lines.lines.is_empty());
    assert!(
        !g.world
            .objects
            .values()
            .any(|o| o.kind == Kind::Building || o.owner == Some(A) && !o.on_map)
    );
    assert!(!g.issue(A, Order::Build { what: power }));
    assert!(!g.issue(
        A,
        Order::Place {
            what: barracks,
            cell: Some(CellXY::new(21, 39))
        }
    ));
    assert!(dm::armies(&g.world)[0].infantry > 0);
    while g.world.tick < dm::OVERTIME + dm::PULSE * 10 && g.outcome().is_none() {
        g.step();
    }
    assert!(g.outcome().is_some());
    let replayed = Game::run_replay(
        g.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        |_| {},
    )
    .unwrap();
    assert_eq!(g.state_hash(), replayed.state_hash());
}

#[test]
fn truce_limits_orders_and_autonomous_fire_then_releases_units() {
    let mut g = game(1, false, [false, false]);
    let home = dm::commander(&g.world, A).unwrap().home.unwrap();
    let p = CellXY::new(home.x + 4, home.y);
    let a = testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", 0, p, 0);
    let b = testkit::spawn(
        &mut g.world,
        Kind::Infantry,
        "WALKER",
        1,
        CellXY::new(p.x + 1, p.y),
        0,
    );
    let hp = g.world.obj(b).unwrap().health;
    let action = |dest, attack_move| Order::Behaviour {
        actor: a,
        behaviour: Behaviour::Move,
        attack_move,
        target: None,
        dest: Some(Target::Cell(dest)),
    };
    assert!(!g.issue(A, action(p, true)));
    assert!(!g.issue(
        A,
        action(dm::commander(&g.world, B).unwrap().home.unwrap(), false)
    ));
    assert!(!g.issue(A, Order::Alliance { house: B }));
    assert!(!g.issue(A, Order::RouteCommit));
    let attack = Order::Behaviour {
        actor: a,
        behaviour: Behaviour::Attack,
        attack_move: false,
        target: Some(Target::Object(b)),
        dest: None,
    };
    assert!(!g.issue(A, attack.clone()));
    assert!(g.issue(A, action(p, false)));
    g.world.tick = dm::BELL - 150;
    run_to(&mut g, dm::BELL);
    assert_eq!(g.world.obj(b).unwrap().health, hp);
    assert!(g.issue(A, attack));
    assert!(!g.issue(A, Order::Alliance { house: B }));
}

#[test]
fn simultaneous_elimination_surrender_and_undeployed_builders() {
    let mut g = game(1, false, [false, false]);
    g.world.tick = dm::BELL - 1;
    g.step();
    assert_eq!(
        g.outcome().unwrap().results,
        [(A, Verdict::Loss), (B, Verdict::Loss)]
    );
    let mut g = game(1, false, [false, false]);
    assert!(g.issue(A, Order::Surrender));
    g.step();
    assert_eq!(
        g.outcome().unwrap().results,
        [(A, Verdict::Loss), (B, Verdict::Win)]
    );
    let mut g = game(1, false, [false, false]);
    testkit::spawn(
        &mut g.world,
        Kind::Infantry,
        "WALKER",
        0,
        CellXY::new(25, 40),
        0,
    );
    g.world.tick = dm::BELL - 1;
    g.step();
    assert_eq!(
        g.outcome().unwrap().results,
        [(A, Verdict::Win), (B, Verdict::Loss)]
    );
}

#[test]
fn overtime_pulses_are_simultaneous_and_proportional() {
    let mut g = game(3, false, [false, false]);
    let a = testkit::spawn(
        &mut g.world,
        Kind::Infantry,
        "WALKER",
        0,
        CellXY::new(25, 40),
        0,
    );
    let b = testkit::spawn(
        &mut g.world,
        Kind::Vehicle,
        "GUNNER",
        1,
        CellXY::new(55, 40),
        0,
    );
    let hp = |g: &Game| [a, b].map(|id| g.world.obj(id).unwrap().health);
    let initial = hp(&g);
    g.world.tick = dm::BELL - 1;
    g.step();
    g.world.tick = dm::OVERTIME - 1;
    g.step();
    assert_eq!(hp(&g), initial.map(|x| x - (x + 19) / 20));
    for id in [a, b] {
        g.world.obj_mut(id).unwrap().health = 1;
    }
    run_to(&mut g, dm::OVERTIME + dm::PULSE - 1);
    g.step();
    assert_eq!(
        g.outcome().unwrap().results,
        [(A, Verdict::Loss), (B, Verdict::Loss)]
    );
}

#[test]
fn three_players_stay_in_until_only_one_army_remains() {
    let mut setup = fixture::setup(3);
    let mut third = setup.houses[0].clone();
    third.name = "Gamma".into();
    third.start = Some(2);
    setup.houses.insert(2, third);
    setup.skirmish.houses.insert(2, Default::default());
    for h in &mut setup.houses {
        h.ai = false;
    }
    for h in &mut setup.skirmish.houses {
        h.team = Some(1);
    }
    let mut map = fixture::map();
    map.waypoints.insert(2, (40, 20));
    dm::configure(&mut setup);
    let mut g = Game::new(fixture::rules(), &map, "three", fixture::catalogue(), setup).unwrap();
    let c = HouseId(2);
    for (i, p) in [
        CellXY::new(25, 40),
        CellXY::new(55, 40),
        CellXY::new(40, 25),
    ]
    .into_iter()
    .enumerate()
    {
        testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", i as u8, p, 0);
    }
    assert!(!g.world.allied(Some(A), Some(B)));
    g.world.tick = dm::BELL - 1;
    g.step();
    assert!(g.outcome().is_none());
    assert!(g.issue(c, Order::Surrender));
    g.step();
    assert!(g.outcome().is_none());
    assert!(g.issue(B, Order::Surrender));
    g.step();
    assert_eq!(
        g.outcome().unwrap().results,
        [(A, Verdict::Win), (B, Verdict::Loss), (c, Verdict::Loss)]
    );
}

#[test]
fn formation_spread_cannot_push_the_outside_unit_past_the_truce_line() {
    let mut g = game(1, false, [false, false]);
    let home = dm::commander(&g.world, A).unwrap().home.unwrap();
    let cell = |x| CellXY::new(home.x + x, home.y);
    // spec: S-0213 claim 7 (the last actor leads a tie, the other spreads outwards)
    let pair = [2, 1].map(|x| testkit::spawn(&mut g.world, Kind::Vehicle, "GUNNER", 0, cell(x), 0));
    for actor in pair {
        assert!(g.issue(
            A,
            Order::Behaviour {
                actor,
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: Some(Target::Cell(cell(dm::RADIUS)))
            }
        ));
    }
    g.step();
    for actor in pair {
        let Some(Target::Cell(dest)) = g.world.obj(actor).unwrap().dest else {
            panic!("expected a staging move")
        };
        assert!(
            dm::staging_cell(&g.world, A, dest),
            "{dest:?} outside home {home:?}"
        );
    }
}

#[test]
fn no_free_units_from_authored_player_slots() {
    use glasnost_map::objects::{Placed, Unit};
    let mut setup = fixture::setup(3);
    let mut map = fixture::map();
    map.objects.units.push(Unit {
        placed: Placed {
            key: b"0".to_vec(),
            owner: b"Beta".to_vec(),
            type_name: b"GUNNER".to_vec(),
            health: 256,
            cell: fixture::at(-5, 0),
            facing: 0,
            raw: Vec::new(),
        },
    });
    let start = |s| {
        Game::new(fixture::rules(), &map, "authored", fixture::catalogue(), s)
            .unwrap()
            .world
    };
    let standard = start(setup.clone());
    let gunner = ty(&standard, Kind::Vehicle, "GUNNER");
    let free = |w: &World| {
        w.objects.values().any(|o| {
            o.owner == Some(B)
                && o.kind == gunner.kind
                && o.type_index == gunner.index
                && o.pos.cell() == fixture::at(-5, 0)
        })
    };
    assert!(free(&standard));
    dm::configure(&mut setup);
    let w = start(setup);
    assert!(!free(&w));
    assert_eq!(w.objects.values().filter(|o| o.owner == Some(B)).count(), 1);
}

#[test]
fn last_call_switches_to_the_affordable_line() {
    // At equal enemy counts the vehicle line would normally get the boost.
    let mut g = game(0, false, [true, false]);
    run_to(&mut g, dm::LAST_CALL);
    let troop = ty(&g.world, Kind::Infantry, "WALKER");
    let tank = ty(&g.world, Kind::Vehicle, "GUNNER");
    for t in [troop, tank] {
        assert!(glasnost_ai::startable(&g.world, A, t));
        production::cancel(&mut g.world, A, t, true);
    }
    let before = dm::armies(&g.world)[0];
    g.world.houses[0].credits = production::price(&g.world, A, troop);
    g.step();
    assert_eq!(
        dm::commander(&g.world, A).unwrap().boost,
        Some(Boost::Infantry)
    );
    run_to(&mut g, dm::BELL - 1);
    assert_eq!(dm::armies(&g.world)[0].infantry, before.infantry + 1);
}

#[test]
fn hunt_ignores_a_closer_opponent_across_the_strait() {
    let mut setup = fixture::setup(0);
    setup.houses[1].ai = false;
    dm::configure(&mut setup);
    let mut g = Game::new(
        fixture::rules(),
        &fixture::map_strait(),
        "strait",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let unit = testkit::spawn(
        &mut g.world,
        Kind::Infantry,
        "WALKER",
        0,
        fixture::at(-6, 0),
        0,
    );
    testkit::spawn(
        &mut g.world,
        Kind::Infantry,
        "WALKER",
        1,
        fixture::at(6, 0),
        0,
    );
    let reachable = fixture::at(-22, 0);
    testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", 1, reachable, 0);
    g.world.tick = dm::BELL - 1;
    g.step();
    g.step();
    assert_eq!(
        g.world.obj(unit).unwrap().dest,
        Some(Target::Cell(reachable))
    );
}

#[test]
fn release_on_the_final_build_tick_survives_without_factory_tether() {
    let mut g = game(0, false, [true, true]);
    run_to(&mut g, dm::LAST_CALL);
    let troop = ty(&g.world, Kind::Infantry, "WALKER");
    production::cancel(&mut g.world, A, troop, true);
    production::build(&mut g.world, A, troop);
    // S-0411 claim 9. Finish one tick before the last release opportunity.
    let item = g
        .world
        .econ
        .lines
        .lines
        .iter_mut()
        .filter(|l| l.house == A)
        .filter_map(|l| l.item.as_mut())
        .find(|i| i.t == troop)
        .unwrap();
    item.progress = production::STEPS - 1;
    item.due = dm::BELL - 2;
    let id = item.object;
    g.world.tick = dm::BELL - 2;
    g.step();
    assert!(!g.world.obj(id).unwrap().on_map);
    g.step();
    let unit = g.world.obj(id).unwrap();
    assert!(unit.on_map);
    assert_eq!(unit.contact, None);
    assert!(unit.econ.exit.is_none());
    assert!(g.issue(A, Order::Stop { actor: id }));
}

#[test]
fn yard_foundation_must_fit_inside_the_staging_zone() {
    use glasnost_sim::econ::deploy;
    let g = game(0, false, [false, false]);
    let w = &g.world;
    let mcv = w.objects.values().find(|o| o.owner == Some(A)).unwrap();
    let yard = deploy::deploys_into(w, mcv.kind, mcv.type_index).unwrap();
    let home = dm::commander(w, A).unwrap().home.unwrap();
    let edge = CellXY::new(home.x + dm::RADIUS, home.y);
    assert!(deploy::fits(w, mcv.id, yard, home));
    assert!(dm::staging_cell(w, A, edge));
    assert!(!deploy::fits(w, mcv.id, yard, edge));
}

#[test]
fn builder_drives_back_along_a_spit_to_deploy() {
    // S-0212 claim 4. The spot three cells east is across water. The
    // causeway returns to the mainland to the west.
    let mut map = fixture::map();
    let start = fixture::at(-fixture::START_DX, 0);
    let cells: Vec<_> = map.cells.iter().map(|(c, _)| c).collect();
    for at in cells {
        let dx = at.x - start.x;
        if dx == 1 || ((-4..=0).contains(&dx) && at.y != start.y) {
            let c = map.cells.get_mut(at).unwrap();
            c.tile = fixture::WATER_TILE;
            c.overlay = glasnost_map::NO_OVERLAY;
        }
    }
    let mut setup = fixture::setup(0);
    dm::configure(&mut setup);
    let mut g = Game::new(
        fixture::rules(),
        &map,
        "causeway",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let yard = ty(&g.world, Kind::Building, "YARD");
    run_to(&mut g, dm::LAST_CALL);
    assert!(g.world.objects.values().any(|o| o.owner == Some(A)
        && o.kind == yard.kind
        && o.type_index == yard.index
        && o.on_map
        && o.pos.cell().x < start.x));
    assert!(dm::armies(&g.world)[0].total() > 0);
}

/// A game past the bell with these armies of `WALKER`s, `(dx, dy)` from
/// each house's home, played by no computer; stepped to a tick where house
/// A's plan thinks.
fn armies_at_bell(a: &[(i32, i32)], b: &[(i32, i32)]) -> Game {
    let mut g = game(0, false, [false, false]);
    for (h, cells) in [(A, a), (B, b)] {
        let home = dm::commander(&g.world, h).unwrap().home.unwrap();
        for &(dx, dy) in cells {
            let c = CellXY::new(home.x + dx, home.y + dy);
            testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", h.0, c, 0);
        }
    }
    g.world.tick = dm::BELL - 1;
    g.step();
    while !glasnost_ai::scripted::thinks_at(A, g.world.tick) {
        g.step();
    }
    g
}

/// The cells house A's plan sends its units to now.
fn plan_moves(g: &Game) -> Vec<CellXY> {
    glasnost_ai::deathmatch::think_as(&g.world, A, 0, glasnost_ai::deathmatch::DEFAULT)
        .into_iter()
        .filter_map(|o| match o {
            Order::Behaviour {
                dest: Some(Target::Cell(c)),
                ..
            } => Some(c),
            _ => None,
        })
        .collect()
}

fn line(n: i32, dx: i32) -> Vec<(i32, i32)> {
    (0..n).map(|y| (dx, y - n / 2)).collect()
}

#[test]
fn the_plan_holds_home_against_a_stronger_rival_then_strikes_when_ahead() {
    // Three against six across the map: stay.
    let g = armies_at_bell(&line(3, 0), &line(6, 0));
    assert_eq!(plan_moves(&g), Vec::<CellXY>::new());
    // Twelve against six: go for them, every unit.
    let g = armies_at_bell(&line(12, 0), &line(6, 0));
    let home_b = dm::commander(&g.world, B).unwrap().home.unwrap();
    let moves = plan_moves(&g);
    assert_eq!(moves.len(), 12);
    assert!(
        moves.iter().all(|c| (c.x - home_b.x).abs() <= 2),
        "{moves:?}"
    );
}

#[test]
fn the_plan_strikes_what_comes_home_and_strikes_out_once_the_hold_ends() {
    // A rival unit at home is hit, though the rival is stronger.
    let mut g = armies_at_bell(&line(3, 0), &line(6, 0));
    let home = dm::commander(&g.world, A).unwrap().home.unwrap();
    let intruder = CellXY::new(home.x + 2, home.y);
    testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", 1, intruder, 0);
    let moves = plan_moves(&g);
    assert_eq!(moves.len(), 3);
    assert!(moves.iter().all(|&c| c == intruder), "{moves:?}");
    // Once the default plan's hold after the bell runs out, out it goes.
    use glasnost_ai::deathmatch::{DEFAULT, Strategy, Tactic};
    let Strategy::Tuned(k) = DEFAULT else {
        panic!("the default is the tuned plan")
    };
    let Tactic::Patient(p) = k.tactic else {
        panic!("the default plan is patient")
    };
    let mut g = armies_at_bell(&line(3, 0), &line(6, 0));
    assert_eq!(plan_moves(&g), Vec::<CellXY>::new());
    while g.world.tick < dm::BELL + p.hold * dm::SECOND
        || !glasnost_ai::scripted::thinks_at(A, g.world.tick)
    {
        g.world.tick += 1;
    }
    assert_eq!(plan_moves(&g).len(), 3);
}
