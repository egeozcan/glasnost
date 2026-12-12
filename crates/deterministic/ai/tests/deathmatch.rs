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
